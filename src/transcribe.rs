//! Native Whisper inference and word alignment run off the UI thread.
use crate::{model::{Lyric, Project}};
pub(crate) use sl_envy_engine::speech::{SpeechOptions, WHISPER_MODELS};
#[allow(unused_imports)]
pub(crate) use sl_envy_engine::transcribe::*;
use eframe::egui;
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver, Sender}, thread::JoinHandle,
};

struct PendingTranscription {
    generation: u64,
    result: Receiver<Result<Vec<Lyric>, String>>,
    cancel: Option<Sender<()>>,
    worker: JoinHandle<()>,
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
    use std::{path::Path, time::Duration};
    use crate::{media, model::AudioTrack};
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
