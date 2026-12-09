//! Read-only migration from Python Sl-Envy 2.x `.lyricsproj` ZIP archives.
//!
//! The original archive is NEVER modified. Embedded media is copied into a
//! dedicated sibling folder, so native JSON projects can keep using it later.
//! Only the subset of the legacy editor that the native graph can reproduce is
//! imported; unsupported features are explicitly reported instead of silently
//! claiming exact project parity.
use crate::{media, model::{AudioTrack, CinematicBars, HorizontalPosition, ImageKeyframe,
                          ImageOverlay, Lyric, LyricKeyframe, Project, StyleOverrides, TextAnchor,
                          TextLook, VerticalPosition}};
use serde_json::Value;
use std::{collections::HashMap, fs::{self, File}, hash::{Hash, Hasher},
          io::{Read, Write}, path::{Path, PathBuf}};
use zip::ZipArchive;

const MAX_JSON: u64 = 12 * 1024 * 1024;
const MAX_MEDIA: u64 = 12 * 1024 * 1024 * 1024;
const MAX_TOTAL: u64 = 32 * 1024 * 1024 * 1024;

pub struct ImportReport {
    pub project: Project,
    pub notices: Vec<String>,
    pub media_directory: Option<PathBuf>,
}

fn number(data: &Value, key: &str, fallback: f64) -> f64 {
    let val = &data[key];
    let n = val.as_f64().or_else(|| val.as_str().and_then(|s| s.parse().ok()))
        .unwrap_or(fallback);
    if n.is_finite() { n } else { fallback }
}
fn text<'a>(data: &'a Value, key: &str) -> &'a str { data[key].as_str().unwrap_or("") }
fn flag(data: &Value, key: &str) -> bool { data[key].as_bool().unwrap_or(false) }
fn array(data: &Value) -> &[Value] { data.as_array().map(|x| x.as_slice()).unwrap_or(&[]) }
fn key(data: &Value) -> String {
    data.as_str().map(str::to_string).unwrap_or_else(|| data.to_string())
}
fn clean_name(name: &str) -> String {
    let mut s: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_' || *c == '.')
        .take(95).collect();
    if s.trim_matches('.').is_empty() { s = "media".into(); }
    s
}

/// ZIP member names must be exactly within media/ and contain no traversal,
/// backslashes, drive letters or directory separators after that prefix.
fn valid_media_member(s: &str) -> bool {
    if !s.starts_with("media/") || s.len() > 210 || s.contains('\\') || s.contains(':') || s.contains('\0') {
        return false;
    }
    let name = &s[6..];
    !name.is_empty() && !name.contains('/') && name != "." && name != ".." &&
        !name.starts_with('.') && !name.chars().any(char::is_control)
}

fn create_media_directory(source: &Path) -> Result<PathBuf, String> {
    let parent = source.parent().ok_or("Archive has no parent directory")?;
    let base = clean_name(source.file_stem().and_then(|s| s.to_str()).unwrap_or("legacy"));
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    source.hash(&mut hasher);
    let bytes = fs::metadata(source).map_err(|e| e.to_string())?;
    bytes.len().hash(&mut hasher);
    let t = bytes.modified().ok().and_then(|v| v.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|v| v.as_nanos()).unwrap_or(0);
    t.hash(&mut hasher);
    let folder = parent.join("Sl-Envy Native Imported Media")
        .join(format!("{base}-{:016x}", hasher.finish()));
    fs::create_dir_all(&folder).map_err(|e| format!("Cannot create media folder: {e}"))?;
    Ok(folder)
}

/// Extract a referenced media entry without ever trusting a ZIP pathname for
/// the destination. All writes are bounded and staged through .part files.
fn extract_member(archive: &mut ZipArchive<File>, name: &str, dir: &Path,
                  extracted: &mut HashMap<String, PathBuf>, total: &mut u64) -> Result<PathBuf, String> {
    if let Some(path) = extracted.get(name) { return Ok(path.clone()); }
    if !valid_media_member(name) { return Err("Unsafe media member name".into()); }
    let mut entry = archive.by_name(name).map_err(|_| "Media not embedded in project archive".to_string())?;
    let size = entry.size();
    if !entry.is_file() || size > MAX_MEDIA || *total > MAX_TOTAL.saturating_sub(size) {
        return Err("Embedded media exceeds safe import limit".into());
    }
    let target = dir.join(clean_name(&name[6..]));
    if target.is_file() && target.metadata().map(|m| m.len()).unwrap_or(0) == size {
        extracted.insert(name.into(), target.clone());
        return Ok(target);
    }
    let tmp = target.with_extension(format!("{}.part", std::process::id()));
    let result = (|| -> Result<(), String> {
        let mut out = File::create(&tmp).map_err(|e| e.to_string())?;
        let mut bounded = (&mut entry).take(size + 1);
        let copied = std::io::copy(&mut bounded, &mut out).map_err(|e| e.to_string())?;
        if copied != size { return Err("Embedded media size mismatch".into()); }
        out.flush().map_err(|e| e.to_string())?;
        drop(out);
        fs::rename(&tmp, &target).map_err(|e| e.to_string())?;
        Ok(())
    })();
    if result.is_err() { let _ = fs::remove_file(&tmp); }
    result?;
    *total += size;
    extracted.insert(name.into(), target.clone());
    Ok(target)
}

fn legacy_state(doc: &Value) -> Result<Value, String> {
    let state = &doc["state"];
    if let Some(s) = state.as_str() {
        serde_json::from_str(s).map_err(|e| format!("Invalid legacy project state: {e}"))
    } else if state.is_object() { Ok(state.clone()) }
    else { Err("Legacy project has no saved editing state".into()) }
}

/// Legacy tracks store individual property curves as arrays of {t,v,e}.
/// Convert them to the native line/image keyframe records at each original
/// control point. Shared source and per-line tracks retain their timing.
fn track_points(track: &Value) -> Vec<(f64, f64, String)> {
    let mut pts = Vec::new();
    for point in array(track).iter().take(128) {
        let t = number(point, "t", -1.0);
        let v = number(point, "v", f64::NAN);
        if t >= 0.0 && t <= 36000.0 && v.is_finite() {
            pts.push((t, v, text(point,"e").to_string()));
        }
    }
    pts.sort_by(|a,b| a.0.total_cmp(&b.0));
    pts.dedup_by(|a,b| (a.0-b.0).abs()<0.0001);
    pts
}
fn eased(mode: &str, x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    match mode { "in" => x*x, "out" => x*(2.0-x), "inout" => x*x*(3.0-2.0*x),
                 "hold" => 0.0, _ => x }
}
fn sample_track(track: &Value, time: f64, fallback: f64) -> f64 {
    let points = track_points(track);
    if points.is_empty() { return fallback; }
    if time <= points[0].0 { return points[0].1; }
    for pair in points.windows(2) {
        let (a,b) = (&pair[0],&pair[1]);
        if time < b.0 {
            let ratio = (time-a.0).max(0.0) / (b.0-a.0).max(0.0001);
            return a.1 + (b.1-a.1)*eased(&a.2, ratio);
        }
    }
    points.last().map(|p|p.1).unwrap_or(fallback)
}
fn key_times(tracks: &[&Value], fields: &[&str], max_time: f64) -> Vec<f64> {
    let mut t = Vec::new();
    for tracks in tracks {
        for field in fields {
            for point in track_points(&tracks[*field]) {
                if point.0 <= max_time { t.push(point.0); }
            }
        }
    }
    t.sort_by(f64::total_cmp);
    t.dedup_by(|a,b| (*a-*b).abs()<0.0001);
    t.truncate(64);
    t
}
fn chosen_track<'a>(individual: &'a Value, shared: &'a Value, name: &str) -> &'a Value {
    if individual[name].as_array().is_some_and(|v| !v.is_empty()) { &individual[name] }
    else { &shared[name] }
}

fn legacy_anchor(style: &Value) -> Option<[f32; 2]> {
    let (Some(x), Some(y)) = (style["posX"].as_f64(), style["posY"].as_f64()) else { return None; };
    Some([x.clamp(0.0, 100.0) as f32, y.clamp(0.0, 100.0) as f32])
}

fn legacy_horizontal(value: &str) -> Option<HorizontalPosition> {
    match value {
        "left" => Some(HorizontalPosition::Left),
        "center" => Some(HorizontalPosition::Center),
        "right" => Some(HorizontalPosition::Right),
        _ => None,
    }
}

fn legacy_vertical(value: &str) -> Option<VerticalPosition> {
    match value {
        "top" => Some(VerticalPosition::Top),
        "middle" => Some(VerticalPosition::Middle),
        "bottom" => Some(VerticalPosition::Bottom),
        _ => None,
    }
}

fn legacy_layout(value: &str) -> Option<String> {
    matches!(value, "normal" | "stack2" | "stack3" | "single").then(|| value.to_owned())
}

fn legacy_look(look: &Value, height: u32) -> StyleOverrides {
    let optional_number = |key| {
        let value = number(look, key, f64::NAN);
        value.is_finite().then_some(value)
    };
    let color = |key| {
        let value = text(look, key);
        (value.len() == 7 && value.starts_with('#') && value.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit))
            .then(|| value.to_owned())
    };
    StyleOverrides {
        font: Some(text(look, "font")).filter(|font| !font.trim().is_empty()).map(str::to_owned),
        size: optional_number("size").map(|value| (value * f64::from(height) / 100.0).clamp(6.0, 320.0) as f32),
        bold: look["bold"].as_bool(),
        italic: look["italic"].as_bool(),
        uppercase: look["upper"].as_bool(),
        text_color: color("color"),
        outline: optional_number("outline").map(|value| value.clamp(0.0, 30.0) as f32),
        outline_color: color("outlineColor"),
        glow_color: color("glowColor"),
        margin: optional_number("margin").map(|value| value.clamp(0.0, 30.0) as f32),
        horizontal: legacy_horizontal(text(look, "hpos")),
        vertical: legacy_vertical(text(look, "vpos")),
        anchor: legacy_anchor(look).map(TextAnchor::Custom),
        layout: legacy_layout(text(look, "lineLayout")),
        animation: (text(look, "anim") == "none").then(|| "none".into()),
        reveal: matches!(text(look, "anim"), "none" | "word" | "letter").then(|| text(look, "anim").to_owned()),
        reveal_span: optional_number("animSpan").map(|value| value.clamp(5.0, 100.0) as f32),
        reveal_fade_ms: optional_number("animFade").map(|value| value.clamp(10.0, 2000.0) as f32),
        reveal_out: look["animOut"].as_bool(),
        fade_ms: optional_number("fade").map(|value| value.clamp(0.0, 2000.0) as u32),
        ..StyleOverrides::default()
    }
}

fn parse_style(project: &mut Project, state: &Value, notices: &mut Vec<String>) {
    let s = &state["S"];
    if !s.is_object() { return; }
    // Legacy sizes are percentages of frame HEIGHT; Rust ASS size is pixels.
    project.style.size = (number(s,"size",6.0)*project.export_height as f64 / 100.0).clamp(6.0,320.0) as f32;
    project.style.bold = s["bold"].as_bool().unwrap_or(true);
    project.style.italic = flag(s, "italic");
    project.style.uppercase = flag(s, "upper");
    project.style.margin = number(s,"margin",6.0).clamp(0.0,30.0) as f32;
    project.style.outline_enabled = s["outlineOn"].as_bool().unwrap_or(true);
    project.style.outline = number(s,"outline",2.0).clamp(0.0,30.0) as f32;
    if let Some(color) = s["outlineColor"].as_str() {
        project.style.outline_color = color.to_owned();
    }
    project.style.vertical = Some(legacy_vertical(text(s, "vpos")).unwrap_or(VerticalPosition::Bottom));
    project.style.center = project.style.vertical == Some(VerticalPosition::Middle);
    project.style.horizontal = legacy_horizontal(text(s, "hpos")).unwrap_or_default();
    project.style.text_position_pct = legacy_anchor(s);
    project.style.white_text = text(s,"color").is_empty() || text(s,"color").eq_ignore_ascii_case("#ffffff");
    project.style.text_color = text(s,"color").to_owned();
    project.style.glow = number(s,"glow",0.0)>0.01;
    if text(s,"glowColor").starts_with('#') { project.style.glow_color = text(s,"glowColor").into(); }
    if !text(s,"font").trim().is_empty() { project.style.font = text(s,"font").trim().to_owned(); }
    project.style.text_opacity = number(s,"opacity",100.0).clamp(0.0,100.0) as f32;
    project.style.outline_opacity = number(s,"outlineOpacity",100.0).clamp(0.0,100.0) as f32;
    project.style.shadow = number(s,"shadow",0.0).clamp(0.0,8.0) as f32;
    project.style.shadow_opacity = number(s,"shadowOpacity",60.0).clamp(0.0,100.0) as f32;
    if number(s,"glow",0.0) > 0.01 { project.style.glow_size = number(s,"glow",4.0).clamp(0.0,20.0) as f32; }
    project.style.glow_opacity = number(s,"glowOpacity",75.0).clamp(0.0,100.0) as f32;
    project.style.letter_fill = number(s,"fill",100.0).clamp(0.0,100.0) as f32;
    project.style.text_blur = number(s,"tblur",0.0).clamp(0.0,6.0) as f32;
    if matches!(text(s,"anim"), "word" | "letter") { project.style.reveal = text(s,"anim").to_owned(); }
    if text(s,"animOrder") == "random" { project.style.reveal_order = "random".into(); }
    project.style.reveal_span = number(s,"animSpan",60.0).clamp(5.0,100.0) as f32;
    project.style.reveal_fade_ms = number(s,"animFade",250.0).clamp(10.0,2000.0) as f32;
    project.style.reveal_out = flag(s, "animOut");
    project.style.white_panel = flag(s,"boxFull");
    project.style.caption_card = flag(s, "box") && !project.style.white_panel;
    project.style.card_padding_pct = number(s, "boxPad", 1.2).clamp(0.5, 8.0) as f32;
    project.style.fade_ms = number(s, "fade", 0.0).clamp(0.0, 2000.0) as u32;
    if let Some(color) = s["boxColor"].as_str() {
        project.style.panel_color = color.to_owned();
    } else if project.style.caption_card {
        project.style.panel_color = "#000000".into();
    }
    project.style.panel_width_pct = number(s,"boxWidth",100.0).clamp(10.0,100.0) as f32;
    project.style.panel_height_pct = number(s,"boxHeight",100.0).clamp(10.0,100.0) as f32;
    let default_box_opacity = if project.style.caption_card { 50.0 } else { 95.0 };
    project.style.panel_opacity = number(s,"boxOpacity", default_box_opacity).clamp(0.0,100.0) as f32;
    project.style.layout = legacy_layout(text(s,"lineLayout")).unwrap_or_else(|| "normal".into());
    if number(s,"mbAngle",0.0)>0.0 {
        project.motion_blur = true;
        project.motion_samples = number(s,"mbSamples",6.0).round().clamp(2.0,12.0) as u32;
        project.shutter_angle = Some(number(s,"mbAngle",0.0).clamp(0.0,1080.0));
        project.smooth_shutter = text(s,"mbMode") == "smooth";
    }
    project.bars = CinematicBars {
        height_pct: number(s,"lbox",0.0).clamp(0.0,30.0) as f32,
        mode: match text(s,"lboxAnim") { "in" => "enter", "out" => "exit",
                 "inout" => "enter_exit", _ => "static" }.into(),
        start: number(s,"lboxStart",0.0).max(0.0),
        end: number(s,"lboxEnd",0.0).max(0.0),
        enter_seconds: number(s,"lboxIn",1.5).clamp(0.1,6.0) as f32,
        exit_seconds: number(s,"lboxOut",1.5).clamp(0.1,6.0) as f32,
    };
    match serde_json::from_value(s.clone()) {
        Ok(effects) => project.video_effects = effects,
        Err(_) => notices.push("Some saved video effect values could not be read".into()),
    }

}

/// Convert the legacy JSON state once media identities have been resolved.
/// Separated from ZIP I/O for deterministic unit tests.
fn convert(doc: &Value, state: &Value, video: &HashMap<String, crate::model::Clip>,
           music: &HashMap<String, PathBuf>, images: &HashMap<String, PathBuf>) -> ImportReport {
    let mut project = Project { name: text(doc,"name").to_string(), ..Project::default() };
    project.end_at_audio = state["endAtAudio"].as_bool().unwrap_or(true);
    if project.name.trim().is_empty() { project.name = "Imported legacy project".into(); }
    let mut notices = Vec::new();
    let positions = array(&state["vitems"]);
    let mut cursor = 0.0_f64;
    let mut missing_video = 0;
    for item in positions {
        let id = key(&item["vid"]);
        let Some(source) = video.get(&id) else { missing_video+=1;continue };
        let mut clip = source.clone();
        clip.source_start = number(item,"a",0.0).clamp(0.0,source.source_end);
        clip.source_end = number(item,"b",source.source_end).clamp(clip.source_start,source.source_end);
        clip.uid = item["uid"].as_u64().unwrap_or_default();
        clip.fade_in = number(item,"fi",0.0).max(0.0);
        clip.fade_out = number(item,"fo",0.0).max(0.0);
        clip.muted = flag(item,"mute");
        if clip.duration()<0.02 { continue; }
        let original_at = number(item,"at",cursor);
        if original_at < 0.0 {
            clip.source_start -= original_at;
            if clip.duration() < 0.02 { continue; }
        }
        let at = original_at.max(0.0);
        clip.timeline_start = Some(at);
        clip.track = number(item,"track",0.0).max(0.0) as u32;
        cursor = cursor.max(at + clip.duration());
        project.clips.push(clip);
    }
    if missing_video>0 { notices.push(format!("{missing_video} timeline clip(s) could not find their source video")); }
    if project.clips.is_empty() && !video.is_empty() {
        notices.push("No usable timeline clips were found; imported the first embedded video at its full length".into());
        if let Some(first) = array(&doc["videos"]).iter().find_map(|v| video.get(&key(&v["id"]))) { project.clips.push(first.clone()); }
    }
    if !project.clips.is_empty() {
        project.fps = project.clips[0].fps.clamp(24.0,240.0);
        project.export_width=project.clips[0].width.max(64).min(3840);
        project.export_height=project.clips[0].height.max(64).min(2160);
        project.export_width-=project.export_width%2;
        project.export_height-=project.export_height%2;
    }
    // Use imported picture dimensions when translating legacy font percentages.
    parse_style(&mut project,state,&mut notices);
    let style = &state["S"];
    let offset = number(style,"offset",0.0);
    let saved_looks = array(&state["LOOKS"]);
    project.text_looks = saved_looks.iter().enumerate().map(|(i, look)| TextLook {
        name: format!("Look {}", i + 1),
        settings: legacy_look(look, project.export_height),
    }).collect();
    for cue in array(&state["cues"]) {
        let start = number(cue,"start",0.0)+offset;
        let end = number(cue,"end",0.0)+offset;
        let message = text(cue,"text");
        if !start.is_finite() || !end.is_finite() || end<=start || message.trim().is_empty() { continue; }
        let saved_index = cue["v"].as_u64().and_then(|value| value.checked_sub(1));
        let look = saved_index.and_then(|value| usize::try_from(value).ok())
            .filter(|&index| index < project.text_looks.len());
        let look_overrides = legacy_look(&cue["o"], project.export_height);
        let mut line = Lyric {
            start, end, text: message.to_owned(),
            confidence: cue["conf"].as_u64().map(|v| v.min(100) as u8),
            reviewed: false, color: None, look, look_overrides, keyframes: Vec::new(),
        };
        let [base_x, base_y] = project.lyric_style(&line).anchor_pct().map(f64::from);
        let individual = &cue["kf"];
        let shared = &style["kf"];
        let fields = &["x","y","scale","rot","opacity"];
        let times = key_times(&[individual,shared],fields,end-start);
        for t in times {
            let v = |field, default| sample_track(chosen_track(individual,shared,field),t,default);
            let ease = chosen_track(individual,shared,"x").as_array()
                .and_then(|a| a.iter().find(|k| (number(k,"t",-10.0)-t).abs()<0.001))
                .map(|k| text(k,"e")).filter(|s|!s.is_empty()).unwrap_or("linear");
            line.keyframes.push(LyricKeyframe {
                time:t, x_pct:(base_x+v("x",0.0)).clamp(-100.0,200.0) as f32,
                y_pct:(base_y+v("y",0.0)).clamp(-100.0,200.0) as f32,
                scale_pct:v("scale",100.0).clamp(1.0,500.0) as f32,
                opacity_pct:v("opacity",100.0).clamp(0.0,100.0) as f32,
                rotation_deg:v("rot",0.0).clamp(-360.0,360.0) as f32,
                easing:ease.into(),
            });
        }
        project.lyrics.push(line);
    }
    project.lyrics.sort_by(|a,b| a.start.total_cmp(&b.start));
    let legacy_styles = || std::iter::once(style).chain(saved_looks.iter())
        .chain(array(&state["cues"]).iter().map(|cue| &cue["o"]));
    if legacy_styles().any(|value| !crate::fonts::is_supported(text(value, "font"))) {
        notices.push("The project uses typefaces that are not installed fonts (for example Google fonts). Native captions draw those in Liberation Sans.".into());
    }
    if legacy_styles().any(|value| matches!(text(value, "anim"), "word" | "letter"))
        && project.lyrics.iter().any(|line| !line.keyframes.is_empty()) {
        notices.push("Word and letter reveal is not drawn on lines that have keyframes. Those lines show the whole line.".into());
    }
    for record in array(&state["slows"]) {
        let start=number(record,"start",0.0);
        let end=number(record,"end",0.0);
        if end>start {
            project.slows.push(crate::slow::Range { start,end,speed:number(record,"speed",1.0).clamp(0.1,1.0) });
        }
    }
    project.slow_mode = match text(&doc["ui"],"slMode") { "blend"=>"blend","frames"=>"frames",_=>"flow" }.into();
    let tracks = &state["tk"]["st"];
    project.show_video = tracks["video"]["vis"].as_bool().unwrap_or(true);
    project.show_audio = tracks["audio"]["vis"].as_bool().unwrap_or(true);
    project.lock_lyrics = flag(&tracks["text"], "lock");
    project.show_lyrics = tracks["text"]["vis"].as_bool().unwrap_or(true);
    project.show_images = tracks["image"]["vis"].as_bool().unwrap_or(true);
    project.show_adjustments = tracks["adjust"]["vis"].as_bool().unwrap_or(true);
    project.mute_video = flag(&tracks["video"], "mute");
    project.mute_audio = flag(&tracks["audio"], "mute");
    for saved in array(&state["adj"]) {
        match serde_json::from_value::<crate::effects::Adjustment>(saved.clone()) {
            Ok(adj) if adj.end > adj.start => project.adjustments.push(adj),
            _ => notices.push("Skipped an invalid adjustment layer".into()),
        }
    }
    let position_map: HashMap<String,&Value> = array(&state["mus"]).iter()
        .filter(|m|m.is_array() && !array(m).is_empty())
        .map(|m|(key(&m[0]),m)).collect();
    for rec in array(&doc["music"]) {
        let id = key(&rec["id"]);
        let Some(path) = music.get(&id) else { continue };
        let saved = position_map.get(&id).copied().unwrap_or(&Value::Null);
        let arr = array(saved);
        let get = |n:usize,default:f64| -> f64 {
            arr.get(n).and_then(|v|v.as_f64()).filter(|v|v.is_finite()).unwrap_or(default)
        };
        let trim = get(1,0.0).max(0.0);
        let trim_end = get(2,0.0);
        let delta = get(3,0.0);
        let start = trim+delta;
        let audible_in = trim + (-start).max(0.0);
        if trim_end > trim && audible_in >= trim_end { continue; }
        project.audio_tracks.push(AudioTrack {timeline_color: None, path:path.clone(), name:text(rec,"name").into(),
            media_duration: None,
            start:start.max(0.0),source_start:audible_in,length:if trim_end>trim {trim_end-audible_in}else{0.0},
            volume:(get(4,100.0)/100.0).clamp(0.0,2.0) as f32, speed:1.0, muted:false,
            fade_in:(get(5,0.0) - (-start).max(0.0)).max(0.0),fade_out:get(6,0.0).max(0.0)});
    }
    for layer in array(&state["layers"]) {
        let uid = key(&layer["uid"]);
        let Some(path)=images.get(&uid) else {continue};
        let start=number(layer,"start",0.0);
        let end=number(layer,"end",start+3.0);
        if end<=start {continue}
        let mut overlay=ImageOverlay { path:path.clone(),name:text(layer,"name").into(),
            start,end,x_pct:number(layer,"x",50.0) as f32,y_pct:number(layer,"y",50.0) as f32,
            width_pct:number(layer,"size",24.0) as f32,opacity:number(layer,"opacity",100.0) as f32,
            rotation:number(layer,"rot",0.0), fade_ms:number(layer,"fade",0.0), blur:number(layer,"blur",0.0),
            keyframes:Vec::new() };
        let kf=&layer["kf"];
        for t in key_times(&[kf],&["x","y","scale","opacity","rot"],end-start) {
            overlay.keyframes.push(ImageKeyframe {time:t,
                rotation_offset:sample_track(&kf["rot"],t,overlay.rotation)-overlay.rotation,
                x_pct:sample_track(&kf["x"],t,overlay.x_pct as f64) as f32,
                y_pct:sample_track(&kf["y"],t,overlay.y_pct as f64) as f32,
                width_pct:sample_track(&kf["scale"],t,overlay.width_pct as f64) as f32,
                opacity_pct:sample_track(&kf["opacity"],t,overlay.opacity as f64) as f32,
                easing:"linear".into()});
        }
        project.images.push(overlay);
    }
    if array(&state["layers"]).iter().any(|layer| number(layer,"glow",0.0)>0.0 || !array(&layer["kf"]["blur"]).is_empty() || !array(&layer["kf"]["glow"]).is_empty()) {
        notices.push("Image glow and animated blur need manual review".into());
    }
    // Imported archives can be opened and saved as native JSON. Never write
    // changes back to .lyricsproj: it remains the user's recovery copy.
    ImportReport {project,notices,media_directory:None}
}

pub fn import(path: &Path) -> Result<ImportReport,String> {
    let file=File::open(path).map_err(|e|format!("Cannot open legacy archive: {e}"))?;
    let mut zip=ZipArchive::new(file).map_err(|e|format!("Not a valid .lyricsproj ZIP: {e}"))?;
    if zip.len()>400 { return Err("Project archive has too many entries".into()); }
    let manifest:Value = {
        let mut item=zip.by_name("project.json").map_err(|_| "Archive has no project.json".to_string())?;
        if item.size()>MAX_JSON { return Err("Legacy project manifest is unusually large".into()); }
        let mut data=String::new();
        item.read_to_string(&mut data).map_err(|e|format!("Project manifest is not valid UTF-8: {e}"))?;
        serde_json::from_str(&data).map_err(|e|format!("Invalid legacy project JSON: {e}"))?
    };
    if !manifest.is_object() || text(&manifest,"app") != "Sl-Envy" {
        return Err("This archive is not a recognized Sl-Envy project".into());
    }
    let state=legacy_state(&manifest)?;
    let folder=create_media_directory(path)?;
    let mut extracted=HashMap::new();
    let mut total=0;
    let mut video=HashMap::new();
    let mut music=HashMap::new();
    let mut images=HashMap::new();
    let mut notices=Vec::new();
    for rec in array(&manifest["videos"]) {
        let id=key(&rec["id"]);
        let member=text(rec,"member");
        if member.is_empty() { notices.push(format!("Video '{}' was not embedded in original project",text(rec,"name")));continue; }
        match extract_member(&mut zip,member,&folder,&mut extracted,&mut total)
            .and_then(|p|media::probe(&p)) {
            Ok(clip)=>{video.insert(id,clip);},
            Err(err)=>notices.push(format!("Could not import video '{}': {err}",text(rec,"name"))),
        }
    }
    for rec in array(&manifest["music"]) {
        let id=key(&rec["id"]);let member=text(rec,"member");
        if member.is_empty() {notices.push(format!("Music '{}' was not embedded",text(rec,"name")));continue;}
        match extract_member(&mut zip,member,&folder,&mut extracted,&mut total) {
            Ok(p)=>{music.insert(id,p);},
            Err(err)=>notices.push(format!("Could not import music '{}': {err}",text(rec,"name"))),
        }
    }
    for rec in array(&manifest["images"]) {
        let id=key(&rec["uid"]);let member=text(rec,"member");
        if member.is_empty() {notices.push(format!("Image '{}' was not embedded",text(rec,"name")));continue;}
        match extract_member(&mut zip,member,&folder,&mut extracted,&mut total) {
            Ok(p)=>{images.insert(id,p);},
            Err(err)=>notices.push(format!("Could not import image '{}': {err}",text(rec,"name"))),
        }
    }
    let mut report=convert(&manifest,&state,&video,&music,&images);
    for track in report.project.audio_tracks.iter_mut().filter(|track| track.length <= 0.0) {
        match media::probe_audio_duration(&track.path) {
            Ok(seconds) => track.length = (seconds - track.source_start).max(0.0),
            Err(error) => notices.push(format!("Could not read audio length for '{}': {error}", track.name)),
        }
    }
    report.notices.extend(notices);
    report.media_directory=Some(folder);
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn legacy_state_string_and_time_mapping() {
        let doc=json!({"app":"Sl-Envy","name":"My montage","state":"{\"cues\":[{\"start\":1,\"end\":2,\"text\":\"HELLO\"}],\"S\":{\"size\":6,\"mbAngle\":180,\"mbSamples\":5},\"vitems\":[]}"});
        let state=legacy_state(&doc).unwrap();
        let report=convert(&doc,&state,&HashMap::new(),&HashMap::new(),&HashMap::new());
        assert_eq!(report.project.name,"My montage");
        assert_eq!(report.project.lyrics.len(),1);
        assert_eq!(report.project.lyrics[0].text,"HELLO");
        assert!(report.project.motion_blur);
        assert_eq!(report.project.motion_samples,5);
    }
    #[test]
    fn legacy_caption_keeps_appearance_and_dragged_anchor() {
        let state = json!({
            "S": {"bold":false,"italic":true,"upper":true,"vpos":"top","hpos":"right",
                  "outlineOn":false,"outlineColor":"#123456","posX":73,"posY":27},
            "cues": [{"start":0,"end":1,"text":"test",
                        "kf":{"x":[{"t":0,"v":-5,"e":"linear"}]}}]
        });
        let report = convert(&json!({}), &state, &HashMap::new(), &HashMap::new(), &HashMap::new());
        let style = &report.project.style;
        assert!(!style.bold && style.italic && style.uppercase && !style.outline_enabled);
        assert_eq!(style.outline_color, "#123456");
        assert!(style.horizontal == HorizontalPosition::Right);
        assert!(style.vertical_position() == VerticalPosition::Top);
        assert_eq!(style.anchor_pct(), [73.0, 27.0]);
        assert_eq!(report.project.lyrics[0].keyframes[0].x_pct, 68.0);
        let ass = crate::render::subtitles_ass(&report.project);
        assert!(ass.contains(",0.0,0.00,9,"));
        assert!(ass.contains("}TEST"));
    }
    #[test]
    fn legacy_looks_keep_assignments_sparse_overrides_and_anchored_keyframes() {
        let state = json!({
            "S": {"color":"#ffffff","fade":125,"box":true,"boxPad":2,"italic":true},
            "LOOKS": [{"color":"#1199ff","bold":false,"posX":80,"posY":15},
                       {"lineLayout":"stack2","size":9}],
            "cues": [{"start":0,"end":1,"text":"first","v":1,"o":{"color":"#dd5511","fade":200},
                       "kf":{"x":[{"t":0,"v":5,"e":"linear"}]}},
                      {"start":1,"end":2,"text":"second cue","v":2},
                      {"start":2,"end":3,"text":"fallback","v":17}]
        });
        let report = convert(&json!({}), &state, &HashMap::new(), &HashMap::new(), &HashMap::new());
        let project = report.project;
        let line = &project.lyrics[0];
        assert_eq!(line.look, Some(0));
        let look = project.lyric_style(line);
        assert!(!look.bold);
        assert!(look.italic && look.caption_card);
        assert_eq!(look.card_padding_pct, 2.0);
        assert_eq!(look.text_color, "#dd5511");
        assert_eq!(look.fade_ms, 200);
        assert_eq!(line.keyframes[0].x_pct, 85.0);
        assert_eq!(line.keyframes[0].y_pct, 15.0);
        assert_eq!(project.lyric_style(&project.lyrics[1]).size, 97.2);
        assert_eq!(project.lyric_style(&project.lyrics[1]).layout, "stack2");
        assert_eq!(project.lyrics[2].look, None);
        assert!(report.notices.is_empty());
    }
    #[test]
    fn overlapping_tracks_retain_timing_and_order() {
        let doc=json!({"app":"Sl-Envy","name":"Stack","state":null});
        let state=json!({"vitems":[{"vid":"v","a":0,"b":2,"at":0},
                                     {"vid":"v","a":2,"b":4,"at":0.5,"track":1}]});
        let clip=crate::model::Clip {path:"test.mp4".into(),name:"test".into(),
            source_start:0.0,media_duration: None, chroma_key: None, source_end:5.0,fps:60.0,width:640,height:360,
            timeline_start: None, track: 0, uid: 0, timeline_color: None, fade_in: 0.0, fade_out: 0.0, has_audio:false,speed:1.0,muted:false};
        let videos=HashMap::from([("v".to_string(),clip)]);
        let report=convert(&doc,&state,&videos,&HashMap::new(),&HashMap::new());
        assert_eq!(report.project.clips.len(),2);
        assert_eq!(report.project.duration(), 2.5);
        assert_eq!(report.project.clip_at(1.0), Some((0, 1.0)));
    }
    #[test]
    fn original_track_switches_and_older_native_defaults_are_preserved() {
        let p:Project=serde_json::from_value(json!({"name":"Older native edit"})).unwrap();
        assert!(p.show_video && p.show_audio && p.show_lyrics && p.show_images && p.show_adjustments);
        assert!(!p.mute_video && !p.mute_audio && !p.lock_lyrics);
        let state=json!({"tk":{"st":{"video":{"mute":true},"text":{"vis":false,"lock":true},
            "audio":{"vis":false,"mute":true},"image":{"vis":false},"adjust":{"vis":false}}}});
        let p=convert(&json!({}),&state,&HashMap::new(),&HashMap::new(),&HashMap::new()).project;
        assert!(p.show_video && p.mute_video && p.mute_audio && p.lock_lyrics);
        assert!(!p.show_audio && !p.show_lyrics && !p.show_images && !p.show_adjustments);
    }
    #[test]
    fn reads_an_actual_legacy_archive_without_modifying_it() {
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../tests/fixtures/legacy_text_image.lyricsproj");
        let dir = std::env::temp_dir().join(format!(
            "sl_envy_legacy_fixture_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let archive_path = dir.join("Fixture.lyricsproj");
        fs::copy(&fixture,&archive_path).unwrap();
        let original_size = fs::metadata(&archive_path).unwrap().len();
        let report = import(&archive_path).unwrap();
        assert_eq!(report.project.name, "Legacy Smoke Fixture");
        assert_eq!(report.project.lyrics.len(), 1);
        assert_eq!(report.project.images.len(), 1);
        assert_eq!(report.project.duration(), 4.0);
        assert_eq!(report.project.bars.mode, "enter_exit");
        assert!(report.project.style.glow);
        assert!(!report.project.lyrics[0].keyframes.is_empty());
        assert!(report.project.images[0].path.is_file());
        assert_eq!(fs::metadata(&archive_path).unwrap().len(), original_size);
        let _ = fs::remove_dir_all(&dir);
    }
    #[test]
    fn refuses_zip_traversal() {
        for s in ["../outside", "media/../outside", "media/../../bad", "C:/media/file", "media/\\foo", "media//foo"] {
            assert!(!valid_media_member(s),"accepted {s}");
        }
        assert!(valid_media_member("media/video_123.mp4"));
    }
}
