//! The preview worker: renders the newest requested time as a JPEG on its own
//! thread, keeps the latest picture for the `slenvy://frame` protocol, and
//! tells the page when one is ready. Older requests are dropped, so scrubbing
//! never queues up stale frames.
use serde::Serialize;
use sl_envy_engine::{model::Project, preview};
use std::{
    sync::{Arc, Condvar, Mutex},
    thread,
    time::Instant,
};
use tauri::{AppHandle, Emitter};

#[derive(Clone, Copy, PartialEq)]
struct Request {
    at: f64,
    width: u32,
    height: u32,
}

#[derive(Default)]
struct Shared {
    project: Option<Arc<Project>>,
    /// Bumped whenever the project changes, so the same time renders again.
    revision: u64,
    wanted: Option<Request>,
    latest: Option<Arc<Vec<u8>>>,
    /// Numbers every picture the page hears about, from either source.
    shown: u64,
}

/// What the page hears when a picture is ready (or failed).
#[derive(Clone, Serialize)]
struct FrameEvent {
    id: u64,
    at: f64,
    ms: u64,
    error: Option<String>,
}

pub struct Frames {
    app: AppHandle,
    shared: Arc<(Mutex<Shared>, Condvar)>,
}

impl Frames {
    pub fn start(app: AppHandle) -> Self {
        let shared = Arc::new((Mutex::new(Shared::default()), Condvar::new()));
        let worker = Arc::clone(&shared);
        let handle = app.clone();
        thread::Builder::new()
            .name("studio-preview".into())
            .spawn(move || run(handle, worker))
            .expect("start the preview worker");
        Self { app, shared }
    }

    /// Shows a picture from playback right away.
    pub fn show(&self, jpeg: Vec<u8>, at: f64) {
        let id = {
            let mut shared = self.shared.0.lock().unwrap();
            shared.latest = Some(Arc::new(jpeg));
            shared.shown += 1;
            shared.shown
        };
        let _ = self.app.emit("frame", FrameEvent { id, at, ms: 0, error: None });
    }

    pub fn set_project(&self, project: Project) {
        let (lock, wake) = &*self.shared;
        let mut shared = lock.lock().unwrap();
        shared.project = Some(Arc::new(project));
        shared.revision += 1;
        shared.latest = None;
        wake.notify_one();
    }

    pub fn request(&self, at: f64, width: u32, height: u32) {
        let (lock, wake) = &*self.shared;
        lock.lock().unwrap().wanted = Some(Request { at, width, height });
        wake.notify_one();
    }

    pub fn latest(&self) -> Option<Arc<Vec<u8>>> {
        self.shared.0.lock().unwrap().latest.clone()
    }
}

fn run(app: AppHandle, shared: Arc<(Mutex<Shared>, Condvar)>) {
    let (lock, wake) = &*shared;
    let mut done: Option<(Request, u64)> = None;
    loop {
        let (request, project, revision) = {
            let mut state = lock.lock().unwrap();
            loop {
                let pending = state.wanted.filter(|r| done != Some((*r, state.revision)));
                match (pending, &state.project) {
                    (Some(request), Some(project)) => break (request, Arc::clone(project), state.revision),
                    _ => state = wake.wait(state).unwrap(),
                }
            }
        };
        let began = Instant::now();
        let result = preview::still_jpeg(&project, request.width, request.height, request.at);
        done = Some((request, revision));
        let (id, error) = {
            let mut state = lock.lock().unwrap();
            if state.revision != revision { continue; }
            state.shown += 1;
            match result {
                Ok(jpeg) => { state.latest = Some(Arc::new(jpeg)); (state.shown, None) }
                Err(error) => (state.shown, Some(error)),
            }
        };
        let _ = app.emit("frame", FrameEvent { id, at: request.at, ms: began.elapsed().as_millis() as u64, error });
    }
}
