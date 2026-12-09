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
pub struct Plan { pub duration: f64, pub segments: Vec<Segment>, pub video_sound: bool, pub sounds: Vec<Sound>, pub captions: Vec<Caption>, pub look: Look,
    pub grade: Grade, pub adjustments: Vec<Adjust>, pub images: Vec<Image>, pub bars: Vec<Bars> }

/// The whole-video grade, as numbers the page turns into CSS filters.
#[derive(Serialize, Default)]
pub struct Grade { pub brightness: f64, pub contrast: f64, pub saturation: f64, pub hue: f64, pub grayscale: f64, pub sepia: f64,
    pub invert: f64, pub blur: f64, pub vignette: f64, pub zoom: f64, pub rotation: f64, pub flip_h: bool, pub flip_v: bool,
    pub shake: f64, pub shake_speed: f64, pub temperature: f64, pub tint: f64, pub gamma: f64 }

/// A timed adjustment layer or impact (shake, flash, zoom punch).
#[derive(Serialize)]
pub struct Adjust { pub start: f64, pub end: f64, pub brightness: f64, pub contrast: f64, pub saturation: f64, pub hue: f64,
    pub blur: f64, pub shake: f64, pub flash: f64, pub punch: f64 }

/// An image overlay; keys are [time from start, x, y, width, opacity, rotation offset, hold].
#[derive(Serialize)]
pub struct Image { pub path: String, pub start: f64, pub end: f64, pub x: f64, pub y: f64, pub width: f64, pub opacity: f64,
    pub rotation: f64, pub fade: f64, pub blur: f64, pub keys: Vec<[f64; 7]> }

#[derive(Serialize)]
pub struct Bars { pub start: f64, pub end: f64, pub height: f64, pub mode: String, pub enter: f64, pub exit: f64 }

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
    let segments = with_slows(p, segments);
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
    let fx = &p.video_effects;
    let grade = Grade { brightness: (1.0 + fx.brightness / 100.0).max(0.0), contrast: fx.contrast / 100.0, saturation: fx.saturation / 100.0,
        hue: fx.hue.clamp(-180.0, 180.0), grayscale: (fx.grayscale / 100.0).clamp(0.0, 1.0), sepia: (fx.sepia / 100.0).clamp(0.0, 1.0),
        invert: (fx.invert / 100.0).clamp(0.0, 1.0), blur: fx.blur / 1080.0, vignette: (fx.vignette / 100.0).clamp(0.0, 1.0),
        zoom: (fx.zoom / 100.0).clamp(1.0, 4.0), rotation: fx.rotation.clamp(-45.0, 45.0), flip_h: fx.flip_horizontally, flip_v: fx.flip_vertically,
        shake: (fx.shake / 100.0).clamp(0.0, 0.1), shake_speed: fx.shake_speed.clamp(10.0, 100.0) / 50.0,
        temperature: fx.temperature / 100.0, tint: fx.tint / 100.0, gamma: (fx.gamma / 100.0).clamp(0.4, 2.5) };
    let adjustments = if p.show_adjustments { p.adjustments.iter().filter_map(|a| {
        let (start, end) = a.filter_range()?;
        Some(Adjust { start, end, brightness: (a.brightness / 100.0).clamp(-1.0, 1.0), contrast: (a.contrast / 100.0).clamp(0.0, 2.0),
            saturation: (a.saturation / 100.0).clamp(0.0, 3.0), hue: a.hue.clamp(-180.0, 180.0), blur: a.blur.clamp(0.0, 60.0) / 1080.0,
            shake: (a.shake / 100.0).clamp(0.0, 1.0) * 0.035, flash: (a.flash / 100.0).clamp(0.0, 1.0) * 0.85, punch: (a.punch / 100.0).clamp(0.0, 1.0) })
    }).collect() } else { Vec::new() };
    let images = if p.show_images { p.images.iter().filter_map(|i| {
        let (start, end) = p.image_range(i)?;
        let mut keys: Vec<[f64; 7]> = i.keyframes.iter().filter(|k| k.time.is_finite() && k.time >= 0.0).map(|k| [k.time, k.x_pct as f64, k.y_pct as f64,
            k.width_pct.clamp(1.0, 100.0) as f64, k.opacity_pct.clamp(0.0, 100.0) as f64, k.rotation_offset, if k.easing == "hold" { 1.0 } else { 0.0 }]).collect();
        keys.sort_by(|a, b| a[0].total_cmp(&b[0]));
        if keys.first().is_some_and(|k| k[0] > 0.0001) { keys.insert(0, [0.0, i.x_pct as f64, i.y_pct as f64, i.width_pct.clamp(1.0, 100.0) as f64, 100.0, 0.0, 0.0]); }
        Some(Image { path: i.path.display().to_string(), start, end, x: i.x_pct as f64, y: i.y_pct as f64, width: i.width_pct.clamp(1.0, 100.0) as f64,
            opacity: (i.opacity / 100.0).clamp(0.0, 1.0) as f64, rotation: i.rotation, fade: (i.fade_ms / 1000.0).clamp(0.0, (end - start) / 2.0),
            blur: i.blur.clamp(0.0, 100.0) / 1080.0, keys })
    }).collect() } else { Vec::new() };
    let full = p.duration();
    let bars = p.cinema_layers().filter_map(|b| {
        let (start, end) = b.range(full)?;
        Some(Bars { start, end, height: b.height_pct.clamp(0.0, 30.0) as f64 / 100.0, mode: b.mode.clone(),
            enter: (b.enter_seconds as f64).clamp(0.1, 6.0).min((end - start) * 0.48), exit: (b.exit_seconds as f64).clamp(0.1, 6.0).min((end - start) * 0.48) })
    }).collect();
    Plan { duration, segments, video_sound: p.source_audio_enabled(), sounds, captions, look, grade, adjustments, images, bars }
}

/// Splits pieces at slow-motion ranges. Inside a range the source runs at
/// the range's rate, so everything after it in the same clip starts later
/// in the source, as in the export (`slow::append`).
fn with_slows(p: &Project, segments: Vec<Segment>) -> Vec<Segment> {
    let min = 4.0 / p.fps.max(1.0);
    let mut ranges: Vec<(f64, f64, f64)> = p.slows.iter()
        .filter(|r| r.speed.is_finite() && (r.speed - 1.0).abs() > 0.005 && r.end - r.start >= min)
        .map(|r| (r.start, r.end, r.speed.clamp(0.1, 4.0))).collect();
    if ranges.is_empty() { return segments; }
    ranges.sort_by(|a, b| a.0.total_cmp(&b.0));
    let order = p.paint_order();
    let rate_at = |t: f64| ranges.iter().find(|r| t >= r.0 && t < r.1).map_or(1.0, |r| r.2);
    // Extra source time (in timeline seconds) a slow range adds between a and b.
    let shift = |a: f64, b: f64| ranges.iter().map(|r| (r.1.min(b) - r.0.max(a)).max(0.0) * (r.2 - 1.0)).sum::<f64>();
    let mut out = Vec::new();
    for seg in segments {
        let clip_start = p.clip_at(seg.start + (seg.end - seg.start) * 0.5)
            .and_then(|(i, _)| order.iter().find(|(j, _)| *j == i).map(|(_, at)| *at)).unwrap_or(seg.start);
        let mut cuts = vec![seg.start, seg.end];
        for r in &ranges { for t in [r.0, r.1] { if t > seg.start && t < seg.end { cuts.push(t); } } }
        cuts.sort_by(f64::total_cmp);
        for w in cuts.windows(2) {
            let (a, b) = (w[0], w[1]);
            if b - a < 1e-6 { continue; }
            let rate = rate_at(a + (b - a) * 0.5);
            let source = seg.source + (a - seg.start) * seg.speed + shift(clip_start, a) * seg.speed;
            out.push(Segment { start: a, end: b, path: seg.path.clone(), source, speed: seg.speed * rate });
        }
    }
    out
}
