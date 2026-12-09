#![cfg_attr(windows, windows_subsystem = "windows")]
//! Sl-Envy Studio: the Tauri front end. The page asks for things through
//! commands; pictures come back over the `slenvy://` protocol.
mod celine;
mod edit;
mod frames;
mod player;
mod view;

use edit::{update, DragRequest, DragResult, Edit, Session, Update};
use frames::Frames;
use player::{Player, Started};
use std::{collections::HashMap, path::PathBuf, sync::{Arc, Mutex}};
use sl_envy_engine::waveform::Wave;
use tauri::{http, Manager, State};

struct App {
    session: Mutex<Option<Session>>,
    frames: Arc<Frames>,
    player: Player,
    /// Decoded waveforms by source file; None when a file has no sound.
    waves: Mutex<HashMap<PathBuf, Option<Arc<Wave>>>>,
    drafts: celine::Drafts,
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

/// The inspector's properties for one item, or None when it is gone.
#[tauri::command]
fn inspect(app: State<'_, App>, item: sl_envy_engine::items::Item) -> Result<Option<sl_envy_engine::inspect::Inspection>, String> {
    with_session(&app, |session| Ok(sl_envy_engine::inspect::inspect(&session.project, item)))
}

/// The waveform of one of the project's sound sources, decoded once.
#[tauri::command]
async fn waveform(app: State<'_, App>, path: String) -> Result<Option<serde_json::Value>, String> {
    let path = PathBuf::from(path);
    let known = with_session(&app, |s| {
        let p = &s.project;
        Ok(p.clips.iter().map(|c| &c.path).chain(p.audio_tracks.iter().map(|t| &t.path)).chain(p.song.iter()).any(|x| *x == path))
    })?;
    if !known { return Err("That file is not part of this project.".into()); }
    let cached = app.waves.lock().unwrap().get(&path).cloned();
    let wave = match cached {
        Some(wave) => wave,
        None => {
            let source = path.clone();
            let wave = tauri::async_runtime::spawn_blocking(move || sl_envy_engine::waveform::decode(&source))
                .await.map_err(|e| e.to_string())?.map(Arc::new);
            app.waves.lock().unwrap().insert(path, wave.clone());
            wave
        }
    };
    Ok(wave.map(|w| serde_json::json!({ "peaks": w.peaks, "pps": w.pps })))
}

/// One chat turn with Céline. Drafts stay here until kept or dropped.
#[tauri::command]
async fn celine(handle: tauri::AppHandle, app: State<'_, App>, request: String, history: Vec<String>, playhead: f64) -> Result<celine::Answer, String> {
    let project = with_session(&app, |s| Ok(s.project.clone()))?;
    celine::step(&handle, "Reading your project");
    let worker = handle.clone();
    let base = project.clone();
    let (reply, drafts) = tauri::async_runtime::spawn_blocking(move || celine::ask(&worker, &request, &history, &base, playhead))
        .await.map_err(|e| e.to_string())??;
    let views = drafts.iter().map(|d| celine::DraftView { title: d.title.clone(), lines: d.lines.clone() }).collect();
    let snapshot = serde_json::to_vec(&project).unwrap_or_default();
    *app.drafts.held.lock().unwrap() = Some((snapshot, drafts.into_iter().map(|d| d.project).collect()));
    Ok(celine::Answer { reply, drafts: views })
}

/// Shows a draft in the viewer without changing the project (None: stop).
#[tauri::command]
fn preview_draft(app: State<'_, App>, index: Option<usize>) -> Result<(), String> {
    let draft = index.and_then(|i| app.drafts.held.lock().unwrap().as_ref().and_then(|(_, d)| d.get(i).cloned()));
    let project = match draft { Some(p) => p, None => with_session(&app, |s| Ok(s.project.clone()))? };
    app.player.pause();
    app.frames.set_project(project);
    Ok(())
}

/// Keeps a draft as one undoable edit.
#[tauri::command]
fn keep_draft(app: State<'_, App>, index: usize) -> Result<Update, String> {
    let held = app.drafts.held.lock().unwrap().take();
    let Some((snapshot, mut drafts)) = held else { return Err("That draft is gone. Ask again.".into()) };
    if index >= drafts.len() { return Err("That draft is gone. Ask again.".into()); }
    with_session(&app, |session| {
        if serde_json::to_vec(&session.project).unwrap_or_default() != snapshot {
            return Err("The project changed since I made that draft. Ask me again.".into());
        }
        app.player.pause();
        session.adopt(drafts.swap_remove(index));
        app.player.set_project(&session.project);
        app.frames.set_project(session.project.clone());
        Ok(update(session))
    })
}

/// The song's artist and title from its tags or file name.
#[tauri::command]
fn lyric_guess(app: State<'_, App>) -> Result<serde_json::Value, String> {
    let (query, seconds) = with_session(&app, |s| Ok((sl_envy_engine::lyric_check::guess(&s.project), s.project.song_duration)))?;
    Ok(serde_json::json!({ "query": query, "seconds": seconds }))
}

/// Searches the online lyrics database and marks the likeliest match.
#[tauri::command]
async fn lyric_search(query: String, title: String, seconds: Option<f64>) -> Result<serde_json::Value, String> {
    use sl_envy_engine::lyric_check as lc;
    let found = tauri::async_runtime::spawn_blocking(move || lc::search(&query)).await.map_err(|e| e.to_string())??;
    let best = lc::best(&found, &lc::Query { artist: String::new(), title }, seconds);
    Ok(serde_json::json!({ "found": found, "best": best }))
}

/// Lines a published lyric up with the project's lyric lines.
#[tauri::command]
fn lyric_check(app: State<'_, App>, plain: Option<String>, synced: Option<String>) -> Result<serde_json::Value, String> {
    use sl_envy_engine::lyric_check as lc;
    let candidate = lc::Candidate { id: 0, title: String::new(), artist: String::new(), album: None, duration: None, plain, synced, instrumental: false };
    let published = lc::lines(&candidate);
    let transcript = with_session(&app, |s| Ok(s.project.lyrics.iter().map(|l| l.text.clone()).collect::<Vec<_>>()))?;
    let check = lc::check(&transcript, &published);
    Ok(serde_json::json!({ "check": check, "published": published }))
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
                waves: Mutex::default(),
                drafts: celine::Drafts::default(),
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
        .invoke_handler(tauri::generate_handler![open_project, startup_project, request_frame, drag, edit, inspect, waveform, celine, preview_draft, keep_draft, lyric_guess, lyric_search, lyric_check, save, play, pause])
        .run(tauri::generate_context!())
        .expect("Sl-Envy Studio could not start");
}
