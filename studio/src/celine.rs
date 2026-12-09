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

/// The bundled runtime: `assistant` beside the exe, or one folder up (Studio
/// sits in a subfolder of the current editor's folder).
fn runtime_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let here = exe.parent()?;
    [here.join("assistant"), here.parent()?.join("assistant")]
        .into_iter().find(|d| d.join("llama-completion.exe").is_file())
}

pub fn step(app: &AppHandle, text: &str) {
    let _ = app.emit("celine-step", text);
}

pub fn ask(app: &AppHandle, request: &str, history: &[String], project: &Project, playhead: f64)
    -> Result<(String, Vec<assistant::Drafted>), String> {
    let backend = assistant::backend_from_preferences();
    let dir = runtime_dir();
    if backend.kind == 0 && dir.is_none() {
        return Err("I can't find my local model next to Studio. Put the assistant folder beside it, or choose an AI server or model file in the current editor under Preferences > AI assistant.".into());
    }
    assistant::set_backend(backend.clone());
    step(app, &match backend.kind { 2 => "Asking your AI server", 1 => "Asking your model", _ => "Asking my local model" }.to_string());
    let dir = dir.unwrap_or_else(|| PathBuf::from("assistant"));
    let answer = assistant::chat(request, history, project, playhead, Some(&dir))?;
    step(app, "Checking the drafts against your project");
    Ok(answer)
}
