//! What the page needs to draw a project: plain numbers and names, no engine types.
use serde::Serialize;
use sl_envy_engine::{beats, items::Item as Id, model::Project};
use std::path::Path;

#[derive(Serialize)]
pub struct ProjectView {
    pub name: String,
    pub path: String,
    pub duration: f64,
    pub fps: f64,
    pub width: u32,
    pub height: u32,
    pub media: Vec<MediaItem>,
    pub clips: Vec<Item>,
    pub lyrics: Vec<Item>,
    pub audio: Vec<Item>,
    pub images: Vec<Item>,
    pub beats: Vec<f64>,
}

#[derive(Serialize)]
pub struct MediaItem {
    pub name: String,
    pub kind: &'static str,
    /// The media color the egui editor shows, as `#rrggbb`.
    pub color: Option<String>,
}

#[derive(Serialize)]
pub struct Item {
    /// What to send back to edit it; None for things this page can't edit yet.
    pub id: Option<Id>,
    pub name: String,
    pub start: f64,
    pub end: f64,
    pub track: u32,
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn hex(rgb: Option<[u8; 3]>) -> Option<String> {
    rgb.map(|[r, g, b]| format!("#{r:02x}{g:02x}{b:02x}"))
}

impl ProjectView {
    pub fn new(project: &Project, path: Option<&Path>) -> Self {
        let duration = project.duration();
        let full = project.full_duration();
        let mut media: Vec<MediaItem> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut add = |path: &Path, name: &str, kind, color| {
            if seen.insert(path.to_path_buf()) {
                let name = if name.trim().is_empty() { file_name(path) } else { name.to_owned() };
                media.push(MediaItem { name, kind, color: hex(color) });
            }
        };
        for clip in &project.clips {
            add(&clip.path, &clip.name, "video", clip.timeline_color);
        }
        if let Some(song) = &project.song {
            add(song, &file_name(song), "audio", project.song_color);
        }
        for track in &project.audio_tracks {
            add(&track.path, &track.name, "audio", track.timeline_color);
        }
        for image in &project.images {
            add(&image.path, &image.name, "image", None);
        }
        let clips = project.clips.iter().zip(project.clip_starts())
            .enumerate().map(|(i, (clip, start))| Item { id: Some(Id::Clip(i)), name: clip.name.clone(), start, end: start + clip.duration(), track: clip.track })
            .collect();
        let lyrics = project.lyrics.iter().enumerate()
            .map(|(i, line)| Item { id: Some(Id::Lyric(i)), name: line.text.clone(), start: line.start, end: line.end, track: 0 })
            .collect();
        let mut audio: Vec<Item> = project.song.iter()
            .map(|song| Item { id: None, name: file_name(song), start: 0.0, end: project.song_duration.unwrap_or(full), track: 0 })
            .collect();
        audio.extend(project.audio_tracks.iter().enumerate().filter_map(|(i, track)| {
            let (start, end) = track.range(full)?;
            Some(Item { id: Some(Id::Audio(i)), name: track.name.clone(), start, end, track: i as u32 + 1 })
        }));
        let images = project.images.iter().enumerate().filter_map(|(i, image)| {
            let (start, end) = project.image_range(image)?;
            Some(Item { id: Some(Id::Image(i)), name: image.name.clone(), start, end, track: 0 })
        }).collect();
        let name = if project.name.trim().is_empty() {
            path.and_then(Path::file_stem).map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Untitled".into())
        } else {
            project.name.clone()
        };
        Self {
            name,
            path: path.map(|p| p.display().to_string()).unwrap_or_default(),
            duration,
            fps: project.fps,
            width: project.export_width,
            height: project.export_height,
            media,
            clips,
            lyrics,
            audio,
            images,
            beats: beats::timeline_beats(project),
        }
    }
}
