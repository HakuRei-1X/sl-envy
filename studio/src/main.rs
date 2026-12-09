#![cfg_attr(windows, windows_subsystem = "windows")]
//! Sl-Envy Studio: the Tauri front end. The page asks for things through
//! commands; pictures come back over the `slenvy://` protocol.
mod frames;
mod view;

use frames::Frames;
use sl_envy_engine::model::Project;
use std::{fs, path::PathBuf, sync::Mutex};
use tauri::{http, Manager, State};

/// The open project. Phase 3 edits it; for now it is only kept.
#[derive(Default)]
#[allow(dead_code)]
struct Session {
    project: Option<Project>,
    path: Option<PathBuf>,
}

struct App {
    session: Mutex<Session>,
    frames: Frames,
}

/// Opens a project file: the path given, or one picked in a dialog.
#[tauri::command]
fn open_project(app: State<'_, App>, path: Option<String>) -> Result<Option<view::ProjectView>, String> {
    let path = match path {
        Some(path) => PathBuf::from(path),
        None => match rfd::FileDialog::new().add_filter("Sl-Envy project", &["json"]).pick_file() {
            Some(path) => path,
            None => return Ok(None),
        },
    };
    let text = fs::read_to_string(&path).map_err(|e| format!("Could not read {}: {e}", path.display()))?;
    let mut project: Project = serde_json::from_str(&text).map_err(|e| format!("Not an Sl-Envy project: {e}"))?;
    project.assign_media_colors();
    let view = view::ProjectView::new(&project, &path);
    app.frames.set_project(project.clone());
    *app.session.lock().unwrap() = Session { project: Some(project), path: Some(path) };
    Ok(Some(view))
}

/// The project named on the command line, if any (double-clicked .json files).
#[tauri::command]
fn startup_project(app: State<'_, App>) -> Result<Option<view::ProjectView>, String> {
    match std::env::args().nth(1).filter(|arg| arg.ends_with(".json")) {
        Some(path) => open_project(app, Some(path)),
        None => Ok(None),
    }
}

/// Asks for the picture at `at`. Only the newest request is rendered; the page
/// hears a `frame` event when it is ready.
#[tauri::command]
fn request_frame(app: State<'_, App>, at: f64, width: u32, height: u32) {
    app.frames.request(at, width, height);
}

fn main() {
    tauri::Builder::default()
        .setup(|tauri_app| {
            let handle = tauri_app.handle().clone();
            tauri_app.manage(App { session: Mutex::default(), frames: Frames::start(handle) });
            Ok(())
        })
        .register_uri_scheme_protocol("slenvy", |ctx, request| {
            let app = ctx.app_handle().state::<App>();
            let frame = (request.uri().path() == "/frame").then(|| app.frames.latest()).flatten();
            match frame {
                Some(jpeg) => http::Response::builder()
                    .header("Content-Type", "image/jpeg")
                    .header("Cache-Control", "no-store")
                    .header("Access-Control-Allow-Origin", "*")
                    .body(jpeg.to_vec())
                    .unwrap(),
                None => http::Response::builder().status(404).body(Vec::new()).unwrap(),
            }
        })
        .invoke_handler(tauri::generate_handler![open_project, startup_project, request_frame])
        .run(tauri::generate_context!())
        .expect("Sl-Envy Studio could not start");
}
