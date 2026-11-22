//! Native Whisper inference runs off the UI thread. The cue grouping, reading
//! times and confidence thresholds follow build_cues in Python Sl-Envy 2.1.1.
use crate::{media, model::{Lyric, Project}, render};
use eframe::egui;
use serde::Deserialize;
use std::{path::{Path, PathBuf}, process::Command, sync::mpsc::{self, Receiver}};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode { Impact, Word, Line }

#[derive(Deserialize)]
struct Offsets { from: u64, to: u64 }

#[derive(Deserialize)]
struct Segment { offsets: Offsets, text: String, tokens: Vec<Token> }

#[derive(Deserialize)]
struct Token { text: String, p: f64 }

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
            color: None, look: None, look_overrides: Default::default(), keyframes: Vec::new(),
        }
    }
}

fn build_cues(transcript: Transcript, mode: Mode, lead: f64) -> Vec<Lyric> {
    let (limit, chars) = if mode == Mode::Word { (1, 40) } else { (3, 22) };
    let mut chunks: Vec<Chunk> = Vec::new();
    for segment in transcript.transcription {
        let text = segment.text.trim();
        if text.is_empty() { continue; }
        let start = segment.offsets.from as f64 / 1000.0;
        let end = segment.offsets.to as f64 / 1000.0;
        let tokens: Vec<_> = segment.tokens.iter().filter(|t| !t.text.starts_with("[_")).collect();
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
        if let Some(prev) = merged.last_mut() {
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

enum AudioSource { File(PathBuf), Timeline(Project) }

fn checked(cmd: &mut Command, tool: &str) -> Result<(), String> {
    let out = cmd.output().map_err(|e| format!("Could not start {tool}: {e}"))?;
    if out.status.success() { Ok(()) } else {
        let text = String::from_utf8_lossy(&out.stderr);
        Err(format!("{tool} failed ({}): {}", out.status, text.lines().rev().take(3).collect::<Vec<_>>().join(" ")))
    }
}

fn recognize(source: AudioSource, cli: &Path, model: &Path, language: &str, mode: Mode, lead: f64) -> Result<Vec<Lyric>,String> {
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let audio = dir.path().join("input.wav");
    let mut decode = media::background_ffmpeg();
    decode.args(["-v", "error", "-nostdin", "-y"]);
    let _graph;
    match &source {
        AudioSource::File(path) => { decode.arg("-i").arg(path).args(["-map","0:a:0"]); }
        AudioSource::Timeline(project) => {
            _graph = render::prepare_audio(project)?;
            render::add_audio_inputs(&mut decode, project);
            decode.arg(crate::media::graph_file_option()).arg(&_graph.script).args(["-map","[aout]"]);
        }
    }
    checked(decode.args(["-vn","-ar","16000","-ac","1","-c:a","pcm_s16le"]).arg(&audio), "FFmpeg")?;
    let base = dir.path().join("result");
    let language = if language.trim().is_empty() { "auto" } else { language.trim() };
    checked(media::background_command(cli).arg("-m").arg(model).arg("-f").arg(audio)
        .args(["-l",language,"-ml","1","-sow","-ojf","-of"]).arg(&base), "whisper-cli")?;
    let data = std::fs::read(base.with_extension("json")).map_err(|e| e.to_string())?;
    let transcript = serde_json::from_slice(&data).map_err(|e| format!("Invalid Whisper transcript: {e}"))?;
    Ok(build_cues(transcript, mode, lead))
}

pub struct LyricsTool {
    cli: PathBuf, model: PathBuf, language: String, mode: Mode, lead: f64,
    pending: Option<(u64, Receiver<Result<Vec<Lyric>, String>>)>,
    ready: Option<(u64, Vec<Lyric>)>, status: String,
}

impl Default for LyricsTool {
    fn default() -> Self {
        let dir = std::env::current_exe().ok().and_then(|p| p.parent().map(|p| p.join("speech"))).unwrap_or_default();
        let name = if cfg!(windows) { "whisper-cli.exe" } else { "whisper-cli" };
        let local = dir.join(name);
        Self { cli: if local.is_file() { local } else { PathBuf::from(name) },
            model: dir.join("ggml-tiny-q5_1.bin"), language: "auto".into(), mode: Mode::Impact,
            lead: 0.08, pending: None, ready: None, status: String::new() }
    }
}

impl LyricsTool {
    pub fn panel(&mut self, ui: &mut egui::Ui, project: &Project, generation: u64) -> Option<Vec<Lyric>> {
        let mut apply = None;
        if let Some((id,rx)) = &self.pending {
            let id = *id;
            match rx.try_recv() {
                Ok(result) => {
                    self.pending = None;
                    self.status.clear();
                    if id == generation {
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
        ui.add_space(5.0);
        ui.label(egui::RichText::new("MAKE LYRICS").strong().size(11.0));
        ui.columns(2, |cols| {
            cols[0].label("Model");
            let name=self.model.file_stem().and_then(|s|s.to_str()).unwrap_or("Choose model");
            let label=if name=="ggml-tiny-q5_1" {"Tiny (fastest)"} else {name};
            if cols[0].add(egui::Button::new(label).truncate()).on_hover_text(self.model.display().to_string()).clicked() {
                if let Some(path)=rfd::FileDialog::new().add_filter("Whisper GGML model",&["bin"]).pick_file(){self.model=path;}
            }
            cols[1].label("Language");
            let options=[("auto","Auto-detect"),("en","English"),("tl","Filipino / Tagalog"),("es","Spanish"),("ko","Korean"),("ja","Japanese"),("zh","Chinese"),("fr","French"),("de","German")];
            let label=options.iter().find(|(code,_)|*code==self.language).map(|(_,name)|*name).unwrap_or(&self.language);
            egui::ComboBox::from_id_salt("speech_language").width(cols[1].available_width()).selected_text(label).show_ui(&mut cols[1],|ui|{
                for (code,name) in options {ui.selectable_value(&mut self.language,code.into(),name);}
            });
        });
        ui.label("Lyric style");
        ui.horizontal_wrapped(|ui| {
            for (mode,label) in [(Mode::Impact,"Impact (1–3 words, timed to the voice)"),(Mode::Word,"One word at a time"),(Mode::Line,"Full lines (classic)")] {
                ui.selectable_value(&mut self.mode,mode,label);
            }
        });
        if self.mode!=Mode::Line {ui.add(egui::Slider::new(&mut self.lead,0.0..=0.5).text("Lead-in (s)"));}
        ui.collapsing("More options",|ui| {
            ui.label("Language code");
            ui.text_edit_singleline(&mut self.language);
            ui.label(self.cli.display().to_string());
            if ui.button("Choose whisper-cli executable").clicked() {
                if let Some(path) = rfd::FileDialog::new().pick_file() { self.cli=path; }
            }
        });
        if self.pending.is_some() { ui.spinner(); ui.label("Transcribing audio…"); }
        else {
            let mut source = None;
            if ui.button("Transcribe a media file…").clicked() {
                source = rfd::FileDialog::new().add_filter("Audio or video",&["wav","mp3","m4a","flac","ogg","mp4","mkv","mov","webm"])
                    .pick_file().map(AudioSource::File);
            }
            if ui.add_enabled(project.duration()>0.0, egui::Button::new("Transcribe timeline audio")).clicked() {
                source = Some(AudioSource::Timeline(project.clone()));
            }
            if let Some(source) = source {
                if !self.model.is_file() { self.status = "Choose a Whisper GGML model first.".into(); }
                else {
                    let (cli,model,lang,mode,lead) = (self.cli.clone(),self.model.clone(),self.language.clone(),self.mode,self.lead);
                    let (tx, rx) = mpsc::channel();
                    let ctx = ui.ctx().clone();
                    self.ready = None; self.status.clear(); self.pending = Some((generation,rx));
                    std::thread::spawn(move || {
                        let _ = tx.send(recognize(source,&cli,&model,&lang,mode,lead));
                        ctx.request_repaint();
                    });
                }
            }
        }
        if !self.status.is_empty() { ui.label(&self.status); }
        if let Some((_, lines)) = &self.ready {
            ui.label(format!("{} lyric lines",lines.len()));
            egui::ScrollArea::vertical().id_salt("transcript").max_height(220.0).show(ui, |ui| {
                for line in lines { ui.label(format!("{:.2}s  {}",line.start,line.text)); }
            });
            let label = if project.lyrics.is_empty() { "Use these lyrics" } else { "Replace current lyrics" };
            if ui.button(label).clicked() { apply = self.ready.take().map(|(_,lines)| lines); }
            else if ui.button("Discard transcript").clicked() { self.ready = None; }
        }
        apply
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
    #[ignore = "requires WHISPER_CLI, WHISPER_MODEL and WHISPER_SAMPLE (JFK speech)"]
    fn transcribes_jfk_through_media_pipeline() {
        let var = |name| std::env::var_os(name).map(PathBuf::from).unwrap();
        let cues = recognize(AudioSource::File(var("WHISPER_SAMPLE")), &var("WHISPER_CLI"),
            &var("WHISPER_MODEL"), "en", Mode::Impact, 0.08).unwrap();
        let text = cues.iter().map(|c| c.text.to_lowercase()).collect::<Vec<_>>().join(" ");
        assert!(text.contains("country"), "{text}");
        assert!(cues.len() >= 3 && cues.windows(2).all(|w| w[0].end <= w[1].start));
    }
}
