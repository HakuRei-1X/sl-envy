#![cfg_attr(windows, windows_subsystem = "windows")]
//! Sl-Envy Studio: the Tauri front end. The page asks for things through
//! commands; pictures come back over the `slenvy://` protocol.
mod edit;
mod frames;
mod player;
mod view;

use edit::{update, DragRequest, DragResult, Edit, Session, Update};
use frames::Frames;
use player::{Player, Started};
use std::{path::PathBuf, sync::{Arc, Mutex}};
use tauri::{http, Manager, State};

struct App {
    session: Mutex<Option<Session>>,
    frames: Arc<Frames>,
    player: Player,
}

fn with_session<T>(app: &App, f: impl FnOnce(&mut Session) -> Result<T, String>) -> Result<T, String> {
    let mut session = app.session.lock().unwrap();
    f(session.as_mut().ok_or("Open a project first.")?)
}

/// Opens a project file: the path given, or one picked in a dialog.
#[tauri::command]
fn open_project(app: State<'_, App>, path: Option<String>) -> Result<Option<Update>, String> {
    let path = match path {
        Some(path) => PathBuf::from(path),
        None => match rfd::FileDialog::new().add_filter("Sl-Envy project", &["json"]).pick_file() {
            Some(path) => path,
            None => return Ok(None),
        },
    };
    let session = Session::open(path)?;
    let opened = update(&session);
    app.player.pause();
    app.player.set_project(&session.project);
    app.frames.set_project(session.project.clone());
    *app.session.lock().unwrap() = Some(session);
    Ok(Some(opened))
}

/// The project named on the command line, if any (double-clicked .json files).
#[tauri::command]
fn startup_project(app: State<'_, App>) -> Result<Option<Update>, String> {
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

/// Where an item lands while it is dragged (nothing changes until `edit`).
#[tauri::command]
fn drag(app: State<'_, App>, request: DragRequest) -> Result<DragResult, String> {
    with_session(&app, |session| session.drag(&request))
}

/// Applies an edit and returns the new project, or None when nothing changed.
#[tauri::command]
fn edit(app: State<'_, App>, edit: Edit) -> Result<Option<Update>, String> {
    with_session(&app, |session| {
        app.player.pause();
        if !session.apply(edit)? { return Ok(None); }
        app.player.set_project(&session.project);
        app.frames.set_project(session.project.clone());
        Ok(Some(update(session)))
    })
}

/// Plays from `at` with sound. Pictures arrive as `frame` events; `stopped`
/// comes when playback reaches the end.
#[tauri::command]
fn play(app: State<'_, App>, at: f64, width: u32, height: u32) -> Result<Started, String> {
    let project = app.session.lock().unwrap().as_ref().map(|s| s.project.clone()).ok_or("Open a project first.")?;
    app.player.play(project, Arc::clone(&app.frames), at, width, height)
}

/// Stops playback; returns where it stopped.
#[tauri::command]
fn pause(app: State<'_, App>) -> Option<f64> {
    app.player.pause()
}

/// Saves the project; `save_as` asks for a new file and keeps the old one.
#[tauri::command]
fn save(app: State<'_, App>, save_as: bool) -> Result<Option<Update>, String> {
    let current = app.session.lock().unwrap().as_ref().and_then(|s| s.path.clone());
    let target = if save_as || current.is_none() {
        match rfd::FileDialog::new().add_filter("Sl-Envy project", &["json"])
            .set_file_name("Sl-Envy Project.json").save_file() {
            Some(path) => Some(path),
            None => return Ok(None),
        }
    } else { None };
    with_session(&app, |session| {
        session.save(target)?;
        Ok(Some(update(session)))
    })
}

fn main() {
    tauri::Builder::default()
        .setup(|tauri_app| {
            let handle = tauri_app.handle().clone();
            tauri_app.manage(App {
                session: Mutex::default(),
                frames: Arc::new(Frames::start(handle.clone())),
                player: Player::start(handle),
            });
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
        .invoke_handler(tauri::generate_handler![open_project, startup_project, request_frame, drag, edit, save, play, pause])
        .run(tauri::generate_context!())
        .expect("Sl-Envy Studio could not start");
}
