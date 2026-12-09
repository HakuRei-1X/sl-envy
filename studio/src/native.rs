//! Fast preview plan: what the page needs to play the edit with the
//! WebView's own hardware video decoder (like Classic's native path). The
//! page plays the source files directly and draws captions on top; the exact
//! FFmpeg picture comes back whenever playback pauses.
use serde::Serialize;
use sl_envy_engine::model::{Project, VerticalPosition};

#[derive(Serialize)]
pub struct Segment { pub start: f64, pub end: f64, pub path: String, pub source: f64, pub speed: f64 }

#[derive(Serialize)]
pub struct Sound { pub path: String, pub start: f64, pub source: f64, pub length: f64, pub speed: f64, pub volume: f32 }

#[derive(Serialize)]
pub struct Caption { pub start: f64, pub end: f64, pub text: String }

#[derive(Serialize)]
pub struct Look { pub size: f32, pub bold: bool, pub italic: bool, pub uppercase: bool, pub outline: f32, pub outline_color: String,
    pub color: String, pub margin: f32, pub vertical: &'static str, pub height: u32 }

#[derive(Serialize)]
pub struct Plan { pub duration: f64, pub segments: Vec<Segment>, pub video_sound: bool, pub sounds: Vec<Sound>, pub captions: Vec<Caption>, pub look: Look }

pub fn plan(p: &Project) -> Plan {
    let duration = p.duration();
    // Cut the timeline at every clip edge and keep the clip that shows in each piece.
    let mut edges: Vec<f64> = p.paint_order().iter().flat_map(|&(i, at)| [at, at + p.clips[i].duration()]).collect();
    edges.push(0.0); edges.push(duration);
    edges.retain(|t| t.is_finite() && *t >= 0.0 && *t <= duration);
    edges.sort_by(f64::total_cmp);
    edges.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    let mut segments: Vec<Segment> = Vec::new();
    if p.show_video {
        for w in edges.windows(2) {
            let (a, b) = (w[0], w[1]);
            let Some((i, source)) = p.clip_at(a + (b - a) * 0.5) else { continue };
            let clip = &p.clips[i];
            let speed = clip.effective_speed();
            let source = source - (b - a) * 0.5 * speed;
            let path = clip.path.display().to_string();
            if let Some(last) = segments.last_mut() {
                let expected = last.source + (a - last.start) * last.speed;
                if last.path == path && (last.end - a).abs() < 1e-6 && last.speed == speed && (expected - source).abs() < 0.01 { last.end = b; continue; }
            }
            segments.push(Segment { start: a, end: b, path, source, speed });
        }
    }
    let mut sounds = Vec::new();
    if p.music_enabled() {
        if let Some(song) = &p.song { sounds.push(Sound { path: song.display().to_string(), start: 0.0, source: 0.0, length: duration, speed: 1.0, volume: p.song_volume }); }
        for t in p.audio_tracks.iter().filter(|t| !t.muted) {
            sounds.push(Sound { path: t.path.display().to_string(), start: t.start, source: t.source_start, length: t.length, speed: t.effective_speed(), volume: t.volume });
        }
    }
    let s = &p.style;
    let captions = if p.show_lyrics { p.lyrics.iter().filter(|l| !l.text.trim().is_empty()).map(|l| Caption { start: l.start, end: l.end, text: l.text.clone() }).collect() } else { Vec::new() };
    let color = if !s.text_color.is_empty() { s.text_color.clone() } else if s.white_text { "#ffffff".into() } else { "#000000".into() };
    let look = Look { size: s.size, bold: s.bold, italic: s.italic, uppercase: s.uppercase, outline: if s.outline_enabled { s.outline } else { 0.0 },
        outline_color: if s.outline_color.is_empty() { "#000000".into() } else { s.outline_color.clone() }, color, margin: s.margin,
        vertical: match s.vertical_position() { VerticalPosition::Top => "top", VerticalPosition::Middle => "middle", VerticalPosition::Bottom => "bottom" },
        height: p.export_height };
    Plan { duration, segments, video_sound: p.source_audio_enabled(), sounds, captions, look }
}
