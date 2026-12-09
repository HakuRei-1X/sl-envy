//! Classic's caption generation, beat detection and the shared preferences
//! (Whisper model, language, caption mode, autosave) for Studio.
use serde::{Deserialize, Serialize};
use sl_envy_engine::{model::{Lyric, Project}, storage, transcribe};
use std::{path::PathBuf, sync::{mpsc, Arc, Mutex}};

/// The fields of `preferences.json` the Studio preferences panel edits.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Prefs {
    pub whisper_model: String,
    pub language: String,
    pub caption_mode: String,
    pub lead_in: f64,
    pub word_alignment: bool,
    pub autosave_seconds: u64,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs { whisper_model: String::new(), language: "auto".into(), caption_mode: "impact".into(),
            lead_in: 0.08, word_alignment: true, autosave_seconds: 60 }
    }
}

#[derive(Serialize)]
pub struct PrefsView {
    pub prefs: Prefs,
    /// Whisper models found on this PC, by label.
    pub models: Vec<String>,
    /// Where whisper-cli was found, if anywhere.
    pub speech: Option<String>,
}

fn path() -> PathBuf { storage::data_dir().join("preferences.json") }

pub fn prefs() -> Prefs {
    let mut p: Prefs = std::fs::read_to_string(path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    if p.autosave_seconds == 0 { p.autosave_seconds = 60; }
    p
}

pub fn view() -> PrefsView {
    let dir = transcribe::speech_dir();
    let models = dir.as_deref().map(transcribe::installed_models).unwrap_or_default()
        .iter().map(|m| transcribe::model_label(m).to_string()).collect();
    PrefsView { prefs: prefs(), models, speech: dir.map(|d| d.display().to_string()) }
}

/// Writes these fields into `preferences.json`, keeping every other field.
pub fn save(prefs: &Prefs) -> Result<PrefsView, String> {
    let file = path();
    let mut all: serde_json::Map<String, serde_json::Value> = std::fs::read_to_string(&file).ok()
        .and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let mut clean = prefs.clone();
    clean.lead_in = clean.lead_in.clamp(0.0, 0.5);
    clean.autosave_seconds = clean.autosave_seconds.clamp(15, 3600);
    clean.language = clean.language.trim().to_lowercase();
    if clean.language.is_empty() { clean.language = "auto".into(); }
    if let serde_json::Value::Object(fields) = serde_json::to_value(&clean).map_err(|e| e.to_string())? { all.extend(fields); }
    if let Some(dir) = file.parent() { std::fs::create_dir_all(dir).map_err(|e| e.to_string())?; }
    storage::write_atomic(&file, &serde_json::to_vec_pretty(&all).map_err(|e| e.to_string())?)?;
    Ok(view())
}

/// The running caption job's cancel switch.
#[derive(Default, Clone)]
pub struct Job(Arc<Mutex<Option<mpsc::Sender<()>>>>);

impl Job {
    pub fn cancel(&self) { if let Some(tx) = self.0.lock().unwrap().take() { let _ = tx.send(()); } }
}

/// Whisper with the user's saved settings, on any source of sound.
pub fn transcribe(source: transcribe::AudioSource, job: &Job, line_mode: bool) -> Result<Vec<Lyric>, String> {
    let dir = transcribe::speech_dir().ok_or("Whisper isn't installed. Put the speech folder from SL Envy next to Studio, or run SL-Envy-Offline.exe once so it unpacks.")?;
    let cli = dir.join(if cfg!(windows) { "whisper-cli.exe" } else { "whisper-cli" });
    let p = prefs();
    let installed = transcribe::installed_models(&dir);
    let wanted = sl_envy_engine::speech::WHISPER_MODELS.iter().find(|(_, id)| *id == p.whisper_model).map(|(l, _)| *l);
    let find = |label: &str| installed.iter().find(|m| transcribe::model_label(m) == label).cloned();
    let model = wanted.and_then(find)
        .or_else(|| matches!(p.whisper_model.as_str(), "medium" | "large-v3").then(|| find("Large v3 Turbo")).flatten())
        .or_else(|| find("Small"))
        .or_else(|| installed.first().cloned())
        .ok_or("No Whisper model found in the speech folder.")?;
    let mode = if line_mode { transcribe::Mode::Line } else { match p.caption_mode.as_str() { "word" => transcribe::Mode::Word, "line" => transcribe::Mode::Line, _ => transcribe::Mode::Impact } };
    let (tx, rx) = mpsc::channel();
    job.cancel();
    *job.0.lock().unwrap() = Some(tx);
    let result = transcribe::recognize(source, &cli, &model, &p.language, mode, p.lead_in.clamp(0.0, 0.5), p.word_alignment && !line_mode, &rx);
    job.0.lock().unwrap().take();
    result
}

/// Transcribes the timeline's sound into captions, as Classic's Generate does.
pub fn captions(project: Project, job: &Job) -> Result<Vec<Lyric>, String> {
    transcribe(transcribe::AudioSource::Timeline(project), job, false)
}

/// Lyrics from the music itself: the main song, or the first music track.
pub fn music_lyrics(project: &Project, job: &Job) -> Result<Vec<Lyric>, String> {
    let (path, selected) = match (&project.song, project.audio_tracks.first()) {
        (Some(song), _) => (song.clone(), None),
        (None, Some(track)) => (track.path.clone(), Some(0)),
        _ => return Err("There's no music on the timeline.".into()),
    };
    let source = transcribe::external_source(path, project, selected)?;
    transcribe(source, job, true)
}

/// Finds the beats of the song (or first audio track) the timeline plays.
pub fn beat_source(project: &Project) -> Option<PathBuf> {
    sl_envy_engine::beats::Source::active(project, None).map(|s| s.path.to_path_buf())
}
