//! Sl-Envy's *one* picture-rendering engine.
//!
//! Live preview and MP4 export share the FFmpeg composition stages:
//! source trims -> clip motion blur -> timeline assembly -> effects and captions.
//! Live playback composes at the monitor raster and can use extra samples
//! from fast sources before reducing the result to the display cadence.
//! Export and exact stills compose at the project raster and cadence.
use crate::{fonts, keyframe, model::{HorizontalPosition, ImageKeyframe, ImageOverlay, LyricKeyframe, Project, Style, VerticalPosition}};
use std::{borrow::Cow, collections::HashMap, fmt::Write, fs, path::{Path, PathBuf}, process::Command,
          time::{SystemTime, UNIX_EPOCH}};

#[derive(Clone, Copy, Debug)]
pub enum RenderTarget {
    Export,
    Preview { width: u32, height: u32 },
    LivePreview { width: u32, height: u32 },
}

pub struct RenderJob {
    pub directory: PathBuf,
    pub script: PathBuf,
    pub target: RenderTarget,
}

impl Drop for RenderJob {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

pub fn add_inputs(cmd: &mut Command, project: &Project) {
    add_audio_inputs(cmd, project);
    // Still images are decoded once and repeated as timed overlays. The exact
    // same input list is used by the preview player and MP4 exporter.
    if !project.show_images { return; }
    for image in &project.images {
        if is_gif(image) {
            cmd.args(["-stream_loop", "-1", "-ignore_loop", "1"]);
        } else {
            cmd.args(["-loop", "1", "-framerate"]).arg(format!("{:.6}", project.fps));
        }
        cmd.arg("-t").arg(format!("{:.6}", project.duration() + 1.0))
            .arg("-i").arg(&image.path);
    }
}

fn is_gif(image: &ImageOverlay) -> bool {
    image.path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("gif"))
}

fn ass_time(sec: f64) -> String {
    let cs = (sec.max(0.0) * 100.0).round() as u64;
    format!("{}:{:02}:{:02}.{:02}", cs / 360000, cs / 6000 % 60, cs / 100 % 60, cs % 100)
}

fn ass_text(s: &str) -> String {
    s.replace('\\', "").replace('{', "(").replace('}', ")")
        .replace('\r', "").replace('\n', r"\N")
}

fn valid_rgb(hex: &str) -> Option<&str> {
    let raw = hex.strip_prefix('#').unwrap_or(hex);
    (raw.len() == 6 && raw.bytes().all(|c| c.is_ascii_hexdigit())).then_some(raw)
}

/// Encode '#RRGGBB' into the BGR order used by ASS style overrides.
fn ass_rgb(hex: &str, fallback: &str) -> String {
    let h = valid_rgb(hex).unwrap_or(fallback);
    format!("&H{}{}{}&", &h[4..6], &h[2..4], &h[0..2]).to_uppercase()
}

/// Keep word order while dividing a lyric into a two/three-row stack.
pub(crate) fn lyric_rows(text: &str, layout: &str) -> String {
    if layout == "normal" { return ass_text(text); }
    let words: Vec<_> = text.split_whitespace().collect();
    if words.is_empty() { return String::new(); }
    let rows = match layout { "stack2" => 2, "stack3" => 3, _ => 1 }.min(words.len());
    (0..rows).map(|i| {
        ass_text(&words[i*words.len()/rows..(i+1)*words.len()/rows].join(" "))
    }).collect::<Vec<_>>().join(r"\N")
}

#[derive(Clone, Copy)]
struct CaptionFade {
    fade_in: u32,
    fade_out: u32,
}

impl CaptionFade {
    fn new(requested_ms: u32, seconds: f64, chained: bool) -> Self {
        let ms = requested_ms.min(2000).min((seconds * 1000.0 / 3.0) as u32);
        Self { fade_in: ms, fade_out: if chained { 0 } else { ms } }
    }

    fn tags(self) -> String {
        if self.fade_in == 0 && self.fade_out == 0 { return String::new(); }
        format!(r"\fad({},{})", self.fade_in, self.fade_out)
    }

    fn apply(self, key: &mut LyricKeyframe, at: f64, duration: f64) {
        let mut opacity = 1.0_f64;
        if self.fade_in > 0 {
            opacity = opacity.min(at * 1000.0 / f64::from(self.fade_in));
        }
        if self.fade_out > 0 {
            opacity = opacity.min((duration - at) * 1000.0 / f64::from(self.fade_out));
        }
        key.opacity_pct *= opacity.clamp(0.0, 1.0) as f32;
    }
}

fn reveal_active(style: &Style) -> bool {
    matches!(style.reveal.as_str(), "word" | "letter")
}

/// Split ASS text into reveal units. Line breaks (`\N`) and spaces are never units.
fn reveal_units(content: &str, word_mode: bool) -> Vec<(bool, String)> {
    let mut units = Vec::new();
    for (index, part) in content.split(r"\N").enumerate() {
        if index > 0 {
            units.push((false, String::from(r"\N")));
        }
        if word_mode {
            let mut current = String::new();
            let mut space: Option<bool> = None;
            for ch in part.chars() {
                let is_space = ch.is_whitespace();
                if space == Some(is_space) {
                    current.push(ch);
                } else {
                    if let Some(was_space) = space {
                        units.push((!was_space, std::mem::take(&mut current)));
                    }
                    current.push(ch);
                    space = Some(is_space);
                }
            }
            if let Some(was_space) = space {
                units.push((!was_space, current));
            }
        } else {
            for ch in part.chars() {
                units.push((!ch.is_whitespace(), ch.to_string()));
            }
        }
    }
    units
}

/// Order in which words or letters appear. "random" is the reference's seeded shuffle, so
/// the scramble is stable between the preview, the export and the original editor.
fn reveal_slots(tokens: &[&str], order: &str) -> Vec<usize> {
    let count = tokens.len();
    let mut slots: Vec<usize> = (0..count).collect();
    if order != "random" || count < 2 {
        return slots;
    }
    let mut seed: u32 = 0;
    for (k, token) in tokens.iter().enumerate() {
        for ch in token.chars() {
            seed = seed.wrapping_add((ch as u32).wrapping_mul(k as u32 + 1));
        }
    }
    seed = seed.wrapping_add((count as u32).wrapping_mul(7919));
    for i in (1..count).rev() {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        slots.swap(i, seed as usize % (i + 1));
    }
    slots
}

/// Port of the reference `anim_text`: each word or letter gets its own tag block that fades the
/// listed ASS alpha channels (`1` fill, `3` outline, `4` shadow) from clear to their final value,
/// one after another, and optionally back out the same way.
fn reveal_text(content: &str, duration_ms: f64, style: &Style, targets: &[(char, u8)]) -> String {
    if !reveal_active(style) || duration_ms <= 0.0 || targets.is_empty() {
        return content.to_owned();
    }
    let units = reveal_units(content, style.reveal == "word");
    let tokens: Vec<&str> = units.iter().filter(|(is_unit, _)| *is_unit).map(|(_, t)| t.as_str()).collect();
    let count = tokens.len();
    if count == 0 {
        return content.to_owned();
    }
    let outro = style.reveal_out;
    let fade = f64::from(style.reveal_fade_ms).min(duration_ms * 0.5).max(1.0);
    let span = duration_ms * f64::from(style.reveal_span).clamp(5.0, 100.0) / 100.0;
    let available = (duration_ms - fade).max(0.0);
    let window = span.min(available * if outro { 0.5 } else { 1.0 });
    let step = if count > 1 { window / (count - 1) as f64 } else { 0.0 };
    let mut clear: String = targets.iter().map(|(channel, _)| format!(r"\{channel}a&HFF&")).collect();
    let mut settled: String = targets.iter().map(|(channel, alpha)| format!(r"\{channel}a&H{alpha:02X}&")).collect();
    if style.fx.entrance == "word_pop" {
        // Each word pops in from small with a slight overshoot and tilt.
        clear.push_str(r"\fscx35\fscy35\frz-6");
        settled.push_str(r"\fscx100\fscy100\frz0");
    }
    let slots = reveal_slots(&tokens, &style.reveal_order);
    let mut out = String::new();
    let mut unit_index = 0;
    for (is_unit, token) in &units {
        if !is_unit {
            out.push_str(token);
            continue;
        }
        let slot = slots[unit_index] as f64;
        let a0 = (slot * step).round() as i64;
        let a1 = (slot * step + fade).round() as i64;
        out.push_str(&format!(r"{{{clear}\t({a0},{a1},{settled})"));
        if outro {
            let b0 = (duration_ms - fade - window + slot * step).round() as i64;
            let b1 = (b0 as f64 + fade).round() as i64;
            out.push_str(&format!(r"\t({b0},{b1},{clear})"));
        }
        out.push('}');
        out.push_str(token);
        unit_index += 1;
    }
    out
}

/// ASS transforms are defined once, for both targets, before any frame is rendered.
fn animation_tags(project: &Project, style: &Style, seconds: f64, fade: CaptionFade) -> String {
    let dur = (seconds.max(0.01) * 1000.0).round() as u32;
    let enter = ((style.animation_seconds.clamp(0.1, 3.0) * 1000.0).round() as u32)
        .min(dur / 2).max(1);
    let end_start = dur.saturating_sub(enter);
    let [x_pct, y_pct] = style.anchor_pct();
    let x = (project.export_width as f32 * x_pct / 100.0).round() as i32;
    let y = (project.export_height as f32 * y_pct / 100.0).round() as i32;
    let dy = (project.export_height / 9) as i32;
    let dx = (project.export_width / 6) as i32;
    let (mut tags, animation_in, animation_out) = match style.animation.as_str() {
        "fade_in" => (String::new(), enter, 0),
        "fade_out" => (String::new(), 0, enter),
        "pop" => (format!(r"\fscx65\fscy65\t(0,{enter},\fscx100\fscy100)"), enter/3, 0),
        "zoom_out" => (format!(r"\fscx125\fscy125\t(0,{enter},\fscx100\fscy100)"), 0, 0),
        "rise" => (format!(r"\move({x},{},{x},{y},0,{enter})", y+dy), enter/3, 0),
        "slide_left" => (format!(r"\move({},{y},{x},{y},0,{enter})", x+dx), enter/3, 0),
        "slide_right" => (format!(r"\move({},{y},{x},{y},0,{enter})", x-dx), enter/3, 0),
        "float" => (format!(r"\move({x},{},{x},{},0,{dur})", y+dy/5, y-dy/5), 0, 0),
        "drift_left" => (format!(r"\move({},{y},{},{y},0,{dur})", x+dx/4, x-dx/4), 0, 0),
        "drift_right" => (format!(r"\move({},{y},{},{y},0,{dur})", x-dx/4, x+dx/4), 0, 0),
        "exit_up" => (format!(r"\move({x},{y},{x},{},{end_start},{dur})", y-dy), 0, enter/3),
        _ => (String::new(), 0, 0),
    };
    if style.text_position_pct.is_some() && !tags.starts_with(r"\move(") {
        tags.push_str(&format!(r"\pos({x},{y})"));
    }
    tags.push_str(&CaptionFade {
        fade_in: fade.fade_in.max(animation_in),
        fade_out: fade.fade_out.max(animation_out),
    }.tags());
    tags
}

/// Percent of the original channel alpha at a lyric keyframe. Smaller
/// opacity dims *both* caption and glow without a separate preview shader.
fn motion_alpha(base: u8, opacity: f32) -> u8 {
    let strength = opacity.clamp(0.0, 100.0) / 100.0;
    (255.0 - (255.0 - base as f32) * strength).round() as u8
}

/// One linear ASS segment. Curved interpolation is subdivided by `keyframe`.
fn motion_tags(project: &Project, from: &LyricKeyframe, to: &LyricKeyframe,
               seconds: f64, channels: &[(&str, u8)]) -> String {
    let px = |p: f32| project.export_width as f32 * p / 100.0;
    let py = |p: f32| project.export_height as f32 * p / 100.0;
    let x0 = px(from.x_pct); let x1 = px(to.x_pct);
    let y0 = py(from.y_pct); let y1 = py(to.y_pct);
    let ms = (seconds*1000.0).round().max(1.0) as u32;
    let mut tags = if (x0-x1).abs() < 0.01 && (y0-y1).abs() < 0.01 {
        format!(r"\pos({x0:.2},{y0:.2})")
    } else {
        format!(r"\move({x0:.2},{y0:.2},{x1:.2},{y1:.2},0,{ms})")
    };
    let angle = -from.rotation_deg; // ASS rotation is clockwise-negative against native editor axes
    tags.push_str(&format!(r"\fscx{:.2}\fscy{:.2}\frz{angle:.2}",from.scale_pct,from.scale_pct));
    let alpha_tags = |opacity| channels.iter()
        .map(|(channel, base)| format!(r"{channel}&H{:02X}&", motion_alpha(*base, opacity)))
        .collect::<String>();
    let a0 = alpha_tags(from.opacity_pct);
    let a1 = alpha_tags(to.opacity_pct);
    tags.push_str(&a0);
    if (from.scale_pct-to.scale_pct).abs() > 0.005 ||
        (from.rotation_deg-to.rotation_deg).abs() > 0.005 || a0 != a1 {
        tags.push_str(&format!(r"\t(0,{ms},\fscx{:.2}\fscy{:.2}\frz{:.2}{a1})",
            to.scale_pct,to.scale_pct,-to.rotation_deg));
    }
    tags
}

/// ASS alpha (0 = opaque, 255 = clear) for an opacity percentage.
fn opacity_alpha(opacity: f32) -> u8 {
    (255.0 * (1.0 - opacity.clamp(0.0, 100.0) / 100.0)).round() as u8
}

fn panel_alpha(style: &Style) -> u8 {
    opacity_alpha(style.panel_opacity)
}

/// Blend '#RRGGBB' toward white; the glow's small bright core is lighter than the halo.
fn lighten_hex(hex: &str, amount: f32) -> String {
    let raw = valid_rgb(hex).unwrap_or("a58afe");
    let channel = |range: std::ops::Range<usize>| {
        let value = u8::from_str_radix(&raw[range], 16).unwrap_or(255) as f32;
        (value + (255.0 - value) * amount.clamp(0.0, 1.0)).round() as u8
    };
    format!("#{:02x}{:02x}{:02x}", channel(0..2), channel(2..4), channel(4..6))
}

fn glow_enabled(style: &Style) -> bool {
    style.glow && style.glow_size > 0.0 && !uses_caption_card(style)
}

struct GlowLayer {
    layer: u8,
    border: f32,
    blur: f32,
    alpha: u8,
    color: String,
}

/// The reference's three stacked glow layers: a wide soft halo, a mid glow and a small
/// bright core. The core is dropped when there is no outline, so the glow stays a halo.
fn glow_layers(style: &Style, height: u32) -> Vec<GlowLayer> {
    let scale = height as f32 / 1080.0;
    let size = style.glow_size.clamp(0.0, 20.0);
    let opacity = style.glow_opacity.clamp(0.0, 100.0);
    let color = ass_rgb(&style.glow_color, "a58afe");
    let mut layers = vec![
        GlowLayer { layer: 0, border: size * 1.7 * scale, blur: size * 3.2 * scale,
            alpha: opacity_alpha(opacity * 0.50), color: color.clone() },
        GlowLayer { layer: 1, border: size * 0.9 * scale, blur: size * 1.5 * scale,
            alpha: opacity_alpha(opacity * 0.80), color: color.clone() },
    ];
    let outline = if style.outline_enabled { style.outline } else { 0.0 };
    if outline > 0.0 {
        layers.push(GlowLayer { layer: 2, border: size * 0.35 * scale, blur: size * 0.55 * scale,
            alpha: opacity_alpha((opacity * 1.15).min(100.0)),
            color: ass_rgb(&lighten_hex(&style.glow_color, 0.45), "ffffff") });
    }
    layers
}

fn fill_color(style: &Style) -> &str {
    let fallback = if style.white_text { "ffffff" } else { "000000" };
    valid_rgb(&style.text_color).unwrap_or(fallback)
}

fn ass_style_color(hex: &str, fallback: &str, alpha: u8) -> String {
    let bgr = ass_rgb(hex, fallback);
    format!("&H{alpha:02X}{}", &bgr[2..8])
}

/// True when the letters let the video show through (reference `see_through`).
fn see_through(style: &Style) -> bool {
    !uses_caption_card(style) && style.text_opacity * style.letter_fill / 100.0 < 99.5
}

/// ASS alpha of the letter fill: text opacity times letter fill, except on a caption card.
fn letter_alpha(style: &Style) -> u8 {
    if uses_caption_card(style) { opacity_alpha(style.text_opacity) }
    else { opacity_alpha(style.text_opacity * style.letter_fill / 100.0) }
}

fn uses_caption_card(style: &Style) -> bool {
    style.caption_card && !style.white_panel
}

fn caption_style_fields(style: &Style, w: u32, h: u32, for_glow: bool, available: &impl Fn(&str) -> bool) -> String {
    let fill = fill_color(style);
    let color = ass_style_color(fill, fill, opacity_alpha(style.text_opacity));
    let (color, outline_color, back, border_mode, outline) = if for_glow {
        let glow = ass_style_color(&style.glow_color, "a58afe", 0);
        (glow.clone(), glow, "&HFF000000".into(), 1, style.outline.max(3.0))
    } else if uses_caption_card(style) {
        let card = ass_style_color(&style.panel_color, "ffffff", panel_alpha(style));
        let padding = (h as f32 * style.card_padding_pct.clamp(0.5, 8.0) / 100.0).max(1.0);
        (color, card.clone(), card, 3, padding)
    } else {
        let outline = if style.outline_enabled {
            style.outline * if see_through(style) { 0.5 } else { 1.0 }
        } else { 0.0 };
        let outline_color = ass_style_color(&style.outline_color, "000000", opacity_alpha(style.outline_opacity));
        let shadow_back = ass_style_color("#000000", "000000", opacity_alpha(style.shadow_opacity));
        (color, outline_color, shadow_back, 1, outline)
    };
    let bold = if style.bold { -1 } else { 0 };
    let italic = if style.italic { -1 } else { 0 };
    let vertical = match style.vertical_position() {
        VerticalPosition::Bottom => 0,
        VerticalPosition::Middle => 3,
        VerticalPosition::Top => 6,
    };
    let align = vertical + match style.horizontal {
        HorizontalPosition::Left => 1,
        HorizontalPosition::Center => 2,
        HorizontalPosition::Right => 3,
    };
    let lr = (w as f32 * 0.05).round() as u32;
    let margin = (h as f32 * style.margin / 100.0).round() as u32;
    // Only the plain text row casts a shadow: cards and glow layers never do.
    let shadow = if for_glow || border_mode == 3 { 0.0 } else { style.shadow.clamp(0.0, 8.0) * h as f32 / 1080.0 };
    let requested = fonts::ass_family(&style.font);
    let family = if available(requested) { requested } else { fonts::FALLBACK_FAMILY };
    format!(
        "{family},{size:.1},{color},{color},{outline_color},{back},{bold},{italic},0,0,100,100,0,0,{border_mode},{outline:.1},{shadow:.2},{align},{lr},{lr},{margin},1",
        size = style.size
    )
}

fn effective_style<'a>(project: &'a Project, lyric: &crate::model::Lyric) -> Cow<'a, Style> {
    if lyric.look.is_none() && lyric.look_overrides.is_empty() {
        Cow::Borrowed(&project.style)
    } else {
        Cow::Owned(project.lyric_style(lyric))
    }
}

#[cfg(test)]
pub fn subtitles_ass(project: &Project) -> String {
    subtitles_with_fonts(project, |_| true)
}

fn subtitles_with_fonts(project: &Project, available: impl Fn(&str) -> bool) -> String {
    subtitles_pass(project,available,None)
}

// ───── Text effects (model::TextFx) ─────

/// A small deterministic hash so glitch and flicker patterns are the same
/// in every preview frame and in the export.
fn fx_noise(seed: u32) -> f32 {
    let mut x = seed.wrapping_mul(0x9E37_79B9) ^ 0x85EB_CA6B;
    x ^= x >> 15; x = x.wrapping_mul(0x2C1B_3C6D); x ^= x >> 12;
    (x % 10_000) as f32 / 10_000.0
}

/// Moves a line's explicit \\pos or \\move sideways by `dx` pixels. None when the tags place
/// the line implicitly.
fn shift_position(tags: &str, dx: f32) -> Option<String> {
    for name in [r"\pos(", r"\move("] {
        let Some(at) = tags.find(name) else { continue };
        let open = at + name.len();
        let close = open + tags[open..].find(')')?;
        let mut args: Vec<String> = tags[open..close].split(',').map(|a| a.trim().to_owned()).collect();
        for i in [0, 2] {
            if i < args.len() && (name == r"\move(" || i == 0) {
                let v: f32 = args[i].parse().ok()?;
                args[i] = format!("{:.1}", v + dx);
            }
        }
        return Some(format!("{}{}{}", &tags[..open], args.join(","), &tags[close..]));
    }
    None
}

/// Deterministic torn-slice bursts for the glitch RGB split: (start ms, end ms, band top and
/// thickness as a fraction of the line height, sideways direction).
fn glitch_slices(amount: f32, duration_ms: f64, start: f64) -> Vec<(i64, i64, f32, f32, f32)> {
    let mut bands = Vec::new();
    let steps = ((duration_ms / 90.0) as u32).clamp(1, 200);
    let seed = (start * 100.0) as u32;
    for i in 0..steps {
        if fx_noise(i * 17 + seed) >= 0.12 * amount + 0.02 || bands.len() >= 24 { continue; }
        let on = i64::from(i) * 90;
        let off = on + 60 + (fx_noise(i * 3 + seed + 5) * 90.0) as i64;
        let top = fx_noise(i * 11 + seed + 7) * 0.85;
        let thick = 0.06 + fx_noise(i * 19 + seed + 2) * 0.14;
        let dx = if fx_noise(i * 23 + seed + 1) < 0.5 { -1.0 } else { 1.0 };
        bands.push((on, off.min(duration_ms as i64), top, thick, dx));
    }
    bands
}

/// Tags shared by every layer of a line: entrance scale pop, 3D drift,
/// glitch jitter and the size pulse on beats.
fn fx_shared_tags(fx: &crate::model::TextFx, duration_ms: f64, enter_ms: f64, start: f64, beats: &[f64]) -> String {
    let mut tags = String::new();
    let dur = duration_ms.round() as i64;
    if fx.entrance == "scale_pop" {
        let a = (enter_ms * 0.6).round() as i64;
        let b = enter_ms.round() as i64;
        tags.push_str(&format!(r"\fscx40\fscy40\t(0,{a},\fscx115\fscy115)\t({a},{b},\fscx100\fscy100)"));
    }
    if fx.drift_3d > 0.5 {
        let a = fx.drift_3d.clamp(0.0, 100.0) * 0.3;
        tags.push_str(&format!(r"\fry{:.1}\frx{:.1}\t(0,{dur},\fry{:.1}\frx{:.1})", -a, a * 0.3, a, -a * 0.3));
    }
    if fx.jitter > 0.5 {
        let amount = fx.jitter.clamp(0.0, 100.0) / 100.0;
        let steps = (dur / 70).clamp(1, 240);
        for i in 0..steps {
            let at = i * 70;
            let n = fx_noise(i as u32 + (start * 100.0) as u32);
            // Mostly still, with short violent twitches.
            let (rot, shear) = if n < 0.35 * amount + 0.05 { ((fx_noise(i as u32 * 7 + 3) - 0.5) * 8.0 * amount, (fx_noise(i as u32 * 13 + 1) - 0.5) * 0.3 * amount) } else { (0.0, 0.0) };
            tags.push_str(&format!(r"\t({at},{},\frz{rot:.2}\fax{shear:.3})", at + 1));
        }
    }
    if fx.beat_pulse > 0.5 {
        let grow = 100.0 + fx.beat_pulse.clamp(0.0, 100.0) * 0.1;
        for beat in beats.iter().filter(|b| **b >= start && **b < start + duration_ms / 1000.0) {
            let o = ((beat - start) * 1000.0).round() as i64;
            tags.push_str(&format!(r"\t({o},{},\fscx{grow:.1}\fscy{grow:.1})\t({},{},\fscx100\fscy100)", o + 50, o + 50, o + 280));
        }
    }
    tags
}

/// Glow layers: neon flicker and a brighter, wider glow on each beat.
fn fx_glow_tags(fx: &crate::model::TextFx, layer: &GlowLayer, duration_ms: f64, start: f64, beats: &[f64]) -> String {
    let mut tags = String::new();
    if fx.flicker > 0.5 {
        let amount = fx.flicker.clamp(0.0, 100.0) / 100.0;
        let steps = ((duration_ms / 60.0) as i64).clamp(1, 300);
        for i in 0..steps {
            let n = fx_noise(i as u32 * 31 + (start * 37.0) as u32);
            if n < 0.25 * amount {
                let at = i * 60;
                let off = (fx_noise(i as u32 * 5 + 9) * 90.0 + 30.0) as i64;
                tags.push_str(&format!(r"\t({at},{},\3a&HFF&)\t({},{},\3a&H{:02X}&)", at + 1, at + off, at + off + 1, layer.alpha));
            }
        }
    }
    if fx.beat_pulse > 0.5 {
        let grow = 1.0 + fx.beat_pulse.clamp(0.0, 100.0) / 100.0;
        for beat in beats.iter().filter(|b| **b >= start && **b < start + duration_ms / 1000.0) {
            let o = ((beat - start) * 1000.0).round() as i64;
            tags.push_str(&format!(r"\t({o},{},\bord{:.2})\t({},{},\bord{:.2})", o + 50, layer.border * grow, o + 50, o + 300, layer.border));
        }
    }
    tags
}

/// Letter-only tags for the main layer: blur-in and scanlines.
fn fx_main_tags(fx: &crate::model::TextFx, enter_ms: f64, w: u32, h: u32) -> String {
    let mut tags = String::new();
    if fx.entrance == "blur_in" {
        tags.push_str(&format!(r"\blur{:.1}\t(0,{},\blur0)", 18.0 * h as f32 / 1080.0, enter_ms.round() as i64));
    }
    if fx.scanlines > 0.5 && fx.fill == "solid" {
        tags.push_str(&scanline_clip(fx.scanlines, w, h));
    }
    tags
}

fn scanline_clip(amount: f32, w: u32, h: u32) -> String {
    let pitch = (h as f32 / 1080.0 * 6.0).max(3.0);
    let gap = (pitch * (0.2 + amount.clamp(0.0, 100.0) / 100.0 * 0.4)).max(1.0);
    let mut drawing = String::new();
    let mut y = 0.0;
    while y < h as f32 {
        drawing.push_str(&format!("m 0 {:.0} l {w} {:.0} l {w} {:.0} l 0 {:.0} ", y, y, y + gap, y + gap));
        y += pitch;
    }
    format!(r"\iclip({})", drawing.trim_end())
}

/// Wave: each letter tilts on its own phase, which bends the line into a
/// moving wave.
fn fx_wave(content: &str, fx: &crate::model::TextFx, duration_ms: f64) -> String {
    if fx.wave <= 0.5 { return content.to_owned(); }
    let a = fx.wave.clamp(0.0, 100.0) / 100.0 * 6.0;
    let dur = duration_ms.round() as i64;
    let mut out = String::new();
    let mut chars = content.chars().peekable();
    let mut i = 0.0_f32;
    while let Some(c) = chars.next() {
        if c == '\\' && matches!(chars.peek(), Some('N' | 'n' | 'h')) { out.push(c); out.push(chars.next().unwrap()); continue; }
        if c == ' ' { out.push(c); i += 1.0; continue; }
        let from = a * (i * 0.9).sin();
        let to = a * (i * 0.9 + std::f32::consts::PI).sin();
        out.push_str(&format!(r"{{\frz{from:.2}\t(0,{dur},\frz{to:.2})}}{c}"));
        i += 1.0;
    }
    out
}

/// Karaoke sweep: one `\kf` per word, timed by its share of the letters.
fn fx_karaoke(content: &str, duration_ms: f64) -> String {
    let words: Vec<&str> = content.split(' ').collect();
    let letters: usize = words.iter().map(|w| w.replace(r"\N", "").chars().count().max(1)).sum();
    let mut out = String::new();
    let usable = duration_ms * 0.85 / 10.0;
    for (i, word) in words.iter().enumerate() {
        let share = word.replace(r"\N", "").chars().count().max(1) as f64 / letters as f64;
        if i > 0 { out.push(' '); }
        out.push_str(&format!(r"{{\kf{}}}{word}", (usable * share).round() as i64));
    }
    out
}

/// Gradient or chrome fill, drawn as stacked color bands clipped across the
/// text's height on top of the regular caption.
fn fx_fill_bands(style: &Style, fx: &crate::model::TextFx, content: &str, w: u32, h: u32) -> Vec<(String, String)> {
    let stops: Vec<String> = match fx.fill.as_str() {
        "gradient" => vec![fx.gradient_top.clone(), fx.gradient_bottom.clone()],
        "chrome" => ["#ffffff", "#e3e6ec", "#8f96a3", "#f6f7f9", "#555b66", "#c6cbd3"].iter().map(|s| s.to_string()).collect(),
        _ => return Vec::new(),
    };
    let rows = content.matches(r"\N").count() as f32 + 1.0;
    let height = style.size * 1.15 * rows;
    let y = h as f32 * style.anchor_pct()[1] / 100.0;
    let (top, bottom) = match style.vertical_position() {
        crate::model::VerticalPosition::Bottom => (y - height, y),
        crate::model::VerticalPosition::Middle => (y - height / 2.0, y + height / 2.0),
        crate::model::VerticalPosition::Top => (y, y + height),
    };
    let bands = 8;
    let rgb = |hex: &str| { let v = valid_rgb(hex).unwrap_or("ffffff"); [0, 2, 4].map(|i| u8::from_str_radix(&v[i..i + 2], 16).unwrap_or(255) as f32) };
    (0..bands).map(|i| {
        let f = i as f32 / (bands - 1) as f32;
        let pos = f * (stops.len() - 1) as f32;
        let (k, t) = (pos.floor() as usize, pos.fract());
        let (a, b) = (rgb(&stops[k]), rgb(&stops[(k + 1).min(stops.len() - 1)]));
        let c = [0, 1, 2].map(|j| (a[j] + (b[j] - a[j]) * t).round() as u8);
        let y0 = if i == 0 { 0.0 } else { top + height * i as f32 / bands as f32 };
        let y1 = if i == bands - 1 { h as f32 } else { top + height * (i + 1) as f32 / bands as f32 };
        let hex = format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]);
        (format!(r"\1c{}\clip(0,{:.0},{w},{:.0})", ass_rgb(&hex, "ffffff"), y0.max(0.0), y1.min(h as f32).max(y0 + 1.0)), hex)
    }).collect()
}

fn subtitles_pass(project:&Project, available:impl Fn(&str)->bool, pass:Option<(bool,bool)>) -> String {
    let main = &project.style;
    let w = project.export_width;
    let h = project.export_height;
    let main_rows = (caption_style_fields(main, w, h, false, &available), caption_style_fields(main, w, h, true, &available));
    let mut result = format!(
        "[Script Info]\nScriptType: v4.00+\nPlayResX: {w}\nPlayResY: {h}\nScaledBorderAndShadow: yes\nWrapStyle: 0\n\n[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\nStyle: Main,{}\nStyle: Glow,{}\n",
        main_rows.0, main_rows.1
    );
    let mut styles = HashMap::from([(main_rows, (String::from("Main"), String::from("Glow")))]);
    let valid_lines = project.lyrics.iter().filter(|line|
        line.start.is_finite() && line.end.is_finite() && line.end > line.start && !line.text.trim().is_empty());
    let mut starts: Vec<f64> = valid_lines.clone().map(|line| line.start).collect();
    starts.sort_by(f64::total_cmp);
    let mut events = String::from(
        "\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n");
    let beats = crate::beats::timeline_beats(project);
    for line in valid_lines {
        let (start, end, text) = (line.start, line.end, &line.text);
        let mut style = effective_style(project, line);
        if let Some((glyph,true)) = pass {
            let st=style.to_mut();
            if glyph {
                st.glow=false;st.outline_enabled=false;st.outline=0.;st.shadow=0.;
                st.white_panel=false;st.caption_card=false;st.text_color="#ffffff".into();
            } else {st.text_opacity=0.;}
        }
        let glow = glow_enabled(&style);
        let layers = if glow { glow_layers(&style, h) } else { Vec::new() };
        let content = if style.uppercase { lyric_rows(&text.to_uppercase(), &style.layout) }
            else { lyric_rows(text, &style.layout) };
        let duration = end - start;
        let after = starts.partition_point(|time| *time <= start || *time < end - 0.02);
        let chained = starts.get(after).is_some_and(|time| *time <= end + 0.12);
        let fade = CaptionFade::new(style.fade_ms, duration, chained);
        let (main_name, glow_name) = if matches!(style, Cow::Borrowed(_)) {
            ("Main", "Glow")
        } else {
            let id = styles.len();
            let rows = (caption_style_fields(&style, w, h, false, &available), caption_style_fields(&style, w, h, true, &available));
            // Reuse the ASS styles across cues that differ only by text or timing.
            let names = match styles.entry(rows) {
                std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::hash_map::Entry::Vacant(entry) => {
                    let (main_row, glow_row) = entry.key();
                    writeln!(result, "Style: Main{id},{main_row}\nStyle: Glow{id},{glow_row}").unwrap();
                    entry.insert((format!("Main{id}"), format!("Glow{id}")))
                }
            };
            (names.0.as_str(), names.1.as_str())
        };
        let fill_hex = fill_color(&style);
        let mut line_fill = line.color.as_ref().map(|hex|
            format!(r"\1c{}", ass_rgb(hex, fill_hex))
        ).unwrap_or_default();
        // The reference scales text blur by output height / 1080 and applies it to the letters only.
        if style.text_blur > 0.0 {
            write!(line_fill, "\\blur{:.2}", style.text_blur * h as f32 / 1080.0).unwrap();
        }
        let t0 = ass_time(start);
        let t1 = ass_time(end);
        if main.white_panel && !matches!(pass,Some((true,_))) {
            // ASS vector background: part of the exact same subtitle pass as the text.
            let pw = (w as f32 * main.panel_width_pct.clamp(10.0, 100.0)/100.0) as i32;
            let ph = (h as f32 * main.panel_height_pct.clamp(10.0, 100.0)/100.0) as i32;
            let x0 = (w as i32 - pw)/2;
            let y0 = (h as i32 - ph)/2;
            let x1 = x0+pw;
            let y1 = y0+ph;
            let alpha = panel_alpha(main);
            let panel_color = ass_rgb(&main.panel_color, "ffffff");
            let panel_fade = CaptionFade::new(main.fade_ms, duration, false).tags();
            writeln!(events,
                "Dialogue: -1,{t0},{t1},Main,,0,0,0,,{{\\an7\\pos(0,0)\\bord0\\shad0\\1c{panel_color}\\1a&H{alpha:02X}&{panel_fade}\\p1}}m {x0} {y0} l {x1} {y0} l {x1} {y1} l {x0} {y1}"
            ).unwrap();
        }
        // Per-line motion overrides the global preset. All segments are
        // emitted directly into the same ASS script used by both outputs.
        if !line.keyframes.is_empty() {
            let cuts = [f64::from(fade.fade_in) / 1000.0, duration - f64::from(fade.fade_out) / 1000.0];
            let alpha = panel_alpha(main);
            let text_alpha = letter_alpha(&style);
            let channels: [(&str, u8); 3] = if uses_caption_card(&style) {
                [(r"\1a", text_alpha), (r"\3a", alpha), (r"\4a", alpha)]
            } else {
                [(r"\1a", text_alpha), (r"\3a", opacity_alpha(style.outline_opacity)),
                 (r"\4a", opacity_alpha(style.shadow_opacity))]
            };
            for (a, b, mut start_key, mut end_key) in keyframe::motion_slices(line, &cuts) {
                let t0 = ass_time(start + a);
                let t1 = ass_time(start + b);
                if t0 == t1 { continue; }
                fade.apply(&mut start_key, a, duration);
                fade.apply(&mut end_key, b, duration);
                for glow_layer in &layers {
                    let tags = motion_tags(project, &start_key, &end_key, b-a, &[(r"\3a", glow_layer.alpha)]);
                    writeln!(events,
                        "Dialogue: {},{t0},{t1},{glow_name},,0,0,0,,{{{tags}\\blur{:.2}\\bord{:.2}\\3c{}\\1a&HFF&}}{content}",
                        glow_layer.layer, glow_layer.blur, glow_layer.border, glow_layer.color
                    ).unwrap();
                }
                let tags = motion_tags(project, &start_key, &end_key, b-a, &channels);
                writeln!(events, "Dialogue: 3,{t0},{t1},{main_name},,0,0,0,,{{{tags}{line_fill}}}{content}").unwrap();
            }
            continue;
        }
        // Letters that fade out one by one must not also fade out as a whole line.
        let revealing = reveal_active(&style);
        let anim_fade = if revealing && style.reveal_out && fade.fade_in > 0 {
            CaptionFade { fade_out: 0, ..fade }
        } else {
            fade
        };
        let duration_ms = duration * 1000.0;
        let fx = style.fx.clone();
        let enter_ms = f64::from(style.animation_seconds.clamp(0.1, 3.0) * 1000.0).min(duration_ms / 2.0);
        let anim = format!("{}{}", animation_tags(project, &style, duration, anim_fade), fx_shared_tags(&fx, duration_ms, enter_ms, start, &beats));
        let main_fx = fx_main_tags(&fx, enter_ms, w, h);
        // Extra effect layers share one layer number each; an explicit position
        // keeps libass from pushing overlapping copies apart.
        let pinned = if anim.contains(r"\pos(") || anim.contains(r"\move(") { anim.clone() } else {
            let [x, y] = style.anchor_pct();
            format!(r"{anim}\pos({:.1},{:.1})", w as f32 * x / 100.0, h as f32 * y / 100.0)
        };
        let content = if !revealing && !fx.karaoke { fx_wave(&content, &fx, duration_ms) } else { content };
        if fx.rgb_split > 0.5 {
            // Red and cyan ghosts offset left and right. Each ghost carries a ring in its own
            // color as wide as the letter outline, so the fringe shows past the outline instead
            // of hiding behind it. Ghosts reveal with the letters and follow any slide or drift.
            let amount = fx.rgb_split.clamp(0.0, 100.0) / 100.0;
            // Offset follows the letter size, so small captions do not read as two copies.
            let d = (amount * 0.2 * style.size).max(1.5);
            let ring = if style.outline_enabled { style.outline.max(2.0) } else { 2.0 };
            let [xp, yp] = style.anchor_pct();
            let (x, y) = (w as f32 * xp / 100.0, h as f32 * yp / 100.0);
            for (layer, color, dx) in [(-3, "&H2828FF&", d), (-2, "&HFFFF00&", -d)] {
                let placed = shift_position(&anim, dx).unwrap_or_else(|| format!(r"{anim}\pos({:.1},{y:.1})", x + dx));
                let text = reveal_text(&content, duration_ms, &style, &[('1', 0x20), ('3', 0x20)]);
                writeln!(events, "Dialogue: {layer},{t0},{t1},{main_name},,0,0,0,,{{{placed}\\1c{color}\\3c{color}\\1a&H20&\\3a&H20&\\bord{ring:.1}\\shad0\\blur1.2}}{text}").unwrap();
            }
            // Torn slices: thin bands of the letters jump sideways for a few frames at a time.
            let line_h = style.size.max(10.0) * 1.15 * (content.matches(r"\N").count() + 1) as f32;
            for (on, off, top, thick, dx) in glitch_slices(amount, duration_ms, start) {
                let text_top = match style.vertical_position() {
                    crate::model::VerticalPosition::Bottom => y - line_h,
                    crate::model::VerticalPosition::Middle => y - line_h * 0.5,
                    crate::model::VerticalPosition::Top => y,
                };
                let top = text_top + top * line_h;
                let thick = (thick * line_h).max(2.0);
                let Some(placed) = shift_position(&pinned, dx * d * 2.5) else { continue };
                writeln!(events, "Dialogue: 4,{t0},{t1},{main_name},,0,0,0,,{{{placed}\\bord0\\shad0\\clip(0,{top:.0},{w},{:.0})\\alpha&HFF&\\t({on},{},\\alpha&H00&)\\t({off},{},\\alpha&HFF&)}}{content}",
                    top + thick, on + 1, off + 1).unwrap();
            }
        }
        // Every glow layer has the SAME text animation as the foreground, so the
        // preview and export never disagree about timing.
        for glow_layer in &layers {
            let text = reveal_text(&content, duration_ms, &style, &[('3', glow_layer.alpha)]);
            let glow_fx = fx_glow_tags(&fx, glow_layer, duration_ms, start, &beats);
            writeln!(events,
                "Dialogue: {},{t0},{t1},{glow_name},,0,0,0,,{{{anim}\\blur{:.2}\\bord{:.2}\\3c{}\\1a&HFF&\\3a&H{:02X}&{glow_fx}}}{text}",
                glow_layer.layer, glow_layer.blur, glow_layer.border, glow_layer.color, glow_layer.alpha
            ).unwrap();
        }
        let line_fill = format!("{line_fill}{main_fx}");
        let text_alpha = letter_alpha(&style);
        if see_through(&style) {
            // See-through letters: a ring (outline only), then a faint fill on top, so the video
            // shows through the inside of the letters. The reference draws no shadow here.
            if style.outline_enabled && style.outline > 0.0 {
                let ring = reveal_text(&content, duration_ms, &style, &[('3', opacity_alpha(style.outline_opacity))]);
                writeln!(events,
                    "Dialogue: 3,{t0},{t1},{main_name},,0,0,0,,{{{anim}{line_fill}\\1a&HFF&\\shad0}}{ring}").unwrap();
            }
            let fill = reveal_text(&content, duration_ms, &style, &[('1', text_alpha)]);
            writeln!(events,
                "Dialogue: 4,{t0},{t1},{main_name},,0,0,0,,{{{anim}{line_fill}\\bord0\\shad0\\1a&H{text_alpha:02X}&}}{fill}").unwrap();
        } else if revealing && uses_caption_card(&style) {
            // libass draws a separate card behind every differently tagged piece of text, and the
            // neighbouring translucent cards would stack into dark strips. So the card is drawn
            // once behind the whole line with invisible letters, and the revealed letters sit on
            // top without a card of their own.
            let card_anim = animation_tags(project, &style, duration, fade);
            writeln!(events, "Dialogue: 2,{t0},{t1},{main_name},,0,0,0,,{{{card_anim}\\1a&HFF&}}{content}").unwrap();
            let text = reveal_text(&content, duration_ms, &style, &[('1', text_alpha)]);
            writeln!(events,
                "Dialogue: 3,{t0},{t1},{main_name},,0,0,0,,{{{anim}{line_fill}\\bord0\\shad0\\3a&HFF&\\4a&HFF&}}{text}"
            ).unwrap();
        } else {
            let targets = [('1', text_alpha), ('3', opacity_alpha(style.outline_opacity)),
                ('4', opacity_alpha(style.shadow_opacity))];
            if fx.karaoke {
                // Words fill with the karaoke color as they are sung.
                let sung = ass_rgb(&fx.karaoke_color, "ff4fd8");
                let unsung = line.color.as_deref().map_or_else(|| ass_rgb(fill_hex, fill_hex), |hex| ass_rgb(hex, fill_hex));
                let text = fx_karaoke(&content, duration_ms);
                writeln!(events, "Dialogue: 3,{t0},{t1},{main_name},,0,0,0,,{{{anim}{line_fill}\\1c{sung}\\2c{unsung}}}{text}").unwrap();
            } else {
                let text = reveal_text(&content, duration_ms, &style, &targets);
                writeln!(events, "Dialogue: 3,{t0},{t1},{main_name},,0,0,0,,{{{anim}{line_fill}}}{text}").unwrap();
            }
        }
        for (tags, _) in fx_fill_bands(&style, &fx, &content, w, h) {
            let text = reveal_text(&content, duration_ms, &style, &[('1', letter_alpha(&style))]);
            writeln!(events, "Dialogue: 4,{t0},{t1},{main_name},,0,0,0,,{{{pinned}{line_fill}\\bord0\\shad0{tags}}}{text}").unwrap();
        }
    }
    result.push_str(&events);
    result
}

fn filter_path(path: &Path) -> String {
    fn escape(value: &str, delimiters: &str) -> String {
        let mut escaped = String::new();
        for c in value.chars() {
            if matches!(c, '\\' | '\'') || c.is_ascii_whitespace() || delimiters.contains(c) {
                escaped.push('\\');
            }
            escaped.push(c);
        }
        escaped
    }

    let path = path.to_string_lossy();
    #[cfg(windows)]
    let path = path.replace('\\', "/");
    // FFmpeg first parses the graph, then parses the colon-separated options.
    escape(&escape(&path, ":"), "[],;")
}

/// One audio mixer for native audio preview AND MP4 export. Both paths
/// call this exact function. Individual stems have explicit time offsets,
/// fades and volumes; timeline clips use the same speed factors as video.
fn clip_fades(clip: &crate::model::Clip, filter: &str) -> String {
    let length = clip.duration();
    let enter = clip.fade_in.clamp(0.0, length);
    let exit = clip.fade_out.clamp(0.0, length - enter);
    let mut result = String::new();
    if enter > 0.01 { result.push_str(&format!(",{filter}=t=in:st=0:d={enter:.6}")); }
    if exit > 0.01 { result.push_str(&format!(",{filter}=t=out:st={:.6}:d={exit:.6}", length - exit)); }
    result
}

fn audio_filter_lines(project: &Project) -> Result<Vec<String>, String> {
    let duration = project.duration();
    if duration <= 0.0 || !duration.is_finite() {
        return Err("No audio timeline to render".into());
    }
    let mut graph = Vec::new();
    let mut stems = Vec::<String>::new();
    if !project.clips.is_empty() && project.source_audio_enabled() {
        let positioned = project.clips.iter().any(|c| c.timeline_start.is_some());
        let audible = positioned.then(|| project.audible_intervals());
        for (i, clip) in project.clips.iter().enumerate() {
            let length = clip.duration();
            if length <= 0.0 || !length.is_finite() {
                return Err(format!("Invalid audio duration in clip {}", i + 1));
            }
            if clip.has_audio && !clip.muted {
                let tempo = speed_audio_filters(clip.effective_speed());
                let fades = clip_fades(clip, "afade");
                graph.push(format!(
                    "[{i}:a]atrim=start={:.6}:end={:.6},asetpts=PTS-STARTPTS{tempo},aresample=48000,aformat=channel_layouts=stereo,apad=whole_dur={length:.6},atrim=duration={length:.6}{fades}[ac{i}]",
                    clip.source_start, clip.source_end
                ));
            } else {
                graph.push(format!(
                    "anullsrc=r=48000:cl=stereo:d={length:.6}[ac{i}]"
                ));
            }
        }
        if positioned {
            let mut labels = Vec::new();
            for (i, start) in project.clip_starts().enumerate() {
                let delay = (start * 48000.0).round() as u64;
                let spans = &audible.as_ref().unwrap()[i];
                // Sample-accurate trimming keeps hidden gameplay out of the mix, including
                // the middle of a lower clip when an upper clip interrupts and then ends.
                if spans.is_empty() {
                    graph.push(format!("[ac{i}]anullsink"));
                    continue;
                }
                let inputs: String = (0..spans.len()).map(|n| format!("[part{i}_{n}]")).collect();
                graph.push(format!("[ac{i}]asplit={}{inputs}", spans.len()));
                for (n, &(a, b)) in spans.iter().enumerate() {
                    let at = delay + (a * 48000.0).round() as u64;
                    graph.push(format!("[part{i}_{n}]atrim=start={a:.9}:end={b:.9},asetpts=PTS-STARTPTS,adelay={at}S:all=1[placed{i}_{n}]"));
                    labels.push(format!("[placed{i}_{n}]"));
                }
            }
            graph.push(format!("{}amix=inputs={}:normalize=0:duration=longest,apad=whole_dur={duration:.6},atrim=duration={duration:.6}[gameaudio]", labels.join(""), labels.len()));
        } else {
            let tracks = (0..project.clips.len()).map(|i| format!("[ac{i}]")).collect::<String>();
            graph.push(format!("{tracks}concat=n={}:v=0:a=1[gameaudio]", project.clips.len()));
        }
        stems.push("gameaudio".into());
    }
    if project.music_enabled() && project.song.is_some() {
        let input = video_input_count(project);
        let vol = if project.song_volume.is_finite() { project.song_volume.clamp(0.0, 2.0) } else { 1.0 };
        graph.push(format!(
            "[{input}:a]atrim=duration={duration:.6},asetpts=PTS-STARTPTS,aresample=48000,aformat=channel_layouts=stereo,volume={vol:.4}{duck},apad=whole_dur={duration:.6},atrim=duration={duration:.6}[mainmusic]",
            duck = project.ducking.expression(0.0).map(|e| format!(",{e}")).unwrap_or_default()
        ));
        stems.push("mainmusic".into());
    }
    let first_input = video_input_count(project) + usize::from(project.song.is_some());
    for (i, track) in project.audio_tracks.iter().enumerate() {
        if !project.music_enabled() || track.muted { continue; }
        let Some((start,end)) = track.range(duration) else { continue };
        let length = end-start;
        let source_start = track.source_start.max(0.0);
        let source_length = length * track.effective_speed();
        let tempo = speed_audio_filters(track.effective_speed());
        let volume = if track.volume.is_finite() { track.volume.clamp(0.0,2.0) } else {1.0};
        let mut line = format!(
            "[{}:a]atrim=start={source_start:.6}:duration={source_length:.6},asetpts=PTS-STARTPTS{tempo},aresample=48000,aformat=channel_layouts=stereo,volume={volume:.4}",
            first_input+i
        );
        if let Some(duck) = project.ducking.expression(start) { line.push_str(&format!(",{duck}")); }
        if track.fade_in > 0.01 {
            let fade = track.fade_in.min(length).max(0.0);
            line.push_str(&format!(",afade=t=in:st=0:d={fade:.5}"));
        }
        if track.fade_out > 0.01 {
            let fade = track.fade_out.min(length).max(0.0);
            line.push_str(&format!(",afade=t=out:st={:.5}:d={fade:.5}",length-fade));
        }
        if start > 0.001 {
            line.push_str(&format!(",adelay={}:all=1",(start*1000.0).round() as u64));
        }
        line.push_str(&format!(",apad=whole_dur={duration:.6},atrim=duration={duration:.6}[sound{i}]"));
        graph.push(line);
        stems.push(format!("sound{i}"));
    }
    if stems.is_empty() {
        graph.push(format!("anullsrc=r=48000:cl=stereo:d={duration:.6}[aout]"));
    } else if stems.len()==1 {
        graph.push(format!("[{}]apad=whole_dur={duration:.6},atrim=duration={duration:.6}[aout]",stems[0]));
    } else {
        let paths = stems.iter().map(|stem|format!("[{stem}]")).collect::<String>();
        graph.push(format!(
            "{paths}amix=inputs={}:duration=longest:dropout_transition=0:normalize=0,volume=0.85,alimiter=limit=0.95,atrim=duration={duration:.6}[aout]",
            stems.len()
        ));
    }
    Ok(graph)
}

/// `atempo` needs values in the range 0.5..=2.0 for broad FFmpeg
/// compatibility. Chain two equal stages for quarter-speed gameplay.
pub(crate) fn speed_audio_filters(speed: f64) -> String {
    if (speed-1.0).abs() < 1e-5 { return String::new(); }
    if speed < 0.5 {
        let half = speed.sqrt();
        format!(",atempo={half:.6},atempo={half:.6}")
    } else { format!(",atempo={speed:.6}") }
}

/// Audio-only version of the *same* timeline graph. Avoids decoding the full
/// picture just to cache a seekable WAV for the system audio device.
pub fn build_audio_graph(project: &Project) -> Result<String, String> {
    Ok(audio_filter_lines(project)?.join(";\n"))
}

pub fn prepare_audio(project: &Project) -> Result<RenderJob, String> {
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)
        .unwrap_or_default().as_nanos();
    let directory = std::env::temp_dir().join(format!(
        "sl_envy_audio_{}_{}", std::process::id(), stamp
    ));
    fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
    let script = directory.join("audio_graph.txt");
    let result = (|| {
        fs::write(&script, build_audio_graph(project)?).map_err(|e| e.to_string())?;
        Ok(RenderJob { directory: directory.clone(), script, target: RenderTarget::Export })
    })();
    if result.is_err() { let _ = fs::remove_dir_all(directory); }
    result
}

fn video_input_count(project: &Project) -> usize {
    if project.show_video { project.clips.len() } else { 0 }
}

pub fn add_audio_inputs(cmd: &mut Command, project: &Project) {
    for clip in &project.clips[..video_input_count(project)] { cmd.arg("-i").arg(&clip.path); }
    if !project.music_enabled() { return; }
    if let Some(song) = &project.song { cmd.arg("-i").arg(song); }
    for track in &project.audio_tracks { cmd.arg("-i").arg(&track.path); }
}

/// Turn image keyframes into a bounded FFmpeg expression evaluated at time
/// `var`. Position and size run as per-frame expressions; alpha uses geq's
/// frame timestamp T. No separate rendering code exists in the preview UI.
fn image_expression(image: &ImageOverlay, var: &str, base: f64,
                    value: fn(&ImageKeyframe) -> f64) -> String {
    let mut knots: Vec<(f64, f64, String)> = image.keyframes.iter()
        .filter(|k| k.time.is_finite() && k.time >= 0.0 && k.time <= 36000.0)
        .take(32)
        .map(|k| (k.time, value(k), k.easing.clone()))
        .filter(|(_,v,_)| v.is_finite())
        .collect();
    knots.sort_by(|a,b| a.0.total_cmp(&b.0));
    knots.dedup_by(|b,a| (b.0-a.0).abs() < 0.0001);
    if knots.is_empty() { return format!("{base:.5}"); }
    if knots[0].0 > 0.0001 { knots.insert(0,(0.0,base,"linear".into())); }
    if knots.len() == 1 { return format!("{:.5}",knots[0].1); }
    let mut expr = format!("{:.5}", knots.last().unwrap().1);
    for pair in knots.windows(2).rev() {
        let (t0,v0,easing)=(&pair[0].0, &pair[0].1, &pair[0].2);
        let (t1,v1)= (pair[1].0,pair[1].1);
        let delta=(t1-*t0).max(0.0001);
        let when0=image.start+*t0;
        let when1=image.start+t1;
        let u = format!("clip(({var}-{when0:.5})/{delta:.5},0,1)");
        let factor = match easing.as_str() {
            "hold" => "0".to_string(),
            "in" => format!("({u}*{u})"),
            "out" => format!("({u}*(2-{u}))"),
            "inout" => format!("({u}*{u}*(3-2*{u}))"),
            _ => u,
        };
        let segment = format!("({v0:.5}+({:.5})*({factor}))",v1-*v0);
        expr = format!("if(lt({var},{when1:.5}),{segment},{expr})");
    }
    let before=image.start+knots[0].0;
    format!("if(lt({var},{before:.5}),{:.5},{expr})",knots[0].1)
}

// The mask is a white vector drawing on a black alpha plane. libass rasterizes
// it at the render target size and applies clip-local motion before compositing.
fn foreground_drawing(mask: &crate::model::ForegroundMask, w: u32, h: u32, last_frame: f64) -> String {
    let bounds = |b: [f64; 4]| {
        let [x1, y1, x2, y2] = b.map(|v| v.clamp(0.0, 1.0));
        [x1.min(x2) * w as f64, y1.min(y2) * h as f64,
         (x2 - x1).abs() * w as f64, (y2 - y1).abs() * h as f64]
    };
    let [x, y, width, height] = bounds(mask.start);
    let [ex, ey, ew, eh] = bounds(mask.end.unwrap_or(mask.start));
    let ms = (last_frame * 1000.0).round().max(1.0);
    // A fixed vector coordinate space also supports a zero-width start or end.
    let sx = width / 10.0;
    let sy = height / 10.0;
    let end_scale = if mask.end.is_some() {
        format!(r"\t(0,{ms:.0},\fscx{:.5}\fscy{:.5})", ew / 10.0, eh / 10.0)
    } else { String::new() };
    let blur = mask.feather.clamp(0.0, 0.2) * w.min(h) as f64 * 0.5;
    let rectangle = [[0.,0.], [1.,0.], [1.,1.], [0.,1.]];
    let points = if mask.outline.len() >= 3 { mask.outline.as_slice() } else { &rectangle };
    let mut drawing = String::new();
    for (i, [px, py]) in points.iter().enumerate() {
        let command = if i == 0 { "m " } else if i == 1 { " l " } else { " " };
        write!(drawing, "{command}{:.0} {:.0}", px.clamp(0.0, 1.0) * 1000.0,
               py.clamp(0.0, 1.0) * 1000.0).unwrap();
    }
    format!("[Script Info]\nScriptType: v4.00+\nPlayResX: {w}\nPlayResY: {h}\nScaledBorderAndShadow: yes\n\
        [V4+ Styles]\nFormat: Name,Fontname,Fontsize,PrimaryColour,SecondaryColour,OutlineColour,BackColour,Bold,Italic,Underline,StrikeOut,ScaleX,ScaleY,Spacing,Angle,BorderStyle,Outline,Shadow,Alignment,MarginL,MarginR,MarginV,Encoding\n\
        Style: Mask,Arial,20,&H00FFFFFF,&H00FFFFFF,&H00000000,&H00000000,0,0,0,0,100,100,0,0,1,0,0,7,0,0,0,1\n\
        [Events]\nFormat: Layer,Start,End,Style,Name,MarginL,MarginR,MarginV,Effect,Text\n\
        Dialogue: 0,0:00:00.00,{},Mask,,0,0,0,,{{\\an7\\move({x:.3},{y:.3},{ex:.3},{ey:.3},0,{ms:.0})\\fscx{sx:.5}\\fscy{sy:.5}{end_scale}\\blur{blur:.4}\\p1}}{drawing}\n",
        ass_time(last_frame + 2.0))
}

struct CaptionLayer {
    behind: bool,
    fill: crate::model::LyricFill,
    indices: Vec<usize>,
}

fn caption_layers(project: &Project) -> Vec<CaptionLayer> {
    use crate::model::LyricFill;
    if !project.show_lyrics {return Vec::new();}
    let mut layers: Vec<CaptionLayer> = Vec::new();
    for (i,line) in project.lyrics.iter().enumerate() {
        let style = effective_style(project,line);
        if !layers.last().is_some_and(|g| g.behind==style.behind_subject && g.fill==style.fill) {
            layers.push(CaptionLayer{behind:style.behind_subject,fill:style.fill.clone(),indices:Vec::new()});
        }
        layers.last_mut().unwrap().indices.push(i);
    }
    if layers.iter().all(|g| !g.behind && g.fill==LyricFill::Solid) {layers.clear();}
    layers.sort_by_key(|g| !g.behind);
    layers
}

fn write_caption_layers(project: &Project, dir: &Path, faces: &[&str]) -> Result<(),String> {
    use crate::model::LyricFill;
    let layers=caption_layers(project);
    if layers.is_empty() {return Ok(());}
    let mut part=project.clone();
    for (n,layer) in layers.iter().enumerate() {
        part.lyrics=layer.indices.iter().map(|&i|project.lyrics[i].clone()).collect();
        // Flatten inherited styles for the two ASS passes, keeping the same
        // font metrics, position, keyframes and reveal on the fill matte.
        let write_pass=|name:&str, glyph:bool| -> Result<(),String> {
            let ass=subtitles_pass(&part, |family|faces.contains(&family), Some((glyph,layer.fill!=LyricFill::Solid)));
            fs::write(dir.join(format!("lyric{n}-{name}.ass")),ass).map_err(|e|e.to_string())
        };
        write_pass("decor",false)?;
        if layer.fill!=LyricFill::Solid {write_pass("glyph",true)?;}
        if let LyricFill::Gradient(a,b)=layer.fill {
            let mut data=b"P6\n256 2\n255\n".to_vec();
            for _ in 0..2 {for x in 0..256u32 {for c in 0..3 {data.push(((a[c] as u32*(255-x)+b[c] as u32*x)/255) as u8);}}}
            fs::write(dir.join(format!("lyric{n}.ppm")),data).map_err(|e|e.to_string())?;
        }
    }
    Ok(())
}

/// The *only* definition of how a Sl-Envy project looks.
///
/// `with_audio` changes only the separate audio graph. The same audio graph is
/// used to create native seekable preview sound; it does not affect [master].
/// `Preview` may change only the *final* presentation size/format, after all
/// picture effects and subtitle rendering have completed at export resolution.
#[cfg(test)]
pub fn build_graph(
    project: &Project,
    subtitles: Option<&Path>,
    target: RenderTarget,
    with_audio: bool,
) -> Result<String, String> {
    build_graph_at(project, subtitles, target, with_audio, None, None, None, Path::new("."))
}

fn build_graph_at(
    project: &Project,
    subtitles: Option<&Path>,
    target: RenderTarget,
    with_audio: bool,
    preview_at: Option<f64>,
    display_fps: Option<f64>,
    input_seek: Option<f64>,
    asset_dir: &Path,
) -> Result<String, String> {
    if project.duration() <= 0.0 {
        return Err("Add a timed clip, image or caption".into());
    }
    if !(0.0 < project.fps && project.fps <= 240.0) {
        return Err("Invalid project frame rate".into());
    }
    let (export_width, export_height) = (project.export_width, project.export_height);
    if export_width < 64 || export_height < 64 || export_width % 2 != 0 || export_height % 2 != 0 {
        return Err("Export dimensions must be even and at least 64 pixels".into());
    }
    let (w, h) = match target {
        RenderTarget::LivePreview { width, height } => (width, height),
        _ => (export_width, export_height),
    };
    let scale_flags = if matches!(target, RenderTarget::LivePreview { .. }) { ":flags=bicubic+accurate_rnd" } else { "" };
    let scale = format!("scale={w}:{h}:force_original_aspect_ratio=decrease{scale_flags}");
    let pad = format!("pad={w}:{h}:(ow-iw)/2:(oh-ih)/2");
    // Local slow-motion ranges are authored on the project frame grid.
    let fps = if matches!(target, RenderTarget::LivePreview { .. }) && project.slows.is_empty() {
        display_fps.map_or(project.fps, |limit| project.fps.min(limit))
    } else {
        project.fps
    };
    if !project.show_video && matches!(target, RenderTarget::Export) && !project.clips.is_empty() {
        return Err("Show the Video track before exporting the picture.".into());
    }
    let layers=if subtitles.is_some() {caption_layers(project)} else {Vec::new()};
    let depth=project.show_video && layers.iter().any(|g|g.behind) && project.clips.iter().any(|c|c.chroma_key.is_some());
    let beats = crate::beats::timeline_beats(project);
    let mut effects = project.video_effects.filters_timed(w, h, &beats);
    if project.show_adjustments {
        for adjustment in &project.adjustments { effects.extend(adjustment.filters(w, h)); }
    }
    // Temporal noise advances its own state, while the other effects use the retained timestamps.
    let skip_before = preview_at.filter(|_| project.video_effects.grain <= 0.5)
        .and_then(|at| preview_prefix_to_skip(project, at));
    let prefix_trim = skip_before.map(|start| format!(",trim=start={start:.6}"))
        .unwrap_or_default();
    let mut graph = Vec::new();
    for (i, (clip,at)) in project.clips.iter().zip(project.clip_starts()).enumerate().filter(|_|project.show_video) {
        if clip.duration() < 0.01 {
            return Err(format!("Clip {} is too short", i + 1));
        }
        let speed = clip.effective_speed();
        let pts = if input_seek.is_some() { "PTS".to_owned() }
            else { format!("(PTS-STARTPTS)/{speed:.6}") };
        let shutter_fps = if project.motion_blur && fps < project.fps {
            // Keep more captured motion samples before reducing the rate for display.
            fps.max(project.fps.min(120.0).min(clip.fps * speed))
        } else {
            fps
        };
        let shutter = if project.motion_blur { shutter_filter(project, shutter_fps) } else { String::new() };
        let display_rate = if shutter_fps > fps { format!(",fps={fps:.6}") } else { String::new() };
        let fades = clip_fades(clip, "fade");
        let padding = if clip.chroma_key.is_some() { String::new() } else { format!(",{pad}:black") };
        let base_format = if clip.chroma_key.as_ref().is_some_and(|key| !key.use_color) { "rgba" } else { "yuv420p" };
        graph.push(format!(
            "[{i}:v]trim=start={:.6}:end={:.6},setpts={pts},fps={shutter_fps:.6}{prefix_trim},{scale}{padding},setsar=1,format={base_format}[base{i}]",
            clip.source_start, clip.source_end
        ));
        let mut picture=crate::slow::append(&mut graph,project,i,at,clip.duration());
        if let Some(key) = &clip.chroma_key {
            if key.lyric_depth_only && !key.matte_preview {
                if !depth {
                    graph.push(format!("[{picture}]null{shutter}{display_rate},{pad}:black{fades}[v{i}]"));
                    continue;
                }
                graph.push(format!("[{picture}]split[rawdepth{i}][keydepth{i}]"));
                graph.push(format!("[rawdepth{i}]null{shutter}{display_rate},{pad}:black{fades}[original{i}]"));
                picture=format!("keydepth{i}");
            }
            let [r, g, b] = key.color;
            let tolerance = key.tolerance.clamp(0.001, 1.0);
            let softness = key.softness.clamp(0.0, 1.0);
            let fades = fades.replace(",fade=", ",fade=alpha=1:");
            let screen = if g > r && g >= b { Some("green") } else if b > r && b > g { Some("blue") } else { None };
            let spill = screen.filter(|_| key.spill > 0.0).map_or(String::new(), |kind| {
                format!(",despill=type={kind}:mix={:.6}", key.spill.clamp(0.0, 1.0))
            });
            let matte = if key.matte_preview && !matches!(target, RenderTarget::Export) {
                ",alphaextract,format=yuv420p"
            } else { "" };
            let hex = format!("0x{r:02x}{g:02x}{b:02x}");
            let color = if !key.use_color { String::new() } else { match key.algorithm {
                // Chroma keying in YUV separates the screen colour from shadows and highlights on it.
                1 | 2 => format!(",format=yuva444p,chromakey={hex}:{tolerance:.6}:{:.6},format=rgba{spill}", softness * 0.5),
                _ => format!(",colorkey={hex}:{tolerance:.6}:{softness:.6}{spill}"),
            }};
            // Matte refinement: choke (erode) then feather (blur) the alpha channel only.
            let refine = if key.use_color && (key.choke > 0.0 || key.feather > 0.0) {
                let erode = ",erosion".repeat(key.choke.round().clamp(0.0, 12.0) as usize);
                let blur = if key.feather > 0.0 { format!(",gblur=sigma={:.3}", key.feather.clamp(0.0, 20.0)) } else { String::new() };
                format!(",split[keyrgb{i}][keya{i}];[keya{i}]alphaextract{erode}{blur}[keyalpha{i}];[keyrgb{i}][keyalpha{i}]alphamerge")
            } else { String::new() };
            let color = format!("{color}{refine}");
            let mut keyed = format!("[{picture}]null{shutter}{display_rate},format=rgba{color},{pad}:black@0{fades}");
            if let Some(ai) = &key.ai {
                let mask = ai.path(clip).filter(|p| p.is_file()).ok_or_else(||
                    format!("AI mask missing for {}. Restore the Sl-Envy Masks folder or analyze the clip again.", clip.name))?;
                let label = format!("ai{i}");
                let length = clip.duration();
                if ai.source_end <= clip.source_start || ai.source_start >= clip.source_end {
                    graph.push(format!("color=black:s={w}x{h}:r={shutter_fps:.8}:d={length:.8},format=gray[base{label}]"));
                } else {
                    let path = filter_path(&std::path::absolute(mask).map_err(|e| e.to_string())?);
                    let cut = (clip.source_start-ai.source_start).max(0.0);
                    let lead = ((ai.source_start-clip.source_start)/speed).max(0.0);
                    // Keep the in-progress sample at the cut. Its PTS may precede the
                    // first visible video frame by a fraction of the analysis interval.
                    let sample = (cut*ai.fps).floor()/ai.fps;
                    let overlap = (clip.source_end.min(ai.source_end)-clip.source_start.max(ai.source_start))/speed;
                    graph.push(format!("movie=filename={path},trim=start={sample:.9},setpts=(PTS-{cut:.9}/TB)/{speed:.8},fps={shutter_fps:.8}:start_time=0,tpad=stop_mode=clone:stop_duration=1,trim=duration={overlap:.9},tpad=start_duration={lead:.9}:stop_duration={length:.9}:color=black,trim=duration={length:.9}{prefix_trim},{scale},{pad}:black,setsar=1,format=gray[base{label}]"));
                }
                let mask = crate::slow::append(&mut graph,project,&label,at,length);
                graph.push(format!("[{mask}]null{shutter}{display_rate},format=gray[aimatte{i}]"));
                graph.push(format!("{keyed},split[aifg{i}][airgba{i}]"));
                graph.push(format!("[airgba{i}]alphaextract,format=gray[aialpha{i}]"));
                graph.push(format!("[aialpha{i}][aimatte{i}]blend=all_mode=multiply,format=gray[aicombined{i}]"));
                keyed = format!("[aifg{i}][aicombined{i}]alphamerge");
            }
            if key.mask.is_some() {
                let path = filter_path(&asset_dir.join(format!("mask{i}.ass")));
                graph.push(format!("{keyed},split[fg{i}][rgba{i}]"));
                graph.push(format!("[rgba{i}]alphaextract,format=gray,split[alpha{i}][blank{i}]"));
                // libass draws video-range white (235). Expand the matte back to
                // full-range alpha so an isolated subject stays fully opaque.
                graph.push(format!("[blank{i}]format=yuv420p,lutyuv=y=16:u=128:v=128,setparams=range=limited,ass=filename={path},extractplanes=y,lut=y='(val-16)*255/219'[shape{i}]"));
                graph.push(format!("[alpha{i}][shape{i}]blend=all_mode=multiply,format=gray[masked{i}]"));
                graph.push(format!("[fg{i}][masked{i}]alphamerge{matte}[v{i}]"));
            } else {
                graph.push(format!("{keyed}{matte}[v{i}]"));
            }
        } else {
            graph.push(format!("[{picture}]null{shutter}{display_rate}{fades}[v{i}]"));
        }
    }
    if !project.show_video {
        graph.push(format!("color=black:s={w}x{h}:r={fps:.6}:d={:.6}[video]", project.duration()));
    } else if project.clips.is_empty() || project.clips.iter().any(|c| c.timeline_start.is_some() || c.chroma_key.is_some()) {
        let duration = project.duration();
        graph.push(format!("color=black:s={w}x{h}:r={fps:.6}:d={duration:.6}[canvas]"));
        let mut canvas = String::from("canvas");
        let mut subject=String::from("subjectbase");
        if depth {graph.push(format!("color=black:s={w}x{h}:r={fps:.8}:d={duration:.9}[{subject}]"));}
        for (i, start) in project.paint_order() {
            let clip = &project.clips[i];
            let end = start + clip.duration();
            graph.push(format!("[v{i}]setpts=PTS+{start:.9}/TB[layer{i}]"));
            let mut picture=format!("layer{i}");
            if depth {
                let original=clip.chroma_key.as_ref().is_some_and(|k|k.lyric_depth_only && !k.matte_preview);
                if original {
                    graph.push(format!("[original{i}]setpts=PTS+{start:.9}/TB[pic{i}];[layer{i}]null[occ{i}]"));
                    graph.push(format!("[{subject}]drawbox=w=iw:h=ih:color=black:t=fill:enable='gte(t,{start:.9})*lt(t,{end:.9})'[clear{i}]"));
                    subject=format!("clear{i}");
                } else {graph.push(format!("[layer{i}]split[pic{i}][occ{i}]"));}
                picture=format!("pic{i}");
                let v=if clip.chroma_key.is_some(){255}else{0};
                graph.push(format!("[occ{i}]format=rgba,lutrgb=r={v}:g={v}:b={v}[occflat{i}]"));
                graph.push(format!("[{subject}][occflat{i}]overlay=eof_action=pass:repeatlast=0:enable='gte(t,{start:.9})*lt(t,{end:.9})'[sub{i}]"));
                subject=format!("sub{i}");
            }
            graph.push(format!("[{canvas}][{picture}]overlay=eof_action=pass:repeatlast=0:enable='gte(t,{start:.9})*lt(t,{end:.9})'[canvas{i}]"));
            canvas = format!("canvas{i}");
        }
        if depth {graph.push(format!("[{subject}]scale=in_range=tv:out_range=pc,format=gray[subjectmask]"));}
        graph.push(format!("[{canvas}]null[video]"));
    } else {
        let videos = (0..project.clips.len()).map(|i| format!("[v{i}]")).collect::<String>();
        let tail = (project.duration() - project.video_duration()).max(0.0);
        let pad = if tail > 0.0 {
            format!(",tpad=stop_mode=add:stop_duration={tail:.9}")
        } else { String::new() };
        graph.push(format!("{videos}concat=n={}:v=1:a=0{pad}[video]", project.clips.len()));
    }
    if with_audio {
        // The audio stems are authored in one place for both MP4 and native playback.
        graph.extend(audio_filter_lines(project)?);
    }
    let mut last = String::from("video");
    if !effects.is_empty() {
        graph.push(format!("[{last}]{}[graded]", effects.join(",")));
        last = "graded".into();
    }
    // Timeline image overlays are composited BEFORE subtitles; editing and MP4
    // export share the same image transforms and visibility times.
    let music_inputs = if project.music_enabled() { usize::from(project.song.is_some()) + project.audio_tracks.len() } else { 0 };
    let image_input = video_input_count(project) + music_inputs;
    for (i, image) in project.images.iter().enumerate().filter(|_| project.show_images) {
        let Some((start, end)) = project.image_range(image) else { continue };
        if !image.path.is_file() {
            return Err(format!("Image overlay is missing: {}", image.path.display()));
        }
        let width_pct = image.width_pct.clamp(1.0,100.0);
        let width_expr = image_expression(image,"t",width_pct as f64,
            |k| k.width_pct.clamp(1.0,100.0) as f64);
        let x_expr = image_expression(image,"t",image.x_pct.clamp(-100.0,200.0) as f64,
            |k| k.x_pct.clamp(-100.0,200.0) as f64);
        let y_expr = image_expression(image,"t",image.y_pct.clamp(-100.0,200.0) as f64,
            |k| k.y_pct.clamp(-100.0,200.0) as f64);
        let opacity = image.opacity.clamp(0.0,100.0) / 100.0;
        let alpha_motion = image.keyframes.iter().any(|k| k.opacity_pct < 99.99);
        let image_w = ((w as f32 * width_pct / 100.0).round() as u32).max(2)/2*2;
        let scale = if image.keyframes.is_empty() {
            format!("scale={image_w}:-2:flags=lanczos")
        } else {
            format!("scale=w='max(2,trunc({w}*({width_expr})/200)*2)':h=-2:flags=bicubic:eval=frame")
        };
        let alpha_filter = if alpha_motion {
            let alpha_expr = image_expression(image,"T",100.0,
                |k| k.opacity_pct.clamp(0.0,100.0) as f64);
            // geq is expensive; engage it only when opacity is actually keyframed.
            format!("format=gbrap,geq=r='r(X,Y)':g='g(X,Y)':b='b(X,Y)':a='alpha(X,Y)*{opacity:.5}*({alpha_expr})/100',format=rgba")
        } else {
            format!("format=rgba,colorchannelmixer=aa={opacity:.5}")
        };
        let mut look = String::new();
        let fade = (image.fade_ms / 1000.0).clamp(0.0, (end-start)/2.0);
        if fade > 0.0 {
            look.push_str(&format!(",fade=t=in:st={start:.6}:d={fade:.6}:alpha=1,fade=t=out:st={:.6}:d={fade:.6}:alpha=1", end-fade));
        }
        let sigma = image.blur.clamp(0.0,100.0)*h as f64/1080.0;
        if sigma > 0.001 {
            let margin = (sigma*3.0).ceil() as u32;
            look.push_str(&format!(",pad=iw+2*{margin}:ih+2*{margin}:{margin}:{margin}:color=black@0,gblur=sigma={sigma:.5}"));
        }
        if image.keyframes.iter().any(|k| k.rotation_offset.abs()>0.001) {
            let angle = image_expression(image,"t",0.0,|k| k.rotation_offset);
            look.push_str(&format!(",rotate=a='({:.6}+({angle}))*PI/180':ow='hypot(iw,ih)':oh='hypot(iw,ih)':c=none",image.rotation));
        } else if image.rotation.abs()>0.01 {
            let angle = image.rotation.to_radians();
            look.push_str(&format!(",rotate={angle:.5}:ow=rotw({angle:.5}):oh=roth({angle:.5}):c=none"));
        }
        // A GIF starts at its own first frame when its timeline interval opens.
        let offset = if is_gif(image) {
            format!("fps={fps:.6},setpts=PTS-STARTPTS+{:.9}/TB,", image.start)
        } else { String::new() };
        graph.push(format!(
            "[{}:v]{offset}{scale},{alpha_filter}{look}[overlay{i}]",
            image_input+i
        ));
        graph.push(format!(
            "[{last}][overlay{i}]overlay=x='W*({x_expr})/100-w/2':y='H*({y_expr})/100-h/2':format=auto:shortest=0:eof_action=repeat:enable='between(t,{start:.5},{end:.5})'[over{i}]"
        ));
        // The overlay output may be RGB, so final format conversion stays after all effects.
        last = format!("over{i}");
    }
    for (index, bars) in project.cinema_layers().enumerate() {
        let Some((start, end)) = bars.range(project.duration()) else { continue; };
        let tag = if index == 0 { String::new() } else { index.to_string() };
        let base_height = ((h as f32 * bars.height_pct.clamp(0.0, 30.0) / 200.0).round() as u32) * 2;
        let height = if bars.closes_to_center() { h.div_ceil(4) * 2 } else { base_height.max(2) };
        let in_sec = (bars.enter_seconds as f64).clamp(0.1, 6.0).min((end-start)*0.48);
        let out_sec = (bars.exit_seconds as f64).clamp(0.1, 6.0).min((end-start)*0.48);
        let ease = |value: String| {
            let x = format!("clip(({value}),0,1)");
            format!("({x}*{x}*(3-2*{x}))")
        };
        let mut amount = String::from("1");
        if matches!(bars.mode.as_str(), "enter" | "enter_exit") {
            amount = ease(format!("(t-{start:.5})/{:.5}", in_sec.max(0.01)));
        }
        if matches!(bars.mode.as_str(), "exit" | "enter_exit") {
            let retreat = ease(format!("(t-{:.5})/{:.5}", end-out_sec, out_sec.max(0.01)));
            amount = format!("({amount})*(1-{retreat})");
        }
        if bars.closes_to_center() {
            let closed_at = (end - 1.0 / fps).max(start);
            let progress = ease(format!("(t-{start:.9})/{:.9}", (closed_at - start).max(0.000001)));
            let closed = if bars.mode == "open" { format!("1-({progress})") } else { progress };
            let base = f64::from(base_height) / f64::from(height);
            amount = format!("{base:.9}+(1-{base:.9})*({closed})");
        }
        let visible = format!("gte(t,{start:.9})*lt(t,{end:.9})");
        amount = format!("({amount})*{visible}");
        graph.push(format!(
            "color=c=black:s={w}x{height}:r={fps:.6}:d={:.5},split=2[cinTopSrc{tag}][cinBottomSrc{tag}]",
            project.duration()+1.0
        ));
        graph.push(format!(
            "[{last}][cinTopSrc{tag}]overlay=x=0:y='-h*(1-({amount}))':eval=frame[cinTop{tag}]"
        ));
        graph.push(format!(
            "[cinTop{tag}][cinBottomSrc{tag}]overlay=x=0:y='H-h*({amount})':eval=frame[cinBars{tag}]"
        ));
        last = format!("cinBars{tag}");
    }
    if !layers.is_empty() {
        let fonts=filter_path(&asset_dir.join("fonts"));
        if depth {
            graph.push(format!("[{last}]split[beforetext][subjectrgb]"));
            graph.push("[subjectrgb][subjectmask]alphamerge[subjectpixels]".into());
            last="beforetext".into();
        }
        for (n,layer) in layers.iter().enumerate() {
            use crate::model::LyricFill;
            let decor=filter_path(&asset_dir.join(format!("lyric{n}-decor.ass")));
            graph.push(format!("[{last}]ass=filename={decor}:fontsdir={fonts}[decor{n}]"));
            last=format!("decor{n}");
            if layer.fill!=LyricFill::Solid {
                let glyph=filter_path(&asset_dir.join(format!("lyric{n}-glyph.ass")));
                let duration=project.duration();
                graph.push(format!("color=black@0:s={w}x{h}:r={fps:.8}:d={duration:.9},format=rgba,ass=filename={glyph}:fontsdir={fonts}:alpha=1,alphaextract,format=gray[glyph{n}]"));
                let source=match &layer.fill {
                    LyricFill::Video(path) => {
                        if !path.is_file(){return Err(format!("Missing lyric fill video: {}",path.display()));}
                        format!("movie=filename={}:loop=0,setpts=N/(FRAME_RATE*TB),fps={fps:.8},scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h}",filter_path(path))
                    }
                    _ => format!("movie=filename={},scale={w}:{h},loop=loop=-1:size=1:start=0,settb=AVTB,setpts=N/({fps:.8}*TB)",filter_path(&asset_dir.join(format!("lyric{n}.ppm"))))
                };
                graph.push(format!("{source},setsar=1,trim=duration={duration:.9},format=rgba[paint{n}]"));
                graph.push(format!("[paint{n}][glyph{n}]alphamerge[ink{n}]"));
                graph.push(format!("[{last}][ink{n}]overlay=eof_action=pass:repeatlast=0[text{n}]"));
                last=format!("text{n}");
            }
            if depth && layer.behind && !layers.get(n+1).is_some_and(|g|g.behind) {
                graph.push(format!("[{last}][subjectpixels]overlay[frontsubject]"));
                last="frontsubject".into();
            }
        }
    } else if let Some(path) = subtitles.filter(|_|project.show_lyrics) {
        let fonts = path.with_file_name("fonts");
        graph.push(format!(
            "[{last}]ass=filename={}:fontsdir={}[captions]", filter_path(path), filter_path(&fonts)
        ));
        last = "captions".into();
    }
    // When frames are discarded, the ending timestamp must stay relative to
    // the original timeline origin rather than the first retained frame.
    let trim_end = if skip_before.is_some() { "end" } else { "duration" };
    graph.push(format!("[{last}]trim={trim_end}={:.9},format=yuv420p[master]", project.duration()));
    match target {
        RenderTarget::Export => graph.push("[master]null[vout]".into()),
        RenderTarget::LivePreview { .. } => {
            let cadence = display_fps.filter(|&limit| fps > limit)
                .map_or_else(|| "null".into(), |limit| format!("fps={limit:.6}"));
            graph.push(format!("[master]{cadence}[vout]"));
        }
        RenderTarget::Preview { width, height } => {
            let (pw, ph) = (width.max(64), height.max(64));
            let cadence = display_fps.filter(|&limit| fps > limit)
                .map_or_else(String::new, |limit| format!("fps={limit:.6},"));
            graph.push(format!(
                "[master]{cadence}{}[vout]", preview_scale(pw as usize, ph as usize, display_fps.is_none())
            ));
        }
    }
    Ok(graph.join(";\n"))
}

fn shutter_filter(project: &Project, fps: f64) -> String {
    let (weights, precision) = if let Some(angle) = project.shutter_angle {
        let multiplier = (project.fps / 60.0).clamp(0.65, 2.6) * if project.smooth_shutter { 1.18 } else { 1.0 };
        let history = (angle*multiplier/110.0).clamp(0.0,(project.motion_samples.clamp(2,12)-1) as f64);
        let count = (history.ceil() as u32 + 1).max(2);
        let weights = (0..count).map(|age| {
            0.76_f64.powi(age as i32) * (history - age as f64 + 1.0).clamp(0.0, 1.0)
        }).collect::<Vec<_>>();
        (weights, 7)
    } else {
        let count = project.motion_samples.clamp(2,12);
        let weights = (0..count).map(|age| 0.62_f64.powi(age as i32)).collect::<Vec<_>>();
        (weights, 4)
    };
    // Feather the outer half so the oldest image fades out instead of leaving a hard echo.
    let tail = weights.len().saturating_sub(1).max(1) as f64;
    let weights: Vec<_> = weights.into_iter().enumerate().map(|(age, weight)| {
        let fade = (2.0 - 2.0 * age as f64 / (tail + 1.0)).clamp(0.0, 1.0);
        weight * fade * fade * (3.0 - 2.0 * fade)
    }).collect();
    let weights = if fps < project.fps { sample_shutter(&weights, fps / project.fps) } else { weights };
    let count = weights.len();
    let values = weights.iter().rev().map(|weight| format!("{weight:.precision$}")).collect::<Vec<_>>().join(" ");
    format!(",tmix=frames={count}:weights='{values}'")
}

fn sample_shutter(weights: &[f64], cadence_ratio: f64) -> Vec<f64> {
    let mut sampled = vec![0.0; (((weights.len() - 1) as f64 * cadence_ratio).ceil() as usize + 1).max(2)];
    // Share the weight between the two neighboring display samples, preserving
    // the total weight and average age of the shutter in seconds.
    for (age, weight) in weights.iter().enumerate() {
        let age = age as f64 * cadence_ratio;
        let before = age.floor() as usize;
        let after = age.ceil() as usize;
        sampled[before] += weight * (1.0 - age.fract());
        sampled[after] += weight * age.fract();
    }
    sampled
}

pub(crate) fn preview_scale(width: usize, height: usize, still: bool) -> String {
    let filter = if still { "lanczos+accurate_rnd+full_chroma_int" }
        else if width.max(height) > 640 { "lanczos+accurate_rnd" }
        else { "bicubic+accurate_rnd" };
    format!("scale={width}:{height}:force_original_aspect_ratio=decrease:flags={filter},pad={width}:{height}:(ow-iw)/2:(oh-ih)/2:black,format=rgb24")
}

fn preview_prefix_to_skip(project: &Project, at: f64) -> Option<f64> {
    let [clip] = project.clips.as_slice() else { return None; };
    // Other timeline sources can depend on decoded frames, frame counters, or
    // the EOF of a segment. Keep their full composition path.
    if !project.show_video || clip.timeline_start.is_some() || clip.fade_in > 0.01 || clip.fade_out > 0.01
        || !project.slows.is_empty() || (project.show_images && !project.images.is_empty())
        || project.cinema_layers().any(|bars| bars.range(project.duration()).is_some()) || !at.is_finite() || at >= project.duration()
    {
        return None;
    }
    // Trim after FPS conversion to keep the same frames and timestamps even
    // with variable-rate media. Give the shutter all its history before -ss.
    let blur_history = if project.motion_blur { 12.0 / project.fps } else { 0.0 };
    let start = at - 1.0 - blur_history;
    (start > 1.0).then_some(start)
}

pub(crate) fn paused_preview_input_seek(project: &Project, at: f64) -> Option<f64> {
    let prefix = preview_prefix_to_skip(project, at)?;
    let clip = &project.clips[0];
    if clip.source_start != 0.0 || clip.effective_speed() != 1.0
        || at + 1.0 / project.fps >= clip.duration() || !(project.video_effects.grain <= 0.5)
    {
        return None;
    }
    // Keep the preroll on the original FPS grid before timed/temporal filters.
    let seek = prefix - 2.0;
    // Near the source start, the verification process can cost more than the skipped decode.
    (seek >= 3.0).then_some(seek)
}

pub(crate) fn add_preview_inputs(cmd: &mut Command, project: &Project, input_seek: Option<f64>) {
    if let Some(seek) = input_seek {
        // Retain the preceding keyframe and its timestamps for VFR gaps.
        cmd.args(["-copyts", "-noaccurate_seek", "-ss"]).arg(format!("{seek:.6}"));
    }
    add_inputs(cmd, project);
}

fn write_caption_fonts(project: &Project, directory: &Path) -> Result<Vec<&'static str>, String> {
    const FACES: [(&str, &[u8]); 4] = [
        ("LiberationSans-Regular.ttf", include_bytes!("../assets/fonts/LiberationSans-Regular.ttf")),
        ("LiberationSans-Italic.ttf", include_bytes!("../assets/fonts/LiberationSans-Italic.ttf")),
        ("LiberationSans-Bold.ttf", include_bytes!("../assets/fonts/LiberationSans-Bold.ttf")),
        ("LiberationSans-BoldItalic.ttf", include_bytes!("../assets/fonts/LiberationSans-BoldItalic.ttf")),
    ];
    let mut used = [false; FACES.len()];
    let mut copied = Vec::new();
    let mut attempted = Vec::new();
    fs::create_dir(directory).map_err(|e| e.to_string())?;
    for line in &project.lyrics {
        let style = effective_style(project, line);
        let family = fonts::ass_family(&style.font);
        if family != fonts::FALLBACK_FAMILY && !attempted.contains(&family) {
            attempted.push(family);
            if fonts::copy_system_faces(family, directory) > 0 {
                copied.push(family);
            }
        }
        if !copied.contains(&family) {
            used[usize::from(style.bold) * 2 + usize::from(style.italic)] = true;
        }
    }
    for ((name, font), used) in FACES.into_iter().zip(used) {
        if used {
            fs::write(directory.join(name), font).map_err(|e| e.to_string())?;
        }
    }
    Ok(copied)
}

pub fn prepare(project: &Project, target: RenderTarget, with_audio: bool) -> Result<RenderJob, String> {
    prepare_at(project, target, with_audio, None, None, None)
}

pub fn prepare_preview(project: &Project, width: u32, height: u32, at: f64,
                       input_seek: Option<f64>) -> Result<RenderJob, String> {
    prepare_at(project, RenderTarget::Preview { width, height }, false, Some(at), None, input_seek)
}

pub fn prepare_playback(project: &Project, width: u32, height: u32, at: f64, display_fps: f64) -> Result<RenderJob, String> {
    prepare_at(project, RenderTarget::Preview { width, height }, false, Some(at), Some(display_fps), None)
}

pub fn prepare_live_preview(project: &Project, width: u32, height: u32, at: f64, display_fps: f64) -> Result<RenderJob, String> {
    prepare_at(project, RenderTarget::LivePreview { width, height }, false, Some(at), Some(display_fps), None)
}

fn prepare_at(project: &Project, target: RenderTarget, with_audio: bool, preview_at: Option<f64>,
              display_fps: Option<f64>, input_seek: Option<f64>) -> Result<RenderJob, String> {
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)
        .unwrap_or_default().as_nanos();
    let directory = std::env::temp_dir().join(format!(
        "sl_envy_render_{}_{}", std::process::id(), stamp
    ));
    fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
    let script = directory.join("filtergraph.txt");
    #[cfg(test)]
    let began = std::time::Instant::now();
    let result = (|| {
        let ass = if !project.show_lyrics || project.lyrics.is_empty() {
            None
        } else {
            let faces = write_caption_fonts(project, &directory.join("fonts"))?;
            write_caption_layers(project,&directory,&faces)?;
            let path = directory.join("captions.ass");
            fs::write(&path, subtitles_with_fonts(project, |family| faces.contains(&family))).map_err(|e| e.to_string())?;
            Some(path)
        };
        #[cfg(test)]
        eprintln!("prepare captions ({} lyrics): {:.1} ms", project.lyrics.len(), began.elapsed().as_secs_f64() * 1e3);
        for (i, clip) in project.clips.iter().enumerate().filter(|_| project.show_video) {
            if let Some(mask) = clip.chroma_key.as_ref().and_then(|key| key.mask.as_ref()) {
                let (w, h) = match target {
                    RenderTarget::LivePreview { width, height } => (width, height),
                    _ => (project.export_width, project.export_height)
                };
                let last = (clip.duration() * project.fps - 1e-7).ceil().max(1.0) - 1.0;
                fs::write(directory.join(format!("mask{i}.ass")), foreground_drawing(mask, w, h, last / project.fps))
                    .map_err(|e| e.to_string())?;
            }
        }
        let graph = build_graph_at(project, ass.as_deref(), target, with_audio, preview_at, display_fps, input_seek, &directory)?;
        #[cfg(test)]
        eprintln!("prepare graph build: {:.1} ms", began.elapsed().as_secs_f64() * 1e3);
        fs::write(&script, graph).map_err(|e| e.to_string())?;
        Ok(RenderJob { directory: directory.clone(), script, target })
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(directory);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Clip, Lyric};

    fn example() -> Project {
        let mut p = Project::default();
        p.fps = 140.0;
        p.motion_blur = true;
        p.clips.push(Clip {
            path: "example.mp4".into(), name: "Example".into(),
            source_start: 0.0, source_end: 3.0, media_duration: None, chroma_key: None, fps: 140.0,
            width: 1920, height: 1080, timeline_start: None, track: 0, uid: 0, timeline_color: None, fade_in: 0.0, fade_out: 0.0, has_audio: true, speed: 1.0, muted: false,
        });
        p.lyrics.push(Lyric { confidence: None, reviewed: false, color: None, start: 0.25, end: 1.5, text: "THE\nFOR YES".into(), look: None, look_overrides: Default::default(), keyframes: vec![] });
        p
    }

    #[test]
    fn capped_display_keeps_full_rate_master_and_absent_font_uses_bundled_face() {
        let mut project = example();
        project.style.font = "Impact".into();
        let ass = subtitles_with_fonts(&project, |_| false);
        assert!(ass.contains("Style: Main,Liberation Sans,"));
        assert_eq!(project.style.font, "Impact");
        let target = RenderTarget::Preview { width: 640, height: 360 };
        let capped = build_graph_at(&project, None, target, false, None, Some(60.0), None, Path::new(".")).unwrap();
        let uncapped = build_graph(&project, None, target, false).unwrap();
        assert_eq!(capped.split("[master]").next(), uncapped.split("[master]").next());
        assert!(capped.contains("[master]fps=60.000000,scale="));
        assert!(uncapped.contains("[master]scale="));
    }

    #[test]
    fn live_preview_preserves_extra_shutter_samples_before_capping_the_display_rate() {
        let mut project = example();
        project.motion_blur = true;
        let target = RenderTarget::LivePreview { width: 640, height: 360 };
        let live = build_graph_at(&project, None, target, false, None, Some(60.0), None, Path::new(".")).unwrap();
        let exact = build_graph(&project, None, RenderTarget::Export, false).unwrap();
        assert!(live.contains("fps=120.000000,scale=640:360:"));
        assert!(live.contains(",fps=60.000000[v0]"));
        assert!(exact.contains("fps=140.000000,scale=1920:1080:"));
        let weights = [1.0, 0.75, 0.25];
        let sampled = sample_shutter(&weights, 60.0 / 140.0);
        let time_weighted = |samples: &[f64], fps: f64| {
            samples.iter().enumerate().map(|(age, weight)| weight * age as f64 / fps).sum::<f64>()
        };
        assert!((sampled.iter().sum::<f64>() - weights.iter().sum::<f64>()).abs() < 1e-10);
        assert!((time_weighted(&sampled, 60.0) - time_weighted(&weights, 140.0)).abs() < 1e-10);
    }

    #[test]
    fn glitch_split_ringed_ghosts_follow_motion_and_tear_slices() {
        let mut p = example();
        p.lyrics[0].end = 4.0;
        p.style.apply_text_fx("Glitch");
        p.style.animation = "slide_left".into();
        let ass = subtitles_ass(&p);
        let ghosts: Vec<&str> = ass.lines().filter(|l| l.starts_with("Dialogue: -3") || l.starts_with("Dialogue: -2")).collect();
        assert_eq!(ghosts.len(), 2, "{ass}");
        assert!(ghosts.iter().all(|g| g.contains(r"\move(") && g.contains(r"\3c")), "{ghosts:?}");
        assert!(ass.lines().any(|l| l.starts_with("Dialogue: 4") && l.contains(r"\clip(")), "{ass}");
        assert_eq!(shift_position(r"\fad(1,2)\pos(10,20)", 5.0).as_deref(), Some(r"\fad(1,2)\pos(15.0,20)"));
        assert_eq!(shift_position(r"\move(10,20,30,40,0,500)", -5.0).as_deref(), Some(r"\move(5.0,20,25.0,40,0,500)"));
        if let Ok(path) = std::env::var("SLENVY_DUMP_ASS") {
            p.style.animation = "none".into();
            std::fs::write(path, subtitles_ass(&p)).unwrap();
        }
    }

    #[test]
    fn captions_include_stacking_and_motion() {
        let mut p = example();
        p.style.layout = "stack3".into();
        p.style.animation = "rise".into();
        p.style.glow = true;
        let text = subtitles_ass(&p);
        assert!(text.contains(r"THE\NFOR\NYES") || text.contains(r"THE\NFOR YES"));
        assert!(text.contains(r"\move("));
        assert!(text.contains("Dialogue: 0"));
    }
    #[test]
    fn captions_carry_font_shadow_opacity_and_layered_glow() {
        let mut p = example();
        let scale = p.export_height as f32 / 1080.0;
        p.style.font = "Impact".into();
        p.style.shadow = 2.0;
        p.style.shadow_opacity = 100.0;
        p.style.text_opacity = 80.0;
        p.style.glow = true;
        p.style.glow_size = 10.0;
        p.style.glow_opacity = 80.0;
        let ass = subtitles_ass(&p);
        let main = ass.lines().find(|line| line.starts_with("Style: Main,")).unwrap();
        assert!(main.starts_with("Style: Main,Impact,"), "{main}");
        assert!(main.contains(",&H33FFFFFF,"), "{main}");
        assert!(main.contains(&format!(",{:.2},", 2.0 * scale)), "{main}");
        assert!(ass.contains("Style: Glow,Impact,"));
        for layer in 0..=2 {
            assert!(ass.contains(&format!("Dialogue: {layer},")), "glow layer {layer}");
        }
        assert!(ass.contains(&format!("\\bord{:.2}", 10.0_f32 * 1.7 * scale)));
        // Without an outline there is no bright core, only the soft halo layers.
        p.style.outline_enabled = false;
        let soft = subtitles_ass(&p);
        assert!(soft.contains("Dialogue: 1,") && !soft.contains("Dialogue: 2,"));
        // Families that are not installed fonts draw in the bundled face.
        p.style.font = "Anton".into();
        assert!(subtitles_ass(&p).contains("Style: Main,Liberation Sans,"));
    }

    #[test]
    fn text_blur_scales_with_height_and_applies_to_letters_only() {
        let mut p = example();
        assert!(!subtitles_ass(&p).contains(r"\blur"), "no blur unless asked for");
        p.style.text_blur = 3.0;
        let expected = format!("\\blur{:.2}", 3.0 * p.export_height as f32 / 1080.0);
        let ass = subtitles_ass(&p);
        assert!(ass.contains(&expected), "{expected}");
        // Glow layers keep their own blur values and are not affected.
        p.style.glow = true;
        let glow = subtitles_ass(&p);
        assert!(glow.lines().any(|l| l.contains("Dialogue: 3,") && l.contains(&expected)));
        assert!(!glow.lines().any(|l| l.contains("Dialogue: 0,") && l.contains(&expected)));
    }

    #[test]
    fn low_letter_fill_draws_a_ring_and_a_faint_fill_without_shadow() {
        let mut p = example();
        p.style.shadow = 2.0;
        let solid = subtitles_ass(&p);
        assert!(!solid.contains("Dialogue: 4,"), "solid letters need no second layer");
        let solid_style = solid.lines().find(|l| l.starts_with("Style: Main,")).unwrap().to_owned();
        p.style.letter_fill = 26.0;
        let ass = subtitles_ass(&p);
        let ring = ass.lines().find(|l| l.starts_with("Dialogue: 3,")).unwrap();
        assert!(ring.contains(r"\1a&HFF&") && ring.contains(r"\shad0"), "{ring}");
        let fill = ass.lines().find(|l| l.starts_with("Dialogue: 4,")).unwrap();
        assert!(fill.contains(r"\bord0") && fill.contains(r"\shad0"), "{fill}");
        // The outline is half as wide while the letters are see-through.
        let hollow_style = ass.lines().find(|l| l.starts_with("Style: Main,")).unwrap();
        assert_ne!(solid_style, hollow_style);
        // A caption card never goes see-through.
        p.style.letter_fill = 0.0;
        p.style.caption_card = true;
        assert!(!subtitles_ass(&p).contains("Dialogue: 4,"));
    }

    #[test]
    fn reveal_slots_are_a_stable_permutation() {
        let tokens = ["THE", "FOR", "YES", "NOW", "GO"];
        assert_eq!(reveal_slots(&tokens, "seq"), vec![0, 1, 2, 3, 4]);
        let first = reveal_slots(&tokens, "random");
        assert_eq!(first, reveal_slots(&tokens, "random"));
        let mut sorted = first.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, vec![0, 1, 2, 3, 4]);
        assert_eq!(reveal_slots(&tokens[..1], "random"), vec![0]);
    }

    #[test]
    fn reveal_text_fades_each_unit_and_keeps_breaks_and_spaces() {
        let mut style = Style::default();
        assert_eq!(reveal_text(r"A B", 2000.0, &style, &[('1', 0)]), "A B");
        style.reveal = "word".into();
        style.reveal_span = 100.0;
        style.reveal_fade_ms = 200.0;
        let words = reveal_text(r"THE\NFOR YES", 2000.0, &style, &[('1', 0), ('3', 0x10)]);
        assert_eq!(words.matches(r"\t(").count(), 3);
        assert!(words.starts_with(r"{\1a&HFF&\3a&HFF&\t(0,200,\1a&H00&\3a&H10&)}THE"));
        assert!(words.contains(r"\NFOR") || words.contains(r"\N{"));
        assert!(words.contains("} {") || words.contains("}FOR"));
        style.reveal = "letter".into();
        style.reveal_out = true;
        let letters = reveal_text("AB", 1000.0, &style, &[('1', 0)]);
        assert_eq!(letters.matches(r"\t(").count(), 4);
        assert!(letters.contains(r"\t(0,200,") && letters.ends_with("B"));
    }

    #[test]
    fn word_reveal_replaces_whole_line_fade_out_when_fading_out_by_word() {
        let mut p = example();
        p.style.reveal = "word".into();
        p.style.reveal_out = true;
        p.style.fade_ms = 150;
        let ass = subtitles_ass(&p);
        assert!(ass.contains(r"\fad(150,0)"), "{ass}");
        assert_eq!(ass.matches(r"\t(").count(), 6);
        p.style.reveal_out = false;
        assert!(subtitles_ass(&p).contains(r"\fad(150,150)"));
    }

    #[test]
    fn revealed_cards_are_drawn_once_behind_the_whole_line() {
        let mut p = example();
        p.style.reveal = "letter".into();
        p.style.caption_card = true;
        let ass = subtitles_ass(&p);
        assert!(ass.contains("Dialogue: 2,"));
        assert!(ass.contains(r"\bord0\shad0\3a&HFF&\4a&HFF&"));
    }

    #[test]
    fn keyframed_captions_keep_each_channels_own_opacity() {
        let mut p = example();
        p.style.outline_opacity = 100.0;
        p.style.shadow_opacity = 100.0;
        p.lyrics[0].keyframes = vec![
            crate::model::LyricKeyframe { time: 0.0, opacity_pct: 0.0, ..Default::default() },
            crate::model::LyricKeyframe { time: 0.3, opacity_pct: 100.0, ..Default::default() }];
        let ass = subtitles_ass(&p);
        assert!(ass.contains(r"\1a&HFF&") && ass.contains(r"\3a&HFF&") && ass.contains(r"\4a&HFF&"));
        assert!(!ass.contains(r"\alpha"));
    }

    #[test]
    fn overlays_and_bars_use_one_master_for_both_targets() {
        let mut project = example();
        project.bars.height_pct = 12.0;
        project.bars.mode = "enter_exit".into();
        project.bars.start = 0.2;
        project.bars.end = 2.6;
        project.style.white_panel = true;
        let image_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        project.images.push(crate::model::ImageOverlay {
            path: image_path,
            start: 0.5, end: 2.1,
            ..Default::default()
        });
        let path = Path::new("captions.ass");
        let exp = build_graph(&project, Some(path), RenderTarget::Export, false).unwrap();
        let pre = build_graph(&project, Some(path), RenderTarget::Preview {width:640,height:360}, false).unwrap();
        assert_eq!(exp.split("[master]").next(), pre.split("[master]").next());
        assert!(exp.contains("colorchannelmixer=aa="));
        assert!(exp.contains("between(t,0.50000,2.10000)"));
        assert!(exp.contains("[cinBars]"));
        assert!(subtitles_ass(&project).contains("Dialogue: -1"));
    }
    #[test]
    fn audio_timeline_is_identical_for_preview_and_export() {
        let mut p = example();
        let second = Clip { has_audio: false, source_start: 0.0, source_end: 2.0,
            name: "No sound".into(), path: "silent.mp4".into(),
            ..p.clips[0].clone() };
        p.clips[0].source_start = 0.5;
        p.clips[0].source_end = 1.5;
        p.clips.push(second);
        let audio_only = build_audio_graph(&p).unwrap();
        assert!(audio_only.contains("[0:a]atrim=start=0.500000:end=1.500000"));
        assert!(audio_only.contains("anullsrc=r=48000:cl=stereo"));
        assert!(audio_only.contains("[ac0][ac1]concat=n=2:v=0:a=1[gameaudio]"));
        assert!(audio_only.contains("[gameaudio]apad=whole_dur="));
        let exported = build_graph(&p, None, RenderTarget::Export, true).unwrap();
        assert!(exported.contains(&audio_only));
        let preview = build_graph(&p, None, RenderTarget::Preview {
            width: 640, height: 360
        }, false).unwrap();
        assert!(!preview.contains("[aout]"));
        assert_eq!(
            exported.split("[master]").next().unwrap().split("[video]").next().unwrap(),
            preview.split("[master]").next().unwrap().split("[video]").next().unwrap()
        );

        p.song = Some("song.wav".into());
        let song = build_audio_graph(&p).unwrap();
        assert!(song.contains("[2:a]atrim=duration=3.000000"));
        assert!(!song.contains("[0:a]"));
    }

    #[test]
    fn slow_motion_uses_identical_sound_and_picture_speed() {
        let mut p = example();
        p.clips[0].speed = 0.25;
        assert!((p.duration()-12.0).abs() < 1e-6);
        let graph = build_graph(&p,None,RenderTarget::Export,true).unwrap();
        assert!(graph.contains("setpts=(PTS-STARTPTS)/0.250000"));
        assert!(graph.contains("atempo=0.500000,atempo=0.500000"));
        assert!(graph.contains("apad=whole_dur=12.000000"));
        let preview = build_graph(&p,None,RenderTarget::Preview {width:640,height:360},false).unwrap();
        assert!(preview.contains("setpts=(PTS-STARTPTS)/0.250000"));
    }
    #[test]
    fn lyric_keyframes_are_rendered_inside_shared_captions() {
        let mut p = example();
        p.style.glow = true;
        p.lyrics[0].keyframes = vec![
            crate::model::LyricKeyframe { time:0.0,x_pct:15.0,scale_pct:70.0,opacity_pct:0.0,
                ..Default::default() },
            crate::model::LyricKeyframe { time:0.3,x_pct:50.0,scale_pct:100.0,opacity_pct:100.0,
                ..Default::default() }];
        let ass = subtitles_ass(&p);
        assert!(ass.contains(r"\move("));
        assert!(ass.contains(r"\fscx70"));
        assert!(ass.contains(r"\t(0,"));
        assert!(ass.contains("Dialogue: 0"));
    }
    #[test]
    fn multiple_audio_tracks_share_the_export_mixer() {
        let mut p = example();
        p.audio_tracks.push(crate::model::AudioTrack {
            path:"sound.wav".into(),start:0.5,length:1.5,
            fade_in:0.2, fade_out:0.2,..Default::default()
        });
        let graph=build_audio_graph(&p).unwrap();
        assert!(graph.contains("[1:a]atrim=start=0.000000:duration=1.500000"));
        assert!(graph.contains("adelay=500:all=1"));
        assert!(graph.contains("afade=t=in"));
        let export=build_graph(&p,None,RenderTarget::Export,true).unwrap();
        assert!(export.contains(&graph));
        assert!(!graph.contains("[0:a]"));
        p.mix_game_audio=true;
        let mix=build_audio_graph(&p).unwrap();
        assert!(mix.contains("[gameaudio][sound0]amix=inputs=2"));
    }
    #[test]
    fn animated_images_use_frame_expressions_both_targets() {
        let mut p=example();
        p.images.push(crate::model::ImageOverlay {
            path:PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"),
            start:0.3,end:2.5,
            keyframes:vec![crate::model::ImageKeyframe {time:0.0,opacity_pct:0.0,
                x_pct:0.0,..Default::default()},
                crate::model::ImageKeyframe {time:0.5,opacity_pct:100.0,x_pct:70.0,
                ..Default::default()}],..Default::default()
        });
        let a=build_graph(&p,None,RenderTarget::Export,false).unwrap();
        let b=build_graph(&p,None,RenderTarget::Preview {width:640,height:360},false).unwrap();
        assert_eq!(a.split("[master]").next(),b.split("[master]").next());
        assert!(a.contains("geq=r='r(X,Y)'"));
        assert!(a.contains("eval=frame"));
    }
    #[test]
    fn picture_pipeline_is_identical_before_output() {
        let project = example();
        let subtitles = Path::new("captions.ass");
        let exported = build_graph(&project, Some(subtitles), RenderTarget::Export, false).unwrap();
        let preview = build_graph(&project, Some(subtitles), RenderTarget::Preview {
            width: 640, height: 360,
        }, false).unwrap();
        let shared = "[master]";
        assert_eq!(exported.split(shared).next(), preview.split(shared).next());
        assert!(exported.contains("tmix=frames=3"));
        assert!(preview.contains("tmix=frames=3"));
        assert!(exported.contains("fps=140.000000"));
        assert!(preview.contains("ass=filename="));
        assert!(!preview.contains("fps=60"));
    }
}

