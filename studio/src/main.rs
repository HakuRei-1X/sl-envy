#![cfg_attr(windows, windows_subsystem = "windows")]
//! Sl-Envy Studio: the Tauri front end. The page asks for things through
//! commands; pictures come back over the `slenvy://` protocol.
mod celine;
mod deliver;
mod edit;
mod frames;
mod library;
mod stream;
mod native;
mod player;
mod speech;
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
    deliver: deliver::Deliver,
    stream: stream::Stream,
    captions: speech::Job,
}

fn with_session<T>(app: &App, f: impl FnOnce(&mut Session) -> Result<T, String>) -> Result<T, String> {
    let mut session = app.session.lock().unwrap();
    f(session.as_mut().ok_or("Open a project first.")?)
}

/// Opens a project file: the path given, or one picked in a dialog.
#[tauri::command]
fn ai_settings() -> celine::AiStatus { celine::status() }

#[tauri::command]
fn set_ai_settings(prefs: sl_envy_engine::assistant::AiPrefs) -> Result<celine::AiStatus, String> {
    sl_envy_engine::assistant::save_ai_prefs(&prefs)?;
    Ok(celine::status())
}

/// Picks the runtime folder (kind "folder") or a GGUF model file.
#[tauri::command]
fn pick_ai_path(kind: String) -> Option<String> {
    let dialog = rfd::FileDialog::new();
    let picked = if kind == "folder" { dialog.set_title("Folder with llama-completion.exe and model.gguf").pick_folder() }
        else { dialog.add_filter("GGUF model", &["gguf"]).pick_file() };
    picked.map(|p| p.display().to_string())
}

#[tauri::command]
fn open_project(app: State<'_, App>, path: Option<String>) -> Result<Option<Update>, String> {
    let path = match path {
        Some(path) => PathBuf::from(path),
        None => match rfd::FileDialog::new().add_filter("Sl-Envy project", &["json", "lyricsproj"]).pick_file() {
            Some(path) => path,
            None => return Ok(None),
        },
    };
    let legacy = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("lyricsproj"));
    let session = if legacy {
        // Old web-editor archives open as a new, unsaved project; the
        // .lyricsproj itself is never written to.
        let report = sl_envy_engine::legacy::import(&path)?;
        let mut session = Session::new_project();
        session.adopt(report.project);
        session
    } else { Session::open(path.clone())? };
    if !legacy { library::remember(&path, &session.project.name); }
    let opened = update(&session);
    app.player.pause();
    app.player.set_project(&session.project);
    app.frames.set_project(session.project.clone());
    *app.session.lock().unwrap() = Some(session);
    Ok(Some(opened))
}

/// Starts a new, empty project.
#[tauri::command]
fn new_project(app: State<'_, App>) -> Update {
    let session = Session::new_project();
    let opened = update(&session);
    app.player.pause();
    app.player.set_project(&session.project);
    app.frames.set_project(session.project.clone());
    *app.session.lock().unwrap() = Some(session);
    opened
}

/// Picks videos, sounds or pictures and adds them (sounds and pictures at
/// the playhead). Returns the new project and any files that failed.
#[tauri::command]
async fn import_media(app: State<'_, App>, at: f64) -> Result<Option<serde_json::Value>, String> {
    use sl_envy_engine::import;
    if app.session.lock().unwrap().is_none() { return Err("Open or start a project first.".into()); }
    let all: Vec<&str> = [import::VIDEO, import::AUDIO, import::IMAGE].concat();
    let mut dialog = rfd::AsyncFileDialog::new();
    if let Some(medal) = library::medal_folder() { dialog = dialog.set_directory(medal); }
    let Some(paths) = dialog.add_filter("Media", &all).add_filter("Video", import::VIDEO)
        .add_filter("Audio", import::AUDIO).add_filter("Pictures", import::IMAGE).pick_files().await else { return Ok(None) };
    let paths: Vec<PathBuf> = paths.into_iter().map(|f| f.path().to_path_buf()).collect();
    let (items, errors) = tauri::async_runtime::spawn_blocking(move || import::prepare(&paths, at)).await.map_err(|e| e.to_string())?;
    with_session(&app, |session| {
        let added = session.import(items);
        app.player.pause();
        app.player.set_project(&session.project);
        app.frames.set_project(session.project.clone());
        Ok(Some(serde_json::json!({ "update": update(session), "added": added, "errors": errors })))
    })
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 3 <= bytes.len() {
            out.push(u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?, 16).ok()?);
            i += 3;
        } else {
            out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// What the page needs to play the edit with its own video decoder.
#[tauri::command]
fn native_plan(app: State<'_, App>) -> Result<native::Plan, String> { with_session(&app, |s| Ok(native::plan(&s.project))) }

/// Where the viewer's picture stream is served.
#[tauri::command]
fn stream_url(app: State<'_, App>) -> String { app.stream.url.clone() }

#[tauri::command]
fn places() -> library::Places { library::places() }

/// Bookmarks a folder: the one given, or one picked in a dialog.
#[tauri::command]
fn add_bookmark(path: Option<String>) -> Result<Option<library::Places>, String> {
    let path = match path { Some(p) => PathBuf::from(p), None => match rfd::FileDialog::new().set_title("Bookmark a folder").pick_folder() { Some(p) => p, None => return Ok(None) } };
    library::add_bookmark(&path).map(Some)
}

#[tauri::command]
fn remove_bookmark(path: String) -> Result<library::Places, String> { library::remove_bookmark(&path) }

#[tauri::command]
fn choose_medal_folder() -> Result<Option<library::Places>, String> {
    let mut dialog = rfd::FileDialog::new().set_title("Folder where Medal saves your clips");
    if let Some(medal) = library::medal_folder() { dialog = dialog.set_directory(medal); }
    let Some(path) = dialog.pick_folder() else { return Ok(None) };
    library::set_medal_folder(&path)?;
    Ok(Some(library::places()))
}

#[tauri::command]
async fn list_folder(path: String) -> Result<Vec<library::Clip>, String> {
    tauri::async_runtime::spawn_blocking(move || library::list(std::path::Path::new(&path))).await.map_err(|e| e.to_string())
}

/// Adds files picked in the library (sounds and pictures at the playhead).
#[tauri::command]
async fn import_paths(app: State<'_, App>, paths: Vec<String>, at: f64) -> Result<serde_json::Value, String> {
    use sl_envy_engine::import;
    if app.session.lock().unwrap().is_none() { *app.session.lock().unwrap() = Some(Session::new_project()); }
    let paths: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
    let (items, errors) = tauri::async_runtime::spawn_blocking(move || import::prepare(&paths, at)).await.map_err(|e| e.to_string())?;
    with_session(&app, |session| {
        let added = session.import(items);
        app.player.pause();
        app.player.set_project(&session.project);
        app.frames.set_project(session.project.clone());
        Ok(serde_json::json!({ "update": update(session), "added": added, "errors": errors }))
    })
}

/// Replaces the captions with an .srt file, as one undoable step.
#[tauri::command]
fn import_srt(app: State<'_, App>) -> Result<Option<Update>, String> {
    let Some(path) = rfd::FileDialog::new().add_filter("Subtitles", &["srt"]).pick_file() else { return Ok(None) };
    let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let lines = sl_envy_engine::srt::parse_srt(&text);
    if lines.is_empty() { return Err("That file has no captions in it.".into()); }
    with_session(&app, |session| {
        let mut project = session.project.clone();
        project.lyrics = lines;
        session.adopt(project);
        app.frames.set_project(session.project.clone());
        app.player.set_project(&session.project);
        Ok(Some(update(session)))
    })
}

/// Writes the captions to an .srt file.
#[tauri::command]
fn export_srt(app: State<'_, App>) -> Result<Option<String>, String> {
    let (name, text) = with_session(&app, |s| Ok((s.project.name.clone(), sl_envy_engine::srt::to_srt(&s.project.lyrics))))?;
    let Some(path) = rfd::FileDialog::new().add_filter("Subtitles", &["srt"]).set_file_name(format!("{name}.srt")).save_file() else { return Ok(None) };
    std::fs::write(&path, text).map_err(|e| e.to_string())?;
    Ok(Some(path.display().to_string()))
}

#[tauri::command]
fn recent_projects() -> Vec<library::Recent> { library::recent() }

#[tauri::command]
fn autosaves() -> Vec<library::Draft> { library::autosaves() }

/// Reopens an autosaved draft as an unsaved project; later autosaves keep
/// writing to the same draft.
#[tauri::command]
fn open_autosave(app: State<'_, App>, path: String) -> Result<Update, String> {
    let draft = PathBuf::from(&path);
    let mut session = Session::open(draft.clone())?;
    session.path = None;
    let project = session.project.clone();
    session.history.recovered(&project);
    session.history.draft = Some(draft);
    let opened = update(&session);
    app.player.pause();
    app.player.set_project(&session.project);
    app.frames.set_project(session.project.clone());
    *app.session.lock().unwrap() = Some(session);
    Ok(opened)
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
    let job = app.captions.clone();
    let turn = tauri::async_runtime::spawn_blocking(move || celine::ask(&worker, &job, &request, &history, &base, playhead))
        .await.map_err(|e| e.to_string())??;
    let views = turn.drafts.iter().map(|d| celine::DraftView { title: d.title.clone(), lines: d.lines.clone() }).collect();
    let snapshot = serde_json::to_vec(&project).unwrap_or_default();
    *app.drafts.held.lock().unwrap() = Some((snapshot, turn.drafts.into_iter().map(|d| d.project).collect()));
    Ok(celine::Answer { reply: turn.reply, drafts: views, action: turn.action })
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

/// Asks where to save, then exports to MP4. Progress comes as `export` events.
#[tauri::command]
fn export_video(handle: tauri::AppHandle, app: State<'_, App>, platform: String, quality: String) -> Result<Option<String>, String> {
    let project = with_session(&app, |s| Ok(s.project.clone()))?;
    let name = if project.name.trim().is_empty() { "Sl-Envy export".to_owned() } else { project.name.clone() };
    let Some(path) = rfd::FileDialog::new().add_filter("MP4", &["mp4"]).set_file_name(format!("{name}.mp4")).save_file() else { return Ok(None) };
    app.player.pause();
    app.deliver.start(handle, project, path.clone(), deliver::settings(&platform, &quality))?;
    Ok(Some(path.display().to_string()))
}

#[tauri::command]
fn cancel_export(app: State<'_, App>) { app.deliver.cancel(); }

/// Shows an exported file in Explorer.
#[tauri::command]
fn reveal(path: String) {
    #[cfg(windows)]
    { let _ = std::process::Command::new("explorer").arg(format!("/select,{path}")).spawn(); }
    #[cfg(not(windows))]
    { let _ = path; }
}

/// The Look page's settings for the whole video.
#[tauri::command]
fn look(app: State<'_, App>) -> Result<sl_envy_engine::inspect::Inspection, String> {
    with_session(&app, |s| Ok(sl_envy_engine::inspect::look(&s.project)))
}

/// The preferences panel's settings and the Whisper models on this PC.
#[tauri::command]
fn preferences() -> speech::PrefsView { speech::view() }

#[tauri::command]
fn set_preferences(prefs: speech::Prefs) -> Result<speech::PrefsView, String> {
    let view = speech::save(&prefs)?;
    sl_envy_engine::storage::set_autosave_seconds(view.prefs.autosave_seconds);
    Ok(view)
}

/// Transcribes the timeline's sound with Whisper and replaces the captions,
/// as one undoable step.
#[tauri::command]
async fn generate_captions(app: State<'_, App>) -> Result<Update, String> {
    let project = with_session(&app, |s| Ok(s.project.clone()))?;
    let job = app.captions.clone();
    let cues = tauri::async_runtime::spawn_blocking(move || speech::captions(project, &job)).await.map_err(|e| e.to_string())??;
    if cues.is_empty() { return Err("Whisper didn't hear any words.".into()); }
    with_session(&app, |session| {
        let mut next = session.project.clone();
        next.lyrics = cues;
        session.adopt(next);
        app.frames.set_project(session.project.clone());
        app.player.set_project(&session.project);
        Ok(update(session))
    })
}

#[tauri::command]
fn cancel_captions(app: State<'_, App>) { app.captions.cancel(); }

/// Finds the beats of the song so cuts can snap to them.
#[tauri::command]
async fn detect_beats(app: State<'_, App>) -> Result<Update, String> {
    let path = with_session(&app, |s| speech::beat_source(&s.project).ok_or_else(|| "Add a song first.".to_string()))?;
    let found = path.clone();
    let times = tauri::async_runtime::spawn_blocking(move || sl_envy_engine::beats::detect(&found)).await.map_err(|e| e.to_string())??;
    if times.is_empty() { return Err("No beats found in that song.".into()); }
    with_session(&app, |session| {
        let mut next = session.project.clone();
        next.detected_beats.insert(path, times);
        session.adopt(next);
        app.player.set_project(&session.project);
        Ok(update(session))
    })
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
        if let Some(path) = &session.path { library::remember(path, &session.project.name); }
        Ok(Some(update(session)))
    })
}

fn main() {
    tauri::Builder::default()
        .setup(|tauri_app| {
            let handle = tauri_app.handle().clone();
            let frames = Arc::new(Frames::start(handle.clone()));
            let stream = stream::start(Arc::clone(&frames));
            tauri_app.manage(App {
                stream,
                session: Mutex::default(),
                frames,
                player: Player::start(handle),
                waves: Mutex::default(),
                drafts: celine::Drafts::default(),
                deliver: deliver::Deliver::default(),
                captions: speech::Job::default(),
            });
            // Autosave: drafts go to the shared Recovery folder on Classic's interval.
            sl_envy_engine::storage::set_autosave_seconds(library::autosave_seconds());
            let saver = tauri_app.handle().clone();
            std::thread::spawn(move || loop {
                std::thread::sleep(std::time::Duration::from_secs(5));
                if let Some(session) = saver.state::<App>().session.lock().unwrap().as_mut() { let _ = session.history.sync(false); }
            });
            Ok(())
        })
        .register_asynchronous_uri_scheme_protocol("slenvy", |ctx, request, responder| {
            let ok = |mime: &str, body: Vec<u8>, cache: &str| http::Response::builder()
                .header("Content-Type", mime).header("Cache-Control", cache)
                .header("Access-Control-Allow-Origin", "*").body(body).unwrap();
            let missing = || http::Response::builder().status(404).body(Vec::new()).unwrap();
            match request.uri().path() {
                "/frame" => {
                    let app = ctx.app_handle().state::<App>();
                    responder.respond(match app.frames.latest() { Some(jpeg) => ok("image/jpeg", jpeg.to_vec(), "no-store"), None => missing() });
                }
                "/thumb" => {
                    let query = request.uri().query().unwrap_or("").to_string();
                    std::thread::spawn(move || {
                        let path = query.split('&').find_map(|kv| kv.strip_prefix("path="))
                            .and_then(|v| percent_decode(v));
                        responder.respond(match path.map(|p| library::thumbnail(std::path::Path::new(&p))) {
                            Some(Ok(jpeg)) => ok("image/jpeg", jpeg, "max-age=86400"),
                            _ => missing(),
                        });
                    });
                }
                _ => responder.respond(missing()),
            }
        })
        .invoke_handler(tauri::generate_handler![preferences, set_preferences, generate_captions, cancel_captions, detect_beats, native_plan, stream_url, import_srt, export_srt, places, add_bookmark, remove_bookmark, choose_medal_folder, list_folder, import_paths, recent_projects, autosaves, open_autosave, ai_settings, set_ai_settings, pick_ai_path, open_project, startup_project, request_frame, drag, edit, inspect, waveform, celine, preview_draft, keep_draft, new_project, import_media, lyric_guess, lyric_search, lyric_check, export_video, cancel_export, reveal, look, save, play, pause])
        .run(tauri::generate_context!())
        .expect("Sl-Envy Studio could not start");
}
