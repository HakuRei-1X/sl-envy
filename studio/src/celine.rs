//! Céline in Studio: one chat turn through the engine's AI core (with its
//! safety gate), drafts held here until the user previews, keeps or drops them.
use serde::Serialize;
use sl_envy_engine::{assistant, model::Project};
use std::path::PathBuf;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter};

#[derive(Default)]
pub struct Drafts {
    /// The project the drafts were made from, and the drafts themselves.
    pub held: Mutex<Option<(Vec<u8>, Vec<Project>)>>,
}

#[derive(Serialize)]
pub struct DraftView { pub title: String, pub lines: Vec<String> }

#[derive(Serialize)]
pub struct Answer { pub reply: String, pub drafts: Vec<DraftView> }

/// What Studio knows about Céline's AI: the saved settings and the bundled
/// runtime it found, if any.
#[derive(Serialize)]
pub struct AiStatus { pub prefs: assistant::AiPrefs, pub found: Option<String> }

pub fn status() -> AiStatus {
    let prefs = assistant::ai_prefs();
    let found = assistant::find_runtime(&prefs.ai_assistant_dir).map(|d| d.display().to_string());
    AiStatus { prefs, found }
}

/// Marks an error the UI answers with a "Set up Céline" button.
pub const SETUP: &str = "[setup] ";

pub fn step(app: &AppHandle, text: &str) {
    let _ = app.emit("celine-step", text);
}

pub fn ask(app: &AppHandle, request: &str, history: &[String], project: &Project, playhead: f64)
    -> Result<(String, Vec<assistant::Drafted>), String> {
    let prefs = assistant::ai_prefs();
    let backend = prefs.backend();
    let dir = assistant::find_runtime(&prefs.ai_assistant_dir);
    if backend.kind != 2 && dir.is_none() {
        return Err(format!("{SETUP}I couldn't find my local model yet. Open my settings and pick the folder that holds llama-completion.exe and model.gguf, or point me at an AI server."));
    }
    assistant::set_backend(backend.clone());
    step(app, &match backend.kind { 2 => "Asking your AI server", 1 => "Asking your model", _ => "Asking my local model" }.to_string());
    let dir = dir.unwrap_or_else(|| PathBuf::from("assistant"));
    let answer = assistant::chat(request, history, project, playhead, Some(&dir))?;
    step(app, "Checking the drafts against your project");
    Ok(answer)
}
