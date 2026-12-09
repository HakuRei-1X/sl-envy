//! Bringing files into a project: video clips go on the video track,
//! sounds become audio tracks at the playhead, pictures become overlays.
//! Probing runs before the project is touched, so it can run off the UI thread.
use crate::{media, model::{AudioTrack, Clip, ImageOverlay, Project}};
use std::path::{Path, PathBuf};

pub enum Imported { Video(Clip), Audio(AudioTrack), Image(ImageOverlay) }

pub const VIDEO: &[&str] = &["mp4", "mov", "mkv", "avi", "webm"];
pub const AUDIO: &[&str] = &["mp3", "wav", "m4a", "flac", "ogg", "aac"];
pub const IMAGE: &[&str] = &["png", "jpg", "jpeg", "webp", "bmp", "gif"];

fn ext(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

fn name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Reads each file. Returns what could be imported and one line per failure.
pub fn prepare(paths: &[PathBuf], at: f64) -> (Vec<Imported>, Vec<String>) {
    let mut out = Vec::new();
    let mut errors = Vec::new();
    for path in paths {
        let e = ext(path);
        let result = if VIDEO.contains(&e.as_str()) {
            media::probe(path).map(Imported::Video)
        } else if AUDIO.contains(&e.as_str()) {
            media::probe_audio_duration(path).map(|length| Imported::Audio(AudioTrack {
                path: path.clone(), name: name(path), start: at, length, media_duration: Some(length), ..Default::default() }))
        } else if IMAGE.contains(&e.as_str()) {
            Ok(Imported::Image(ImageOverlay { path: path.clone(), name: name(path), start: at, end: at + 3.0, ..Default::default() }))
        } else {
            Err("not a video, sound or picture".into())
        };
        match result { Ok(item) => out.push(item), Err(error) => errors.push(format!("{}: {error}", name(path))) }
    }
    (out, errors)
}

/// Adds prepared items. Returns how many were added.
pub fn add(p: &mut Project, items: Vec<Imported>) -> usize {
    let count = items.len();
    for item in items {
        match item {
            Imported::Video(clip) => {
                if p.clips.is_empty() { p.fps = clip.fps.clamp(24.0, 240.0); }
                p.clips.push(clip);
            }
            Imported::Audio(track) => p.audio_tracks.push(track),
            Imported::Image(mut image) => {
                let total = p.duration();
                if total > image.start + 0.1 { image.end = image.end.min(total); }
                p.images.push(image);
            }
        }
    }
    count
}
