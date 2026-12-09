//! The Deliver page: renders the project to MP4 with the engine's export
//! (the same graph as the preview), reporting progress as `export` events.
use serde::Serialize;
use sl_envy_engine::{encoding::{Platform, Quality, Settings}, export::{self, ExportEvent, ExportRequest}, model::Project};
use std::{path::PathBuf, sync::{atomic::{AtomicBool, Ordering}, Arc, Mutex}};
use tauri::{AppHandle, Emitter};

#[derive(Default)]
pub struct Deliver { cancel: Mutex<Option<Arc<AtomicBool>>> }

#[derive(Serialize, Clone)]
struct Event { progress: Option<f32>, done: Option<String>, error: Option<String>, cancelled: bool }

pub fn settings(platform: &str, quality: &str) -> Settings {
    let platform = match platform { "tiktok" => Platform::TikTok, "reel" => Platform::Reel, "story" => Platform::Story, "android" => Platform::Android, _ => Platform::Custom };
    let quality = match quality { "fast" => Quality::Fast, "high" => Quality::High, _ => Quality::Maximum };
    Settings { platform, quality, multiplier: 1.0 }
}

impl Deliver {
    pub fn start(&self, app: AppHandle, mut project: Project, path: PathBuf, settings: Settings) -> Result<(), String> {
        let mut slot = self.cancel.lock().unwrap();
        if slot.as_ref().is_some_and(|c| !c.load(Ordering::Relaxed)) { return Err("An export is already running.".into()); }
        if project.duration() <= 0.0 { return Err("There's nothing on the timeline to export.".into()); }
        settings.apply_dimensions(&mut project);
        let (tx, rx) = std::sync::mpsc::channel();
        let cancel = export::start_export(ExportRequest { project, path, hardware: false, settings }, tx);
        *slot = Some(cancel.clone());
        std::thread::spawn(move || {
            for event in rx {
                let (e, last) = match event {
                    ExportEvent::Progress(p) => (Event { progress: Some(p), done: None, error: None, cancelled: false }, false),
                    ExportEvent::Done(p) => (Event { progress: Some(1.0), done: Some(p.display().to_string()), error: None, cancelled: false }, true),
                    ExportEvent::Error(e) => (Event { progress: None, done: None, error: Some(e), cancelled: false }, true),
                    ExportEvent::Cancelled => (Event { progress: None, done: None, error: None, cancelled: true }, true),
                };
                let _ = app.emit("export", e);
                if last { cancel.store(true, Ordering::Relaxed); break; }
            }
        });
        Ok(())
    }

    pub fn cancel(&self) {
        if let Some(c) = self.cancel.lock().unwrap().as_ref() { c.store(true, Ordering::Relaxed); }
    }
}
