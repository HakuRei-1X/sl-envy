//! Playback: sound from the engine's audio player (the master clock) and a
//! picture stream from FFmpeg, paced to that clock. Frames that fall behind
//! are dropped instead of slowing the sound down.
use crate::frames::Frames;
use serde::Serialize;
use sl_envy_engine::{audio::AudioPreview, model::Project, preview};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Sender},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter};

/// The highest picture rate the stream asks for; the viewer rarely needs more.
const MAX_FPS: f64 = 30.0;

enum AudioCmd {
    Refresh(Project),
    Play(f64, Sender<Result<bool, String>>),
    Pause,
    Position(Sender<Option<f64>>),
}

/// The audio device lives on its own thread; this is how to reach it.
#[derive(Clone)]
struct Audio(Sender<AudioCmd>);

impl Audio {
    fn start(app: AppHandle) -> Self {
        let (tx, rx) = mpsc::channel::<AudioCmd>();
        thread::Builder::new().name("studio-audio".into()).spawn(move || {
            let mut audio = AudioPreview::new();
            loop {
                match rx.recv_timeout(Duration::from_millis(100)) {
                    Ok(AudioCmd::Refresh(project)) => audio.refresh_with(&project, || {}),
                    Ok(AudioCmd::Play(at, reply)) => {
                        if let Some(error) = audio.poll() { let _ = app.emit("notice", error); }
                        let result = if !audio.ready() {
                            Err("The sound is still being prepared, so this plays silently.".into())
                        } else {
                            audio.play(at).map(|_| audio.has_sound() && audio.position().is_some())
                        };
                        let _ = reply.send(result);
                    }
                    Ok(AudioCmd::Pause) => audio.pause(),
                    Ok(AudioCmd::Position(reply)) => { let _ = reply.send(audio.position()); }
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if let Some(error) = audio.poll() { let _ = app.emit("notice", error); }
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        }).expect("start the audio thread");
        Self(tx)
    }

    fn position(&self) -> Option<f64> {
        let (tx, rx) = mpsc::channel();
        self.0.send(AudioCmd::Position(tx)).ok()?;
        rx.recv_timeout(Duration::from_millis(200)).ok().flatten()
    }
}

#[derive(Clone, Serialize)]
pub struct Started {
    pub sound: bool,
    pub note: Option<String>,
}

#[derive(Clone, Serialize)]
struct Stopped {
    at: f64,
    error: Option<String>,
}

struct Run {
    stop: Arc<AtomicBool>,
    position: Arc<Mutex<f64>>,
}

pub struct Player {
    app: AppHandle,
    audio: Audio,
    run: Mutex<Option<Run>>,
}

impl Player {
    pub fn start(app: AppHandle) -> Self {
        Self { audio: Audio::start(app.clone()), app, run: Mutex::new(None) }
    }

    /// Call after every project change so the sound is ready by the time Play is pressed.
    pub fn set_project(&self, project: &Project) {
        let _ = self.audio.0.send(AudioCmd::Refresh(project.clone()));
    }

    pub fn play(&self, project: Project, frames: Arc<Frames>, at: f64, width: u32, height: u32) -> Result<Started, String> {
        self.pause();
        if project.clips.is_empty() { return Err("The project has no video yet.".into()); }
        let duration = project.duration();
        let at = if at >= duration - 0.05 { 0.0 } else { at.max(0.0) };
        let (tx, rx) = mpsc::channel();
        self.audio.0.send(AudioCmd::Play(at, tx)).map_err(|_| "The audio thread stopped.")?;
        let (sound, note) = match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(sound)) => (sound, None),
            Ok(Err(note)) => (false, Some(note)),
            Err(_) => (false, Some("The sound device did not answer, so this plays silently.".into())),
        };
        let stop = Arc::new(AtomicBool::new(false));
        let position = Arc::new(Mutex::new(at));
        *self.run.lock().unwrap() = Some(Run { stop: Arc::clone(&stop), position: Arc::clone(&position) });
        let (app, audio) = (self.app.clone(), self.audio.clone());
        thread::Builder::new().name("studio-playback".into()).spawn(move || {
            let error = stream(&project, &frames, &audio, sound, at, width, height, &stop, &position).err();
            if !stop.swap(true, Ordering::SeqCst) {
                let _ = audio.0.send(AudioCmd::Pause);
                let _ = app.emit("stopped", Stopped { at: *position.lock().unwrap(), error });
            }
        }).map_err(|e| e.to_string())?;
        Ok(Started { sound, note })
    }

    /// Stops playback and returns where it stopped.
    pub fn pause(&self) -> Option<f64> {
        let run = self.run.lock().unwrap().take()?;
        run.stop.store(true, Ordering::SeqCst);
        let _ = self.audio.0.send(AudioCmd::Pause);
        let at = *run.position.lock().unwrap();
        Some(at)
    }
}

#[allow(clippy::too_many_arguments)]
fn stream(project: &Project, frames: &Frames, audio: &Audio, sound: bool, at: f64, width: u32, height: u32,
          stop: &AtomicBool, position: &Mutex<f64>) -> Result<(), String> {
    let rate = project.fps.clamp(1.0, MAX_FPS);
    let mut stream = preview::Stream::start(project, width.min(1920), height.min(1080), at, rate)?;
    let duration = project.duration();
    let began = Instant::now();
    let clock = || if sound { audio.position().unwrap_or(at + began.elapsed().as_secs_f64()) }
                   else { at + began.elapsed().as_secs_f64() };
    let mut index = 0u64;
    while let Some(jpeg) = stream.next_jpeg()? {
        if stop.load(Ordering::SeqCst) { return Ok(()); }
        let time = at + index as f64 / rate;
        index += 1;
        if time > duration { break; }
        // Wait for the clock to reach this frame; skip it if the clock already passed it.
        loop {
            if stop.load(Ordering::SeqCst) { return Ok(()); }
            let now = clock();
            if now + 0.004 >= time { break; }
            thread::sleep(Duration::from_secs_f64((time - now).min(0.02)));
        }
        if clock() - time > 1.5 / rate { continue; }
        *position.lock().unwrap() = time;
        frames.show(jpeg, time);
    }
    // Let the sound reach the end of the timeline before stopping.
    while !stop.load(Ordering::SeqCst) && clock() < duration - 0.02 && began.elapsed().as_secs_f64() < duration - at + 1.0 {
        *position.lock().unwrap() = clock().min(duration);
        thread::sleep(Duration::from_millis(20));
    }
    *position.lock().unwrap() = duration;
    Ok(())
}
