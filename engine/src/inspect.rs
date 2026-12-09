//! The inspector's properties for one timeline item, described as data so
//! any front end can draw them, with the same ranges as the egui panels.
use crate::{items::Item, model::Project};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Serialize, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Control {
    Number { min: f64, max: f64, step: f64, unit: &'static str },
    Toggle,
    Text { multiline: bool },
    /// `#rrggbb`
    Color,
    /// Shown, not edited.
    Info,
}

#[derive(Serialize, Debug)]
pub struct Property {
    pub key: &'static str,
    pub label: &'static str,
    pub section: &'static str,
    pub control: Control,
    pub value: Value,
}

#[derive(Serialize, Debug)]
pub struct Inspection {
    pub title: String,
    pub kind: &'static str,
    pub properties: Vec<Property>,
}

#[derive(Deserialize, Debug, Clone)]
pub struct SetProperty {
    pub item: Item,
    pub key: String,
    pub value: Value,
}

fn number(key: &'static str, label: &'static str, section: &'static str, value: f64, min: f64, max: f64, step: f64, unit: &'static str) -> Property {
    Property { key, label, section, control: Control::Number { min, max, step, unit }, value: json!(value) }
}

fn toggle(key: &'static str, label: &'static str, section: &'static str, value: bool) -> Property {
    Property { key, label, section, control: Control::Toggle, value: json!(value) }
}

fn text(key: &'static str, label: &'static str, section: &'static str, value: &str, multiline: bool) -> Property {
    Property { key, label, section, control: Control::Text { multiline }, value: json!(value) }
}

fn info(key: &'static str, label: &'static str, section: &'static str, value: String) -> Property {
    Property { key, label, section, control: Control::Info, value: json!(value) }
}

fn file_name(path: &std::path::Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// What the inspector shows for `item`, or None when it no longer exists.
pub fn inspect(p: &Project, item: Item) -> Option<Inspection> {
    if !item.exists(p) { return None; }
    Some(match item {
        Item::Clip(i) => {
            let c = &p.clips[i];
            let length = c.duration();
            Inspection { title: if c.name.trim().is_empty() { file_name(&c.path) } else { c.name.clone() }, kind: "Clip", properties: vec![
                text("name", "Name", "Clip", &c.name, false),
                number("speed", "Speed", "Speed", c.speed, 0.25, 2.0, 0.05, "×"),
                toggle("muted", "Mute this clip's audio", "Speed", c.muted),
                number("fade_in", "Fade in", "Fade", c.fade_in, 0.0, length, 0.05, "s"),
                number("fade_out", "Fade out", "Fade", c.fade_out, 0.0, length, 0.05, "s"),
                info("source", "Source in / out", "Source", format!("{:.2}s – {:.2}s", c.source_start, c.source_end)),
                info("format", "Format", "Source", format!("{}×{} · {:.3} fps", c.width, c.height, c.fps)),
                info("file", "File", "Source", file_name(&c.path)),
            ] }
        }
        Item::Lyric(i) => {
            let l = &p.lyrics[i];
            Inspection { title: format!("Line {}", i + 1), kind: "Lyric", properties: vec![
                text("text", "Text", "Line", &l.text, true),
                number("start", "Start", "Timing", l.start, 0.0, 36000.0, 0.01, "s"),
                number("end", "End", "Timing", l.end, 0.0, 36000.0, 0.01, "s"),
                toggle("reviewed", "Reviewed", "Timing", l.reviewed),
            ] }
        }
        Item::Audio(i) => {
            let t = &p.audio_tracks[i];
            Inspection { title: if t.name.trim().is_empty() { file_name(&t.path) } else { t.name.clone() }, kind: "Audio", properties: vec![
                text("name", "Name", "Track", &t.name, false),
                number("start", "Timeline start", "Track", t.start, 0.0, 36000.0, 0.02, "s"),
                number("source_start", "Source in", "Track", t.source_start, 0.0, 36000.0, 0.02, "s"),
                number("length", "Length (0 plays to the end)", "Track", t.length, 0.0, 36000.0, 0.05, "s"),
                number("volume", "Volume", "Level", f64::from(t.volume), 0.0, 2.0, 0.01, "×"),
                toggle("muted", "Mute track", "Level", t.muted),
                number("fade_in", "Fade in", "Fade", t.fade_in, 0.0, 5.0, 0.05, "s"),
                number("fade_out", "Fade out", "Fade", t.fade_out, 0.0, 5.0, 0.05, "s"),
            ] }
        }
        Item::Image(i) => {
            let m = &p.images[i];
            Inspection { title: if m.name.trim().is_empty() { file_name(&m.path) } else { m.name.clone() }, kind: "Image", properties: vec![
                text("name", "Name", "Image", &m.name, false),
                number("start", "Start", "Timing", m.start, 0.0, 36000.0, 0.05, "s"),
                number("end", "End", "Timing", m.end, 0.0, 36000.0, 0.05, "s"),
                number("fade_ms", "Fade in / out", "Timing", m.fade_ms, 0.0, 10000.0, 10.0, "ms"),
                number("x_pct", "Horizontal", "Position", f64::from(m.x_pct), 0.0, 100.0, 0.5, "%"),
                number("y_pct", "Vertical", "Position", f64::from(m.y_pct), 0.0, 100.0, 0.5, "%"),
                number("width_pct", "Size", "Position", f64::from(m.width_pct), 2.0, 100.0, 0.5, "%"),
                number("rotation", "Rotation", "Position", m.rotation, -360.0, 360.0, 1.0, "°"),
                number("opacity", "Opacity", "Look", f64::from(m.opacity), 0.0, 100.0, 1.0, "%"),
                number("blur", "Blur", "Look", m.blur, 0.0, 100.0, 0.5, ""),
            ] }
        }
        _ => return None,
    })
}

/// Applies one inspector change. Numbers are clamped to the ranges
/// `inspect` reports. Returns whether anything changed.
pub fn set(p: &mut Project, change: &SetProperty) -> Result<bool, String> {
    let Some(shown) = inspect(p, change.item) else { return Err("That item is gone.".into()) };
    let Some(property) = shown.properties.iter().find(|x| x.key == change.key) else {
        return Err(format!("Unknown property {}.", change.key));
    };
    let before = serde_json::to_vec(&*p).unwrap_or_default();
    let num = || -> Result<f64, String> {
        let Control::Number { min, max, .. } = property.control else { unreachable!() };
        let v = change.value.as_f64().filter(|v| v.is_finite()).ok_or("Expected a number.")?;
        Ok(v.clamp(min, max.max(min)))
    };
    let flag = || change.value.as_bool().ok_or_else(|| "Expected on or off.".to_string());
    let words = || -> Result<String, String> {
        let s = change.value.as_str().ok_or("Expected text.")?;
        if s.len() > 4096 { return Err("That text is too long.".into()); }
        Ok(s.to_owned())
    };
    match (change.item, change.key.as_str()) {
        (_, _) if property.control == Control::Info => return Err("That value can't be edited.".into()),
        (Item::Clip(i), "speed") => {
            // Like the egui slider: later clips ripple with the new length.
            let c = &mut p.clips[i];
            c.speed = num()?;
            let length = c.duration();
            c.fade_in = c.fade_in.min(length);
            c.fade_out = c.fade_out.min(length);
        }
        (Item::Clip(i), key) => {
            let c = &mut p.clips[i];
            match key {
                "name" => c.name = words()?,
                "muted" => c.muted = flag()?,
                "fade_in" => c.fade_in = num()?,
                "fade_out" => c.fade_out = num()?,
                _ => unreachable!(),
            }
        }
        (Item::Lyric(i), key) => {
            let l = &mut p.lyrics[i];
            match key {
                "text" => l.text = words()?,
                "start" => { let v = num()?; if v >= l.end - 0.05 { return Err("Start must be before the end.".into()); } l.start = v; }
                "end" => { let v = num()?; if v <= l.start + 0.05 { return Err("End must be after the start.".into()); } l.end = v; }
                "reviewed" => l.reviewed = flag()?,
                _ => unreachable!(),
            }
        }
        (Item::Audio(i), key) => {
            let t = &mut p.audio_tracks[i];
            match key {
                "name" => t.name = words()?,
                "start" => t.start = num()?,
                "source_start" => t.source_start = num()?,
                "length" => t.length = num()?,
                "volume" => t.volume = num()? as f32,
                "muted" => t.muted = flag()?,
                "fade_in" => t.fade_in = num()?,
                "fade_out" => t.fade_out = num()?,
                _ => unreachable!(),
            }
        }
        (Item::Image(i), key) => {
            let m = &mut p.images[i];
            match key {
                "name" => m.name = words()?,
                "start" => { let v = num()?; if v >= m.end - 0.05 { return Err("Start must be before the end.".into()); } m.start = v; }
                "end" => { let v = num()?; if v <= m.start + 0.05 { return Err("End must be after the start.".into()); } m.end = v; }
                "fade_ms" => m.fade_ms = num()?,
                "x_pct" => m.x_pct = num()? as f32,
                "y_pct" => m.y_pct = num()? as f32,
                "width_pct" => m.width_pct = num()? as f32,
                "rotation" => m.rotation = num()?,
                "opacity" => m.opacity = num()? as f32,
                "blur" => m.blur = num()?,
                _ => unreachable!(),
            }
        }
        _ => return Err("That item has no inspector yet.".into()),
    }
    Ok(serde_json::to_vec(&*p).unwrap_or_default() != before)
}

fn color(key: &'static str, label: &'static str, section: &'static str, value: &str) -> Property {
    Property { key, label, section, control: Control::Color, value: json!(value) }
}

/// The Look page: caption style and the picture's color, for the whole video.
pub fn look(p: &Project) -> Inspection {
    let s = &p.style;
    let v = &p.video_effects;
    Inspection { title: "Look".into(), kind: "Look", properties: vec![
        number("style.size", "Size", "Captions", f64::from(s.size), 6.0, 320.0, 1.0, "px"),
        toggle("style.bold", "Bold", "Captions", s.bold),
        toggle("style.italic", "Italic", "Captions", s.italic),
        toggle("style.uppercase", "Uppercase", "Captions", s.uppercase),
        color("style.text_color", "Text color", "Captions", &s.text_color),
        number("style.margin", "Distance from edge", "Captions", f64::from(s.margin), 0.0, 30.0, 0.5, "%"),
        number("style.outline", "Outline", "Outline & shadow", f64::from(s.outline), 0.0, 30.0, 0.5, "px"),
        color("style.outline_color", "Outline color", "Outline & shadow", &s.outline_color),
        number("style.shadow", "Shadow", "Outline & shadow", f64::from(s.shadow), 0.0, 8.0, 0.1, ""),
        toggle("style.glow", "Glow", "Glow", s.glow),
        number("style.glow_size", "Glow size", "Glow", f64::from(s.glow_size), 0.0, 20.0, 0.5, ""),
        color("style.glow_color", "Glow color", "Glow", &s.glow_color),
        number("fx.brightness", "Brightness", "Color", v.brightness, -50.0, 50.0, 1.0, ""),
        number("fx.contrast", "Contrast", "Color", v.contrast, 50.0, 200.0, 1.0, "%"),
        number("fx.saturation", "Saturation", "Color", v.saturation, 0.0, 300.0, 1.0, "%"),
        number("fx.vibrance", "Vibrance", "Color", v.vibrance, 0.0, 100.0, 1.0, ""),
        number("fx.temperature", "Temperature", "Color", v.temperature, -100.0, 100.0, 1.0, ""),
        number("fx.tint", "Tint", "Color", v.tint, -100.0, 100.0, 1.0, ""),
        number("fx.hue", "Hue", "Color", v.hue, -180.0, 180.0, 1.0, "°"),
        number("fx.blur", "Blur", "Color", v.blur, 0.0, 20.0, 0.5, ""),
    ] }
}

/// Applies one Look change. Caption settings go through the same checks
/// Céline's edits use.
pub fn set_look(p: &mut Project, key: &str, value: &Value) -> Result<bool, String> {
    let shown = look(p);
    let property = shown.properties.iter().find(|x| x.key == key).ok_or_else(|| format!("Unknown setting {key}."))?;
    let before = serde_json::to_vec(&*p).unwrap_or_default();
    if let Some(field) = key.strip_prefix("style.") {
        if p.lock_lyrics { return Err("The lyrics are locked.".into()); }
        let raw = match value { Value::String(s) => s.clone(), Value::Bool(b) => b.to_string(), Value::Number(n) => n.to_string(), _ => return Err("Unexpected value.".into()) };
        crate::assistant::set_lyric_style(p, field, &raw)?;
    } else if let Some(field) = key.strip_prefix("fx.") {
        let Control::Number { min, max, .. } = property.control else { unreachable!() };
        let n = value.as_f64().filter(|n| n.is_finite()).ok_or("Expected a number.")?.clamp(min, max);
        let v = &mut p.video_effects;
        match field {
            "brightness" => v.brightness = n, "contrast" => v.contrast = n, "saturation" => v.saturation = n,
            "vibrance" => v.vibrance = n, "temperature" => v.temperature = n, "tint" => v.tint = n,
            "hue" => v.hue = n, "blur" => v.blur = n, _ => unreachable!(),
        }
    }
    Ok(serde_json::to_vec(&*p).unwrap_or_default() != before)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> Project {
        serde_json::from_value(json!({
            "clips": [{"name":"a","path":"a.mkv","fps":30,"width":64,"height":64,"has_audio":false,"source_start":0,"source_end":4},
                      {"name":"b","path":"b.mkv","fps":30,"width":64,"height":64,"has_audio":false,"source_start":0,"source_end":4}],
            "lyrics": [{"start":1,"end":2,"text":"hello"}]
        })).unwrap()
    }

    fn change(item: Item, key: &str, value: Value) -> SetProperty { SetProperty { item, key: key.into(), value } }

    #[test]
    fn lists_clip_and_lyric_properties() {
        let p = project();
        let clip = inspect(&p, Item::Clip(0)).unwrap();
        assert_eq!(clip.kind, "Clip");
        assert!(clip.properties.iter().any(|x| x.key == "speed" && x.value == json!(1.0)));
        let line = inspect(&p, Item::Lyric(0)).unwrap();
        assert_eq!(line.properties[0].value, json!("hello"));
        assert!(inspect(&p, Item::Lyric(5)).is_none());
    }

    #[test]
    fn look_sets_caption_style_and_color() {
        let mut p = project();
        assert!(set_look(&mut p, "style.size", &json!(80)).unwrap());
        assert_eq!(p.style.size, 80.0);
        let bold = !p.style.bold;
        assert!(set_look(&mut p, "style.bold", &json!(bold)).unwrap());
        assert!(set_look(&mut p, "style.text_color", &json!("#ff0000")).unwrap());
        assert!(set_look(&mut p, "style.text_color", &json!("red")).is_err());
        assert!(set_look(&mut p, "fx.saturation", &json!(999)).unwrap());
        assert_eq!(p.video_effects.saturation, 300.0);
    }

    #[test]
    fn sets_and_clamps_values() {
        let mut p = project();
        assert!(set(&mut p, &change(Item::Clip(0), "speed", json!(9.0))).unwrap());
        assert_eq!(p.clips[0].speed, 2.0);
        // later clips ripple, as in the egui editor
        assert_eq!(p.clip_starts().nth(1), Some(2.0));
        assert!(set(&mut p, &change(Item::Lyric(0), "text", json!("hi there"))).unwrap());
        assert_eq!(p.lyrics[0].text, "hi there");
        assert!(!set(&mut p, &change(Item::Lyric(0), "text", json!("hi there"))).unwrap());
        assert!(set(&mut p, &change(Item::Lyric(0), "end", json!(0.5))).is_err());
        assert!(set(&mut p, &change(Item::Clip(0), "source", json!("x"))).is_err());
        assert!(set(&mut p, &change(Item::Clip(0), "muted", json!(3))).is_err());
    }
}
