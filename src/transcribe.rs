//! Native Whisper inference and word alignment run off the UI thread.
use crate::{media, model::{AudioTrack, Lyric, Project}, render};
use eframe::egui;
use serde::Deserialize;
use std::{
    io::{Read, Seek, SeekFrom}, path::{Path, PathBuf}, process::{Command, Stdio},
    sync::mpsc::{self, Receiver, Sender}, thread::JoinHandle, time::Duration,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode { Impact, Word, Line }

#[derive(Deserialize)]
struct Offsets { from: u64, to: u64 }

#[derive(Deserialize)]
struct Segment { offsets: Offsets, text: String, tokens: Vec<Token> }

#[derive(Deserialize)]
struct Token { text: String, p: f64, #[serde(default)] t_dtw: Option<f64> }

#[derive(Deserialize)]
struct Transcript { transcription: Vec<Segment> }

struct Chunk {
    start: f64, end: f64, text: String, probabilities: Vec<f64>, held: bool,
}

impl Chunk {
    fn punctuated(&self) -> bool { self.text.ends_with([',', '.', '?', '!', ';', ':']) }
    fn merge(&mut self, mut next: Self) {
        self.end = self.end.max(next.end);
        self.text.push(' ');
        self.text.push_str(&next.text);
        self.probabilities.append(&mut next.probabilities);
        self.held |= next.held;
    }
    fn cue(&self, start: f64, end: f64) -> Lyric {
        let mean = self.probabilities.iter().sum::<f64>() / self.probabilities.len() as f64;
        let weakest = self.probabilities.iter().copied().fold(1.0, f64::min);
        Lyric {
            start: (start*1000.0).round()/1000.0, end: (end*1000.0).round()/1000.0,
            text: self.text.clone(), confidence: Some(((0.6*mean + 0.4*weakest)*100.0).round_ties_even() as u8),
            reviewed: false, color: None, look: None, look_overrides: Default::default(), keyframes: Vec::new(),
        }
    }
}

fn build_cues(transcript: Transcript, mode: Mode, lead: f64) -> Vec<Lyric> {
    let (limit, chars) = if mode == Mode::Word { (1, 40) } else { (3, 22) };
    let mut chunks: Vec<Chunk> = Vec::new();
    for segment in transcript.transcription {
        let text = segment.text.trim();
        if text.is_empty() { continue; }
        let tokens: Vec<_> = segment.tokens.iter().filter(|t| !t.text.starts_with("[_")).collect();
        // DTW positions use 10 ms units; segment boundaries can precede the spoken word by seconds.
        let aligned = tokens.iter().filter(|token| token.text.chars().any(char::is_alphanumeric))
            .filter_map(|token| token.t_dtw).find(|time| time.is_finite() && *time >= 0.0);
        let start = aligned.map_or(segment.offsets.from as f64/1000.0,|time| time/100.0);
        let length = segment.offsets.to.saturating_sub(segment.offsets.from) as f64/1000.0;
        let end = start+length.max(0.04);
        let p = if tokens.is_empty() { 0.5 } else {
            tokens.iter().map(|t| t.p.clamp(0.0,1.0)).sum::<f64>()/tokens.len() as f64
        };
        let next = Chunk { start, end, text: text.to_owned(), probabilities: vec![p], held: end - start > 0.7 };
        if let Some(prev) = chunks.last_mut() {
            let length = prev.text.chars().count() + 1 + text.chars().count();
            let join = match mode {
                Mode::Line => start-prev.end <= 0.8 && end-prev.start <= 6.0 && length <= 84
                    && !(prev.text.ends_with([',','.','?','!',';']) && prev.text.chars().count()>28),
                _ => prev.probabilities.len() < limit && start-prev.end <= 0.4 && length <= chars
                    && !prev.held && !prev.punctuated() && !next.held,
            };
            if join { prev.merge(next); continue; }
        }
        chunks.push(next);
    }
    if mode == Mode::Line {
        return chunks.iter().filter(|c| c.end > c.start).map(|c| c.cue(c.start,c.end)).collect();
    }
    let mut merged: Vec<Chunk> = Vec::new();
    for chunk in chunks {
        if let Some(prev) = merged.last_mut().filter(|_| mode != Mode::Word) {
            let need = (prev.text.chars().count() as f64/18.0).max(0.30);
            if !prev.held && !prev.punctuated() && chunk.start-prev.start < need
                && prev.probabilities.len()+chunk.probabilities.len() <= 2*limit
                && prev.text.chars().count()+1+chunk.text.chars().count() <= 2*chars {
                prev.merge(chunk);
                continue;
            }
        }
        merged.push(chunk);
    }
    let mut starts: Vec<f64> = Vec::new();
    for chunk in &merged {
        let mut start = (chunk.start-lead).max(0.0);
        if let Some(&last) = starts.last() { start = start.max(chunk.start.min(last+0.12)); }
        starts.push(start);
    }
    let mut cues = Vec::new();
    for (i, chunk) in merged.iter().enumerate() {
        let start = starts[i];
        let mut end = chunk.end.max(start+(chunk.text.chars().count() as f64/18.0).max(0.30))+0.2;
        if let Some(next) = merged.get(i+1) {
            end = if next.start-chunk.end < 0.4 { starts[i+1] } else { end.min(starts[i+1]) };
        }
        if end > start+0.02 { cues.push(chunk.cue(start,end)); }
    }
    cues
}

enum AudioSource {
    File(PathBuf),
    Timeline(Project),
    Track { clip: AudioTrack, start: f64, end: f64 },
}

fn external_source(path: PathBuf, project: &Project, selected: Option<usize>) -> Result<AudioSource, String> {
    let canonical = path.canonicalize().ok();
    let matches_file = |source: &Path| {
        source == path || canonical.as_ref().is_some_and(|target| source.canonicalize().as_ref().is_ok_and(|source| source == target))
    };
    let duration = project.full_duration();
    let mut matches = project.audio_tracks.iter().enumerate().filter_map(|(index, clip)| {
        if !matches_file(&clip.path) { return None; }
        let (start, end) = clip.range(duration)?;
        Some((index, clip, start, end))
    });
    let track_source = |(_, clip, start, end): (usize, &AudioTrack, f64, f64)| {
        AudioSource::Track { clip: clip.clone(), start, end }
    };
    if let Some(span) = matches.clone().find(|(index, _, _, _)| Some(*index) == selected) {
        return Ok(track_source(span));
    }
    if let Some(span) = matches.next() {
        if matches.next().is_none() { return Ok(track_source(span)); }
        return Err("This file is used in several clips. Select the clip you want to transcribe.".into());
    }
    if project.song.as_deref().is_some_and(matches_file) {
        let end = project.song_duration.unwrap_or(duration).min(duration);
        if end > 0.0 {
            return Ok(AudioSource::Track { clip: AudioTrack { path, ..Default::default() }, start: 0.0, end });
        }
    }
    if project.media_end() <= 0.0 { return Ok(AudioSource::File(path)); }
    Err("Add this file as an audio clip and trim it to the section you want to transcribe.".into())
}

fn checked(cmd: &mut Command, tool: &str, cancel: &Receiver<()>) -> Result<(), String> {
    let cancelled = || "Transcription cancelled.".to_owned();
    if !matches!(cancel.try_recv(), Err(mpsc::TryRecvError::Empty)) {
        return Err(cancelled());
    }
    // A file keeps the error output readable without blocking a child on a full pipe.
    let mut stderr = tempfile::tempfile().map_err(|e| e.to_string())?;
    let log = stderr.try_clone().map_err(|e| e.to_string())?;
    let mut child = cmd.stdout(Stdio::null()).stderr(log).spawn()
        .map_err(|e| format!("Could not start {tool}: {e}"))?;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {},
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("Could not wait for {tool}: {error}"));
            }
        }
        if !matches!(cancel.recv_timeout(Duration::from_millis(25)), Err(mpsc::RecvTimeoutError::Timeout)) {
            let _ = child.kill();
            child.wait().map_err(|e| format!("Could not stop {tool}: {e}"))?;
            return Err(cancelled());
        }
    };
    if status.success() { return Ok(()); }
    let start = stderr.metadata().map_or(0, |meta| meta.len().saturating_sub(4096));
    let mut tail = Vec::new();
    let _ = stderr.seek(SeekFrom::Start(start)).and_then(|_| stderr.read_to_end(&mut tail));
    let text = String::from_utf8_lossy(&tail);
    Err(format!("{tool} failed ({status}): {}", text.lines().rev().take(3).collect::<Vec<_>>().join(" ")))
}

fn dtw_preset(model: &Path) -> Option<&'static str> {
    let stem = model.file_stem()?.to_str()?.strip_prefix("ggml-")?;
    let family = stem.split("-q").next()?;
    Some(match family {
        "tiny" => "tiny", "tiny.en" => "tiny.en", "base" => "base", "base.en" => "base.en",
        "small" => "small", "small.en" => "small.en", "medium" => "medium", "medium.en" => "medium.en",
        "large-v1" => "large.v1", "large-v2" => "large.v2", "large-v3" => "large.v3",
        "large-v3-turbo" => "large.v3.turbo", _ => return None,
    })
}

fn recognize(source: AudioSource, cli: &Path, model: &Path, language: &str, mode: Mode, lead: f64, align: bool,
             cancel: &Receiver<()>) -> Result<Vec<Lyric>,String> {
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let audio = dir.path().join("input.wav");
    let mut decode = media::background_ffmpeg();
    decode.args(["-v", "error", "-nostdin", "-y"]);
    let _graph;
    let mut timeline_range = None;
    match &source {
        AudioSource::File(path) => { decode.arg("-i").arg(path).args(["-map","0:a:0"]); }
        AudioSource::Timeline(project) => {
            _graph = render::prepare_audio(project)?;
            render::add_audio_inputs(&mut decode, project);
            decode.arg(crate::media::graph_file_option()).arg(&_graph.script).args(["-map","[aout]"]);
        }
        AudioSource::Track { clip, start, end } => {
            let length = end - start;
            let speed = clip.effective_speed();
            let source_start = clip.source_start.max(0.0);
            let source_length = length * speed;
            let tempo = render::speed_audio_filters(speed);
            decode.arg("-ss").arg(format!("{source_start:.6}"))
                .arg("-i").arg(&clip.path).args(["-map", "0:a:0", "-af"])
                .arg(format!("atrim=duration={source_length:.6},asetpts=PTS-STARTPTS{tempo}"))
                .arg("-t").arg(format!("{length:.6}"));
            timeline_range = Some((*start, *end));
        }
    }
    checked(decode.args(["-vn","-ar","16000","-ac","1","-c:a","pcm_s16le"]).arg(&audio), "FFmpeg", cancel)?;
    let base = dir.path().join("result");
    let language = if language.trim().is_empty() { "auto" } else { language.trim() };
    let mut command = media::background_command(cli);
    command.arg("-m").arg(model).arg("-f").arg(audio)
        .args(["-l",language,"-ml","1","-sow","-ojf","-of"]).arg(&base);
    if let Some(preset) = dtw_preset(model).filter(|_| align) {
        command.args(["-dtw",preset,"-nfa"]);
    }
    checked(&mut command, "whisper-cli", cancel)?;
    let data = std::fs::read(base.with_extension("json")).map_err(|e| e.to_string())?;
    let transcript = serde_json::from_slice(&data).map_err(|e| format!("Invalid Whisper transcript: {e}"))?;
    let mut cues = build_cues(transcript, mode, lead);
    if let Some((start, end)) = timeline_range {
        for cue in &mut cues {
            cue.start += start;
            cue.end = (start + cue.end).min(end);
        }
        cues.retain(|cue| cue.end > cue.start);
    }
    Ok(cues)
}

const WHISPER_MODELS: &[(&str, &str)] = &[
    ("Tiny", "tiny"), ("Base", "base"), ("Small", "small"), ("Medium", "medium"),
    ("Large v3 Turbo", "large-v3-turbo"), ("Large v3", "large-v3"),
];

fn model_label(path: &Path) -> &str {
    let stem = path.file_stem().and_then(|name| name.to_str()).unwrap_or("Choose model");
    let key = stem.strip_prefix("ggml-").unwrap_or(stem);
    let family = key.split("-q").next().unwrap_or(key);
    WHISPER_MODELS.iter().find(|(_, id)| *id == family).map_or(stem, |(label,_)| *label)
}

fn installed_models(dir: &Path) -> Vec<PathBuf> {
    let mut models: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("bin"))
            && path.file_name().is_some_and(|name| name.to_string_lossy().starts_with("ggml-"))
            && path.is_file())
        .collect();
    models.sort_by(|left, right| {
        let rank = |path: &Path| {
            WHISPER_MODELS.iter().position(|(label, _)| *label == model_label(path))
                .unwrap_or(WHISPER_MODELS.len())
        };
        rank(left).cmp(&rank(right)).then_with(|| left.cmp(right))
    });
    models
}

struct PendingTranscription {
    generation: u64,
    result: Receiver<Result<Vec<Lyric>, String>>,
    cancel: Option<Sender<()>>,
    worker: JoinHandle<()>,
}

#[derive(Default, Debug, PartialEq, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct SpeechOptions {
    pub model: Option<String>,
    pub language: Option<String>,
    pub mode: Option<String>,
    pub lead: Option<f64>,
    pub align: Option<bool>,
}
impl SpeechOptions {
    pub(super) fn validate(&self) -> Result<(), String> {
        if self.model.as_ref().is_some_and(|m| !WHISPER_MODELS.iter().any(|(_,id)|*id==m))
            || self.language.as_ref().is_some_and(|s|s!="auto" && (!(2..=3).contains(&s.len()) || !s.bytes().all(|b| b.is_ascii_lowercase())))
            || self.lead.is_some_and(|n|!(0.0..=0.5).contains(&n))
            || self.mode.as_deref().is_some_and(|s|!matches!(s,"impact"|"word"|"line")) {
            Err("Invalid transcription settings.".into())
        } else { Ok(()) }
    }
    pub(super) fn description(&self)->String {
        let mut parts=vec!["Transcribe timeline audio".to_owned()];
        if let Some(model)=&self.model {parts.push(model.clone());}
        if let Some(lang)=&self.language {parts.push(lang.clone());}
        if let Some(mode)=&self.mode {parts.push(format!("{mode} grouping"));}
        if let Some(lead)=self.lead {parts.push(format!("{lead}s lead-in"));}
        if let Some(align)=self.align {parts.push(format!("word alignment {align}"));}
        parts.join(" · ")
    }
}
pub struct LyricsTool {
    cli: PathBuf, model: PathBuf, model_dir: PathBuf, language: String, mode: Mode, lead: f64,
    align: bool,
    pending: Option<PendingTranscription>,
    ready: Option<(u64, Vec<Lyric>)>, status: String,
}

impl Default for LyricsTool {
    fn default() -> Self {
        let dir = std::env::current_exe().ok().and_then(|p| p.parent().map(|p| p.join("speech"))).unwrap_or_default();
        let name = if cfg!(windows) { "whisper-cli.exe" } else { "whisper-cli" };
        let local = dir.join(name);
        let preferred = if dir.join("ggml-small-q5_1.bin").is_file() {dir.join("ggml-small-q5_1.bin")}
            else {dir.join("ggml-tiny-q5_1.bin")};
        let model = if preferred.is_file() { preferred }
            else { installed_models(&dir).into_iter().next().unwrap_or(preferred) };
        Self { cli: if local.is_file() { local } else { PathBuf::from(name) },
            model, model_dir: dir, language: "auto".into(), mode: Mode::Impact,
            lead: 0.08, align:true, pending: None, ready: None, status: String::new() }
    }
}

impl LyricsTool {
    pub(super) fn configure(&mut self, options:&SpeechOptions)->Result<(),String> {
        options.validate()?;
        if let Some(id)=&options.model {
            let label=WHISPER_MODELS.iter().find(|(_,key)|*key==id).unwrap().0;
            // Medium and Large v3 are no longer bundled; Large v3 Turbo stands in
            // for them when they are not installed.
            let installed=installed_models(&self.model_dir);
            let find=|label:&str| installed.iter().find(|p|model_label(p)==label).cloned();
            let stand_in=if matches!(id.as_str(),"medium"|"large-v3") {find("Large v3 Turbo")} else {None};
            self.model=find(label).or(stand_in).ok_or_else(||format!("{label} is unavailable."))?;
        }
        if let Some(lang)=&options.language {self.language=lang.clone();}
        if let Some(mode)=options.mode.as_deref(){self.mode=match mode {"word"=>Mode::Word,"line"=>Mode::Line,_=>Mode::Impact};}
        if let Some(n)=options.lead {self.lead=n;}
        if let Some(v)=options.align {self.align=v;}
        Ok(())
    }

    pub(super) fn is_generating(&self)->bool {self.pending.is_some()}
    pub(crate) fn status_text(&self) -> &str { &self.status }
    /// Line-length transcript of the timeline for Céline, without changing the
    /// user's caption-length setting.
    pub(crate) fn start_transcript(&mut self, ctx: &egui::Context, project: &Project, generation: u64) -> Result<(), String> {
        if self.pending.is_some() { return Err("A transcription is already running.".into()); }
        let mode = std::mem::replace(&mut self.mode, Mode::Line);
        self.start(ctx, AudioSource::Timeline(project.clone()), generation);
        self.mode = mode;
        if self.pending.is_some() { Ok(()) } else { Err(if self.status.is_empty() { "Transcription could not start.".into() } else { self.status.clone() }) }
    }
    pub(crate) fn take_ready(&mut self, generation: u64) -> Option<Vec<Lyric>> {
        if self.ready.as_ref().is_some_and(|(id, _)| *id == generation) { self.ready.take().map(|(_, lines)| lines) } else { None }
    }

    fn start(&mut self, ctx: &egui::Context, source: AudioSource, generation: u64) {
        if self.pending.is_some() { return; }
        if !self.model.is_file() {
            self.status = format!("Model file missing. Use the Model menu to browse for a .bin file, or add it to {}.", self.model_dir.display());
            return;
        }
        let (cli, model, lang, mode, lead, align) = (self.cli.clone(), self.model.clone(), self.language.clone(), self.mode, self.lead, self.align);
        let (tx, result) = mpsc::channel();
        let (cancel, cancellation) = mpsc::channel();
        let ctx = ctx.clone();
        self.ready = None;
        self.status.clear();
        let worker = std::thread::spawn(move || {
            let _ = tx.send(recognize(source, &cli, &model, &lang, mode, lead, align, &cancellation));
            ctx.request_repaint();
        });
        self.pending = Some(PendingTranscription { generation, result, cancel: Some(cancel), worker });
    }

    pub fn start_timeline(&mut self, ctx: &egui::Context, project: &Project, generation: u64) {
        self.start(ctx, AudioSource::Timeline(project.clone()), generation);
    }

    pub fn start_track(&mut self, ctx: &egui::Context, project: &Project, index: usize, generation: u64) {
        if let Some((clip, (start, end))) = project.audio_tracks.get(index)
            .and_then(|clip| clip.range(project.duration()).map(|range| (clip, range)))
        {
            self.start(ctx, AudioSource::Track { clip: clip.clone(), start, end }, generation);
        }
    }

    pub fn poll(&mut self, generation: u64) {
        if let Some(pending) = self.pending.as_mut().filter(|pending| pending.generation != generation) {
            pending.cancel.take();
        }
        if let Some(pending) = &self.pending {
            let id = pending.generation;
            let cancelled = pending.cancel.is_none();
            match pending.result.try_recv() {
                Ok(result) => {
                    self.pending = None;
                    self.status.clear();
                    if cancelled && id == generation {
                        self.status = "Transcription cancelled.".into();
                    } else if id == generation {
                        match result {
                            Ok(lines) if lines.is_empty() => self.status = "No lyrics found.".into(),
                            Ok(lines) => self.ready = Some((id, lines)),
                            Err(err) => self.status = err,
                        }
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => { self.pending = None; self.status = "Transcription stopped.".into(); }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if self.ready.as_ref().is_some_and(|(id,_)| *id != generation) { self.ready = None; }
    }

    pub fn panel(&mut self, ui: &mut egui::Ui, project: &Project, generation: u64, selected_audio: Option<usize>) -> Option<Vec<Lyric>> {
        let mut apply = None;
        ui.add_space(5.0);
        crate::workspace_ui::eyebrow(ui, "Generate lyrics");
        ui.columns(2, |cols| {
            cols[0].label("Model");
            egui::ComboBox::from_id_salt("whisper_model")
                .width(cols[0].available_width())
                .icon(crate::workspace_ui::chevron)
                .wrap_mode(egui::TextWrapMode::Truncate)
                .selected_text(model_label(&self.model))
                .show_ui(&mut cols[0], |ui| {
                    let models = installed_models(&self.model_dir);
                    let missing: Vec<_> = WHISPER_MODELS.iter()
                        .filter(|(label, _)| !models.iter().any(|path| model_label(path) == *label))
                        .collect();
                    for path in &models {
                        let family = model_label(path);
                        let label = if models.iter().filter(|item| model_label(item) == family).count() > 1 {
                            format!("{family} · {}", path.file_stem().unwrap_or_default().to_string_lossy())
                        } else {
                            family.to_owned()
                        };
                        if crate::workspace_ui::choice(ui, &mut self.model, path.clone(), label).clicked() {
                            ui.close();
                        }
                    }
                    if crate::workspace_ui::button(ui, "Browse for a model…").clicked() {
                        if let Some(path) = rfd::FileDialog::new().add_filter("Whisper GGML model", &["bin"]).pick_file() {
                            self.model = path;
                        }
                        ui.close();
                    }
                    if !missing.is_empty() {
                        crate::workspace_ui::menu_button(ui, "Get Whisper models", |ui| {
                            for &(label, family) in missing {
                                let url = format!("https://huggingface.co/ggerganov/whisper.cpp/blob/main/ggml-{family}.bin");
                                ui.hyperlink_to(label, url);
                            }
                        });
                    }
                });
            cols[1].label("Language");
            let options=[("auto","Auto-detect"),("en","English"),("tl","Filipino / Tagalog"),("es","Spanish"),("ko","Korean"),("ja","Japanese"),("zh","Chinese"),("fr","French"),("de","German")];
            let label=options.iter().find(|(code,_)|*code==self.language).map(|(_,name)|*name).unwrap_or(&self.language);
            egui::ComboBox::from_id_salt("speech_language").width(cols[1].available_width()).icon(crate::workspace_ui::chevron).selected_text(label).show_ui(&mut cols[1],|ui|{
                for (code,name) in options {crate::workspace_ui::choice(ui, &mut self.language,code.into(),name);}
            });
        });
        ui.label("Caption length");
        ui.horizontal_wrapped(|ui| {
            for (mode,label) in [(Mode::Impact,"Impact"),(Mode::Word,"Word"),(Mode::Line,"Line")] {
                crate::workspace_ui::choice(ui, &mut self.mode,mode,label).on_hover_text(match mode {
                    Mode::Impact => "Short phrases of 1–3 words", Mode::Word => "One word at a time", Mode::Line => "Full lyric lines",
                });
            }
        });
        if self.mode!=Mode::Line {ui.add(crate::workspace_ui::compact_slider(&mut self.lead, 0.0..=0.5, |s| s.text("Lead-in (s)")));}
        ui.collapsing("More options",|ui| {
            ui.checkbox(&mut self.align,"Align words to audio (more accurate timing)")
                .on_hover_text("Uses DTW word alignment for supported Whisper models. Generation takes longer.");
            if self.align && dtw_preset(&self.model).is_none() {
                ui.small("Custom model name: using standard timestamps. Use a ggml model name to enable word alignment.");
            }
            ui.label("Language code");
            ui.text_edit_singleline(&mut self.language);
            ui.label(self.cli.display().to_string());
            if crate::workspace_ui::button(ui, "Choose whisper-cli executable").clicked() {
                if let Some(path) = rfd::FileDialog::new().pick_file() { self.cli=path; }
            }
        });
        if let Some(pending) = &mut self.pending {
            ui.spinner();
            if pending.cancel.is_some() {
                ui.label("Transcribing audio…");
                if crate::workspace_ui::button(ui, "Cancel transcription").clicked() {
                    pending.cancel.take();
                }
            } else {
                ui.label("Cancelling transcription…");
            }
        }
        else {
            let mut source = None;
            if crate::workspace_ui::button(ui, "Generate from file…").clicked() {
                if let Some(path) = rfd::FileDialog::new().add_filter("Audio or video",&["wav","mp3","m4a","flac","ogg","mp4","mkv","mov","webm"]).pick_file() {
                    match external_source(path, project, selected_audio) {
                        Ok(from) => source = Some(from),
                        Err(message) => self.status = message,
                    }
                }
            }
            if let Some(index) = selected_audio {
                if let Some((clip, (start, end))) = project.audio_tracks.get(index)
                    .and_then(|clip| clip.range(project.duration()).map(|range| (clip, range)))
                {
                    let label = format!("Generate from Audio {} clip", index + 1);
                    if ui.add(crate::workspace_ui::primary(&label)).on_hover_text(format!("{} · timeline {:.2}–{:.2}s", clip.name, start, end)).clicked() {
                        source = Some(AudioSource::Track { clip: clip.clone(), start, end });
                    }
                }
            }
            if ui.add_enabled(project.duration()>0.0, crate::workspace_ui::action("Generate from timeline mix")).clicked() {
                source = Some(AudioSource::Timeline(project.clone()));
            }
            if let Some(source) = source {
                self.start(ui.ctx(), source, generation);
            }
        }
        if !self.status.is_empty() { ui.label(&self.status); }
        if let Some((_, lines)) = &self.ready {
            ui.label(format!("{} lyric lines",lines.len()));
            egui::ScrollArea::vertical().id_salt("transcript").max_height(220.0).show(ui, |ui| {
                for line in lines { ui.label(format!("{:.2}s  {}",line.start,line.text)); }
            });
            let label = if project.lyrics.is_empty() { "Use these lyrics" } else { "Replace current lyrics" };
            if crate::workspace_ui::button(ui, label).clicked() { apply = self.ready.take().map(|(_,lines)| lines); }
            else if crate::workspace_ui::button(ui, "Discard transcript").clicked() { self.ready = None; }
        }
        apply
    }
}

impl Drop for LyricsTool {
    fn drop(&mut self) {
        if let Some(mut pending) = self.pending.take() {
            pending.cancel.take();
            let _ = pending.worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn external_file_resolves_to_the_selected_trimmed_timeline_instance() {
        let project: Project = serde_json::from_value(serde_json::json!({
            "audio_tracks": [
                {"path": "vocals.wav", "start": 2, "source_start": 5, "length": 4},
                {"path": "vocals.wav", "start": 12, "source_start": 30, "length": 3}
            ]
        })).unwrap();
        assert!(external_source("vocals.wav".into(), &project, None).is_err());
        assert!(external_source("other.wav".into(), &project, None).is_err());
        let AudioSource::Track { clip, start, end } =
            external_source("vocals.wav".into(), &project, Some(1)).unwrap() else { panic!("expected a timeline excerpt") };
        assert_eq!((clip.source_start, start, end), (30.0, 12.0, 15.0));
    }
    #[test]
    fn aligned_word_timestamps_replace_early_segment_boundaries() {
        let data = r#"{"transcription":[
          {"text":"first","offsets":{"from":1000,"to":1300},"tokens":[{"text":"first","p":0.9,"t_dtw":250}]},
          {"text":"second","offsets":{"from":1300,"to":1600},"tokens":[{"text":"second","p":0.9,"t_dtw":280}]}]}"#;
        let cues=build_cues(serde_json::from_str(data).unwrap(),Mode::Word,0.08);
        assert_eq!(cues.len(),2);
        assert_eq!(cues[0].start,2.42);
        assert_eq!(cues[1].start,2.72);
        assert!(cues[0].end<=cues[1].start);
        assert_eq!(dtw_preset(Path::new("ggml-large-v3-turbo-q5_0.bin")),Some("large.v3.turbo"));
        assert_eq!(dtw_preset(Path::new("custom.bin")),None);
    }
    #[test]
    fn punctuation_hold_and_confidence_match_legacy() {
        let data = r#"{"transcription":[
          {"text":" yes,","offsets":{"from":500,"to":700},"tokens":[{"text":" yes","p":0.8}]},
          {"text":" go","offsets":{"from":800,"to":1000},"tokens":[{"text":" go","p":0.9}]},
          {"text":" now","offsets":{"from":1050,"to":1300},"tokens":[{"text":" now","p":0.5}]}]}"#;
        let cues = build_cues(serde_json::from_str(data).unwrap(), Mode::Impact, 0.08);
        assert_eq!(cues.len(),2);
        assert_eq!((cues[0].start,cues[0].end),(0.42,0.72));
        assert_eq!(cues[1].text,"go now");
        assert_eq!(cues[1].confidence, Some(62));
    }

    #[test]
    #[ignore = "requires FFmpeg"]
    fn cancelling_transcription_stops_an_active_audio_decode() {
        let dir = tempfile::tempdir().unwrap();
        let progress = dir.path().join("progress.txt");
        let signal = progress.clone();
        let (cancel, cancellation) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let mut ffmpeg = media::background_ffmpeg();
            ffmpeg.args(["-v", "error", "-re", "-f", "lavfi", "-i", "anullsrc", "-t", "60", "-progress"])
                .arg(signal).args(["-f", "null", "-"]);
            checked(&mut ffmpeg, "FFmpeg", &cancellation)
        });
        let start = std::time::Instant::now();
        while !progress.is_file() {
            assert!(start.elapsed() < Duration::from_secs(5), "FFmpeg did not start");
            std::thread::sleep(Duration::from_millis(20));
        }
        let cancelled = std::time::Instant::now();
        drop(cancel);
        assert_eq!(worker.join().unwrap().unwrap_err(), "Transcription cancelled.");
        assert!(cancelled.elapsed() < Duration::from_secs(2));
    }

    #[test]
    #[ignore = "requires WHISPER_CLI, WHISPER_MODEL and WHISPER_SAMPLE (JFK speech)"]
    fn transcribes_jfk_through_media_pipeline() {
        let var = |name| std::env::var_os(name).map(PathBuf::from).unwrap();
        let (_keep_running, cancellation) = mpsc::channel();
        let cues = recognize(AudioSource::File(var("WHISPER_SAMPLE")), &var("WHISPER_CLI"),
            &var("WHISPER_MODEL"), "en", Mode::Impact, 0.08, true, &cancellation).unwrap();
        let text = cues.iter().map(|c| c.text.to_lowercase()).collect::<Vec<_>>().join(" ");
        assert!(text.contains("country"), "{text}");
        assert!(cues.len() >= 3 && cues.windows(2).all(|w| w[0].end <= w[1].start));
    }

    #[test]
    #[ignore = "requires WHISPER_CLI, WHISPER_MODEL and WHISPER_SAMPLE (JFK speech)"]
    fn selected_audio_transcribes_only_the_middle_excerpt_at_its_timeline_offset() {
        let var = |name| std::env::var_os(name).map(PathBuf::from).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let repeated = dir.path().join("repeated.wav");
        let sample = var("WHISPER_SAMPLE");
        let duration = media::probe_audio_duration(&sample).unwrap();
        let (_keep_running, cancellation) = mpsc::channel();
        checked(media::background_ffmpeg().args(["-v", "error", "-stream_loop", "2", "-i"])
            .arg(&sample).arg(&repeated), "FFmpeg", &cancellation).unwrap();
        let clip = AudioTrack { path: repeated, source_start: duration, media_duration: Some(duration * 3.0),
            start: 24.0, length: duration, ..Default::default() };
        let cues = recognize(AudioSource::Track { start: clip.start, end: clip.start + clip.length, clip },
            &var("WHISPER_CLI"), &var("WHISPER_MODEL"), "en", Mode::Line, 0.0, false, &cancellation).unwrap();
        let text = cues.iter().map(|c| c.text.to_lowercase()).collect::<Vec<_>>().join(" ");
        assert_eq!(text.matches("country").count(), 2, "{text}");
        assert!(cues.iter().all(|cue| cue.start >= 24.0 && cue.end <= 24.0 + duration));
    }
}
