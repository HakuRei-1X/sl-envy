//! Céline's workers, shared by every front end: it turns a plain request into
//! steps (the planner Classic's Céline uses), and runs the steps against a
//! draft copy of the project. Whisper and beat detection come in through the
//! `Tools` trait, so a step that needs them really runs them.
use crate::model::{AudioTrack, Clip, Lyric, Project};

/// One timeline piece of a cut: original timeline range and its new start.
#[derive(Clone, Debug)]
pub struct Seg { pub a: f64, pub b: f64, pub at: f64, pub label: String }

pub fn tc(t: f64) -> String {
    let t = t.max(0.0);
    let m = (t / 60.0).floor();
    format!("{:02}:{:04.1}", m as u32, t - m * 60.0)
}

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// Lyrics from the music itself: Whisper on the song or music track.
    MusicLyrics,
    NeedMedia,
    Transcript { why: &'static str },
    FindQuote,
    PickMoments,
    AssembleCut,
    Reframe { w: u32, h: u32 },
    CaptionsFromTranscript { vertical: bool },
    DuckUnderDialogue,
    FitMusic,
    Review,
    Search(String),
    RemoveRange(f64, f64),
    Filler,
    Split(f64),
    Speed(Option<usize>, f64),
    Mute(Option<usize>, bool),
    DeleteClip(usize),
    Fades(Option<usize>, f64, f64),
    Format(u32, u32),
    Grade { saturation: Option<f64>, contrast: Option<f64>, brightness: Option<f64> },
    CaptionStyle(StyleChange),
    MusicVolume(f32),
    CloseGaps,
    Seek(f64),
    NeedBeats,
    Look(&'static str),
    NeonEdges { color: Option<&'static str>, rainbow: bool, pulse: bool },
    Isolate(&'static str),
    Impact(&'static str, bool),
    VelocityRamp(f64),
    BeatCut(u8),
    TextFx(&'static str),
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct StyleChange { pub scale: Option<f32>, pub bold: Option<bool>, pub italic: Option<bool>, pub uppercase: Option<bool>, pub color: Option<String> }

pub fn words(text: &str) -> Vec<String> {
    text.to_lowercase().split(|c: char| !(c.is_alphanumeric() || c == ':' || c == '.' || c == '%' || c == '×' || c == '\''))
        .filter(|w| !w.is_empty()).map(|w| w.trim_matches('.').to_owned()).filter(|w| !w.is_empty()).collect()
}

pub fn has(text: &str, any: &[&str]) -> bool { any.iter().any(|k| text.contains(k)) }

/// A color named in the request, as (name, hex), for neon edges and color isolation.
fn color_named(text: &str) -> Option<(&'static str, &'static str)> {
    const COLORS: [(&str, &str); 10] = [("red", "#e0102a"), ("pink", "#ff2fd0"), ("magenta", "#ff2fd0"), ("purple", "#9b30ff"),
        ("blue", "#1e6bff"), ("cyan", "#00e5ff"), ("teal", "#00b3a4"), ("green", "#22dd55"), ("yellow", "#ffd400"), ("orange", "#ff7a00")];
    text.split(|c: char| !c.is_alphanumeric()).find_map(|word| COLORS.iter().copied().find(|(name, _)| *name == word))
}

/// Times written as 00:08.2, 1:02, 8.2s, 8 seconds, 30-second.
fn times(text: &str) -> Vec<f64> {
    let t = text.to_lowercase().replace(['–', '—'], " - ").replace(" to ", " - ");
    let tokens: Vec<&str> = t.split_whitespace().collect();
    let mut out = Vec::new();
    for (i, raw) in tokens.iter().enumerate() {
        let token = raw.trim_matches(|c: char| matches!(c, ',' | '(' | ')' | '"' | '“' | '”' | '?' | '!'));
        let token = token.trim_end_matches('.');
        if token.contains(':') {
            let parts: Vec<&str> = token.split(':').collect();
            let nums: Option<Vec<f64>> = parts.iter().map(|p| p.parse::<f64>().ok()).collect();
            if let Some(n) = nums {
                let v = match n.len() { 2 => n[0] * 60.0 + n[1], 3 => n[0] * 3600.0 + n[1] * 60.0 + n[2], _ => continue };
                out.push(v);
            }
            continue;
        }
        let (num, unit) = match token.find(|c: char| !(c.is_ascii_digit() || c == '.')) {
            Some(pos) => (&token[..pos], token[pos..].trim_start_matches('-')),
            None => (token, ""),
        };
        let Ok(value) = num.parse::<f64>() else { continue };
        let next = tokens.get(i + 1).map(|s| s.trim_matches(|c: char| !c.is_alphanumeric())).unwrap_or("");
        let unit = if unit.is_empty() { next } else { unit };
        if matches!(unit, "s" | "sec" | "secs" | "second" | "seconds") { out.push(value); }
        else if matches!(unit, "min" | "mins" | "minute" | "minutes" | "m") { out.push(value * 60.0); }
    }
    out
}

fn percent(text: &str) -> Option<f64> {
    words(text).iter().find_map(|w| w.strip_suffix('%').and_then(|n| n.parse::<f64>().ok()))
}

fn factor(text: &str) -> Option<f64> {
    words(text).iter().find_map(|w| w.strip_suffix(['x', '×']).and_then(|n| n.parse::<f64>().ok()))
        .or_else(|| percent(text).map(|p| p / 100.0))
}

fn clip_index(text: &str, count: usize) -> Option<usize> {
    let w = words(text);
    for (i, word) in w.iter().enumerate() {
        if word == "clip" || word == "scene" || word == "shot" {
            if let Some(n) = w.get(i + 1).and_then(|n| n.parse::<usize>().ok()) { return n.checked_sub(1); }
        }
    }
    let ordinals = [("first", 0usize), ("second", 1), ("third", 2), ("fourth", 3), ("fifth", 4)];
    for (i, word) in w.iter().enumerate() {
        if matches!(w.get(i + 1).map(String::as_str), Some("clip" | "scene" | "shot")) {
            if word == "last" { return count.checked_sub(1); }
            if let Some((_, n)) = ordinals.iter().find(|(o, _)| o == word) { return Some(*n); }
        }
    }
    None
}

fn bulk(text: &str) -> bool { has(text, &["all clips", "every clip", "each clip", "all scenes", "every scene", "each scene", "all shots", "whole video", "everything"]) }

const STRONG: &[&str] = &["never", "always", "best", "worst", "love", "hate", "believe", "changed", "change", "everything",
    "nothing", "truth", "real", "biggest", "first", "only", "must", "need", "dream", "fear", "proud", "important",
    "secret", "honestly", "matters", "matter", "life", "world", "future", "because", "why", "every", "impossible",
    "incredible", "amazing", "will", "can't", "won't", "together", "power", "free", "win", "built", "started", "anyone"];
const FILLER: &[&str] = &["um", "uh", "erm", "hmm", "uhm", "ah", "er", "mm", "like", "you know", "so", "okay"];

/// How quotable a transcript line is, 0..~1.6.
pub fn quote_score(line: &Lyric) -> f64 {
    let text = line.text.to_lowercase();
    let w: Vec<&str> = text.split(|c: char| !c.is_alphanumeric() && c != '\'').filter(|s| !s.is_empty()).collect();
    if w.is_empty() { return 0.0; }
    let n = w.len() as f64;
    let length = (1.0 - (n - 14.0).abs() / 14.0).clamp(0.0, 1.0);
    let strong = w.iter().filter(|x| STRONG.contains(x)).count() as f64;
    let filler = w.iter().filter(|x| FILLER.contains(x)).count() as f64;
    let mut score = 0.45 * length + 0.35 * (strong * 0.3).min(1.0) - 0.08 * filler;
    if line.text.contains('!') { score += 0.15; }
    if matches!(w[0], "i" | "we" | "you" | "this" | "if" | "nobody" | "everyone" | "the") { score += 0.08; }
    if has(&text, &["thanks for having", "hi ", "hello", "welcome", "my name is", "nice to"]) { score -= 0.35; }
    let seconds = line.end - line.start;
    if !(1.2..=14.0).contains(&seconds) { score -= 0.25; }
    if let Some(c) = line.confidence { score += f64::from(c.min(100)) / 100.0 * 0.15; }
    score
}

// ───────────────────────────── Cut building ─────────────────────────────


fn assemble(project: &Project, ranges: &[(f64, f64, String)]) -> (Vec<Clip>, Vec<Seg>) {
    let mut clips = Vec::new();
    let mut segs = Vec::new();
    let mut at = 0.0;
    for (a, b, label) in ranges {
        let (a, b) = (a.max(0.0), b.min(project.video_duration()));
        if b - a < 0.08 { continue; }
        let seg_start = at;
        let mut t = a;
        while t < b - 0.04 {
            let Some((index, _)) = project.clip_at(t + 0.001) else { t += 0.05; continue };
            let clip = &project.clips[index];
            let start = project.clip_starts().nth(index).unwrap_or(0.0);
            let source = clip.source_start + (t - start).max(0.0) * clip.effective_speed();
            let end = (start + clip.duration()).min(b);
            let mut piece = clip.clone();
            piece.source_start = source.max(clip.source_start);
            piece.source_end = (clip.source_start + (end - start) * clip.effective_speed()).min(clip.source_end);
            piece.timeline_start = None;
            piece.track = 0;
            piece.fade_in = 0.0;
            piece.fade_out = 0.0;
            piece.timeline_color = None;
            if piece.source_end - piece.source_start > 0.04 {
                at += piece.duration();
                clips.push(piece);
            }
            t = end;
        }
        segs.push(Seg { a, b, at: seg_start, label: label.clone() });
    }
    (clips, segs)
}

/// Maps an original timeline time into the cut, if it is kept.
#[allow(dead_code)]
fn map_time(segs: &[Seg], t: f64) -> Option<f64> {
    segs.iter().find(|s| t >= s.a - 1e-6 && t <= s.b + 1e-6).map(|s| s.at + (t - s.a))
}

/// Moves captions into the cut: keeps the parts inside kept ranges.
fn remap_lines(lines: &[Lyric], segs: &[Seg]) -> Vec<Lyric> {
    let mut out = Vec::new();
    for seg in segs {
        for line in lines {
            let (a, b) = (line.start.max(seg.a), line.end.min(seg.b));
            if b - a < 0.12 { continue; }
            let mut copy = line.clone();
            copy.start = seg.at + (a - seg.a);
            copy.end = seg.at + (b - seg.a);
            copy.keyframes.clear();
            out.push(copy);
        }
    }
    out.sort_by(|x, y| x.start.total_cmp(&y.start));
    out
}

/// Short-form captions: up to four words a card, timed by characters.
fn chunk_lines(lines: &[Lyric]) -> Vec<Lyric> {
    let mut out = Vec::new();
    for line in lines {
        let w: Vec<&str> = line.text.split_whitespace().collect();
        if w.len() <= 4 { out.push(line.clone()); continue; }
        let groups: Vec<String> = w.chunks(if w.len() % 4 == 1 { 3 } else { 4 }).map(|g| g.join(" ")).collect();
        let total: usize = groups.iter().map(|g| g.chars().count().max(1)).sum();
        let mut t = line.start;
        for g in groups {
            let share = (line.end - line.start) * g.chars().count().max(1) as f64 / total as f64;
            let mut piece = line.clone();
            piece.text = g;
            piece.start = t;
            piece.end = (t + share).min(line.end);
            piece.keyframes.clear();
            t += share;
            out.push(piece);
        }
    }
    out
}

fn speech_ranges(lines: &[Lyric]) -> Vec<[f64; 2]> {
    lines.iter().filter(|l| l.end > l.start).map(|l| [l.start, l.end]).collect()
}

/// request is not an edit it understands.
pub fn plan(t: &str, project: &Project, playhead: f64) -> Option<(Vec<Step>, f64, String)> {
    let mut steps = Vec::new();
    let ts = times(t);
    let count = project.clips.len();
    let vertical = has(t, &["vertical", "portrait", "9:16", "tiktok", "reels", "shorts", "story"]);
    let square = has(t, &["square", "1:1"]);
    let landscape = has(t, &["landscape", "16:9", "horizontal", "widescreen"]);
    let wants_captions = has(t, &["caption", "subtitle", "transcribe"]);
    let wants_duck = has(t, &["music", "song", "background"]) && has(t, &["under dialogue", "under the dialogue", "under voice", "under the voice", "under speech", "under the speech", "duck", "under talking", "while they talk", "when they talk", "under the interview"]);
    let has_music = project.song.is_some() || !project.audio_tracks.is_empty();
    let sung = has(t, &["music", "song", "track", "audio", "soundtrack", "vocals", "singing"]);
    let lyric_word = has(t, &["lyric", "transcribe", "transcript", "caption", "subtitle", "words", "whisper"]);
    let writing = has(t, &["write", "original", "about ", "make up", "compose", "invent", "new lyrics", "bigger", "smaller", "bold", "italic", "color", "colour", "font", "style", "volume", "quieter", "louder", "under dialogue", "duck", "lower the", "turn down", "turn up"]);
    if has_music && lyric_word && !writing
        && ((sung && has(t, &["lyric", "transcribe", "transcript", "words", "whisper", "caption", "subtitle"]))
            || (has(t, &["lyric"]) && has(t, &["generate", "get", "create", "extract", "pull", "grab", "add", "make", "from", "for"]))
            || (has(t, &["whisper"]) && has(t, &["use", "run", "try", "with"]))) {
        return Some((vec![Step::MusicLyrics], 0.0, "write the lyrics from your music with Whisper".into()));
    }
    let promo = has(t, &["promo", "highlight", "teaser", "trailer", "reel", "recap", "short version", "sizzle", "best moments", "-second", " second cut", "second edit"])
        && has(t, &["make", "create", "build", "cut", "turn", "edit"]);
    if promo {
        let seconds = ts.first().copied().filter(|s| (3.0..=600.0).contains(s)).unwrap_or(30.0);
        steps.push(Step::NeedMedia);
        steps.push(Step::Transcript { why: "to find quotes and dialogue" });
        steps.push(Step::FindQuote);
        steps.push(Step::PickMoments);
        steps.push(Step::AssembleCut);
        if vertical { steps.push(Step::Reframe { w: 1080, h: 1920 }); }
        else if square { steps.push(Step::Reframe { w: 1080, h: 1080 }); }
        if wants_captions { steps.push(Step::CaptionsFromTranscript { vertical }); }
        if wants_duck || has(t, &["lower the music", "lower music", "duck"]) { steps.push(Step::DuckUnderDialogue); }
        steps.push(Step::FitMusic);
        steps.push(Step::Review);
        let summary = format!("a {}-second{} promo", seconds.round(), if vertical { " vertical" } else { "" });
        return Some((steps, seconds, summary));
    }
    let mut summary = Vec::new();
    // Footage search
    if has(t, &["find", "search", "where does", "where do", "where did", "locate", "show me where", "jump to where"]) && has(t, &["say", "said", "says", "talk", "mention", "word", "find", "search", "about", "moment"]) {
        let topic = t.split_once(" about ").map(|(_, r)| r)
            .or_else(|| t.split_once(" says ").map(|(_, r)| r))
            .or_else(|| t.split_once(" say ").map(|(_, r)| r))
            .or_else(|| t.split_once(" said ").map(|(_, r)| r))
            .or_else(|| t.split_once(" mention ").map(|(_, r)| r))
            .or_else(|| t.split_once(" mentions ").map(|(_, r)| r))
            .or_else(|| t.split_once("find ").map(|(_, r)| r))
            .unwrap_or(t).trim_matches(|c: char| !c.is_alphanumeric() && c != ' ').to_owned();
        steps.push(Step::NeedMedia);
        steps.push(Step::Transcript { why: "to search what is said" });
        steps.push(Step::Search(topic.clone()));
        return Some((steps, 0.0, format!("find “{topic}”")));
    }
    if has(t, &["go to", "jump to", "seek to", "move playhead"]) && !ts.is_empty() {
        return Some((vec![Step::Seek(ts[0])], 0.0, format!("jump to {}", tc(ts[0]))));
    }
    // Timeline edits
    if has(t, &["filler", " ums", " um ", "uhs"]) && has(t, &["remove", "cut", "delete", "clean"]) {
        steps.push(Step::Filler); summary.push("remove filler words".to_owned());
    }
    if has(t, &["close gap", "close the gap", "remove gaps", "close gaps"]) { steps.push(Step::CloseGaps); summary.push("close gaps".into()); }
    let cut_verb = has(t, &["cut ", "remove ", "delete ", "trim "]);
    if cut_verb && ts.len() >= 2 && !has(t, &["clip "]) {
        let (a, b) = (ts[0].min(ts[1]), ts[0].max(ts[1]));
        steps.push(Step::RemoveRange(a, b)); summary.push(format!("cut {}–{}", tc(a), tc(b)));
    } else if cut_verb && ts.len() == 1 && has(t, &["first", "start", "beginning", "intro"]) {
        steps.push(Step::RemoveRange(0.0, ts[0])); summary.push(format!("trim the first {:.1} s", ts[0]));
    } else if cut_verb && ts.len() == 1 && has(t, &["last", "end", "ending", "outro"]) {
        let end = project.video_duration();
        steps.push(Step::RemoveRange((end - ts[0]).max(0.0), end)); summary.push(format!("trim the last {:.1} s", ts[0]));
    }
    if has(t, &["split"]) {
        let at = if has(t, &["playhead", "here", "current"]) || ts.is_empty() { playhead } else { ts[0] };
        steps.push(Step::Split(at)); summary.push(format!("split at {}", tc(at)));
    }
    if has(t, &["delete clip", "remove clip", "delete the clip", "remove the clip", "delete scene", "remove scene"]) {
        if let Some(i) = clip_index(t, count) { steps.push(Step::DeleteClip(i)); summary.push(format!("delete clip {}", i + 1)); }
    }
    if has(t, &["speed", "slow down", "faster", "slower", "slow-mo", "slow mo"]) && !has(t, &["timed speed"]) {
        let target = if bulk(t) { None } else { clip_index(t, count) };
        let value = factor(t).unwrap_or(if has(t, &["slow", "slower"]) { 0.75 } else { 1.25 });
        steps.push(Step::Speed(target, value.clamp(0.25, 2.0)));
        summary.push(format!("speed {value}×"));
    }
    if has(t, &["mute", "unmute", "silence"]) && has(t, &["clip", "scene", "shot", "video"]) && !has(t, &["music"]) {
        let on = !t.contains("unmute");
        let target = if bulk(t) { None } else { clip_index(t, count) };
        steps.push(Step::Mute(target, on)); summary.push(if on { "mute clip audio".into() } else { "unmute clip audio".into() });
    }
    if has(t, &["fade"]) && !has(t, &["music", "caption", "lyric", "text"]) {
        let secs = ts.first().copied().unwrap_or(0.5).clamp(0.0, 10.0);
        let (fin, fout) = (has(t, &["fade in", "fade-in", "fades"]) || !has(t, &["fade out", "fade-out"]),
            has(t, &["fade out", "fade-out", "fades"]) || !has(t, &["fade in", "fade-in"]));
        let target = if bulk(t) || clip_index(t, count).is_none() { None } else { clip_index(t, count) };
        steps.push(Step::Fades(target, if fin { secs } else { -1.0 }, if fout { secs } else { -1.0 }));
        summary.push("fades".into());
    }
    // Format and look
    if !promo && (vertical || square || landscape) && has(t, &["make", "set", "change", "switch", "turn", "convert", "reframe", "format", "export", "it "]) {
        let (w, h) = if vertical { (1080, 1920) } else if square { (1080, 1080) } else { (1920, 1080) };
        steps.push(Step::Reframe { w, h }); summary.push(format!("{w}×{h}"));
    }
    if has(t, &["black and white", "black & white", "grayscale", "greyscale", "monochrome", "b&w"]) {
        steps.push(Step::Grade { saturation: Some(0.0), contrast: None, brightness: None }); summary.push("black and white".into());
    } else if has(t, &["contrast", "saturation", "brighter", "darker", "brightness", "more color", "more colour", "punchier"]) {
        let p = percent(t);
        let up = !has(t, &["less", "lower", "reduce", "decrease", "darker"]);
        let contrast = has(t, &["contrast", "punchier"]).then(|| p.unwrap_or(if up { 120.0 } else { 85.0 }));
        let saturation = has(t, &["saturation", "more color", "more colour", "punchier"]).then(|| p.unwrap_or(if up { 125.0 } else { 75.0 }));
        let brightness = has(t, &["brighter", "darker", "brightness"]).then(|| if up { 12.0 } else { -12.0 });
        steps.push(Step::Grade { saturation, contrast, brightness }); summary.push("color grade".into());
    }
    // Captions
    let caption_target = has(t, &["caption", "subtitle", "lyric", "text"]);
    let mut style = StyleChange::default();
    if caption_target {
        if has(t, &["bigger", "larger", "increase"]) { style.scale = Some(1.25); }
        if has(t, &["smaller", "decrease"]) { style.scale = Some(0.8); }
        if has(t, &["not bold", "unbold", "no bold"]) { style.bold = Some(false); } else if has(t, &["bold"]) { style.bold = Some(true); }
        if has(t, &["not italic", "no italic"]) { style.italic = Some(false); } else if has(t, &["italic"]) { style.italic = Some(true); }
        if has(t, &["uppercase", "all caps", "capital"]) { style.uppercase = Some(true); }
        if has(t, &["lowercase", "sentence case"]) { style.uppercase = Some(false); }
        for (name, hex) in [("yellow", "#FFD60A"), ("white", "#FFFFFF"), ("red", "#FF3B30"), ("blue", "#3A86FF"), ("green", "#34C759"),
            ("pink", "#FF5FA2"), ("orange", "#FF9F0A"), ("black", "#000000"), ("purple", "#AF52DE"), ("wine", "#6E263D")] {
            if t.contains(name) && !t.contains("black and white") { style.color = Some(hex.into()); }
        }
    }
    if style != StyleChange::default() { steps.push(Step::CaptionStyle(style)); summary.push("caption style".into()); }
    else if wants_captions && has(t, &["add", "generate", "create", "make", "transcribe", "auto"]) {
        steps.push(Step::NeedMedia);
        steps.push(Step::Transcript { why: "to write the captions" });
        steps.push(Step::CaptionsFromTranscript { vertical: project.export_height > project.export_width });
        summary.push("add captions".into());
    }
    // Audio
    if wants_duck || (has(t, &["duck"]) && has(t, &["music"])) {
        steps.push(Step::NeedMedia);
        steps.push(Step::Transcript { why: "to find the dialogue" });
        steps.push(Step::DuckUnderDialogue);
        summary.push("lower music under dialogue".into());
    } else if has(t, &["music", "song", "background track"]) && has(t, &["volume", "lower", "quieter", "louder", "raise", "turn down", "turn up", "%"]) {
        let current = project.audio_tracks.first().map(|a| a.volume).unwrap_or(project.song_volume);
        let v = percent(t).map(|p| (p / 100.0) as f32)
            .unwrap_or(if has(t, &["louder", "raise", "turn up"]) { (current * 1.3).min(2.0) } else { current * 0.6 });
        steps.push(Step::MusicVolume(v.clamp(0.0, 2.0))); summary.push(format!("music volume {:.0}%", v * 100.0));
    }
    // Research effects: looks, neon edges, impacts, velocity ramps, beat cuts, text effects.
    for (keys, look) in [(&["4k", "high contrast", "crisp"][..], "4K contrast"), (&["purple neon", "pink neon", "purple and pink", "neon grade", "neon look"][..], "Purple neon"),
        (&["teal and orange", "teal & orange", "teal orange", "orange and teal", "cinematic grade"][..], "Teal & orange"),
        (&["red and black", "red & black", "red black"][..], "Red & black"), (&["color pop", "colour pop", "keep only", "color isolation", "colour isolation", "one color"][..], "Color pop")] {
        if has(t, keys) && !has(t, &["text", "caption", "lyric"]) { steps.push(Step::Look(look)); summary.push(format!("{look} look")); break; }
    }
    let named_color = color_named(t);
    if has(t, &["neon edge", "neon outline", "glowing edges", "neon trace"]) {
        let rainbow = has(t, &["rainbow", "cycling", "color cycle", "colour cycle"]);
        let pulse = has(t, &["pulse", "on the beat", "on beat", "with the beat", "to the beat"]);
        if pulse { steps.push(Step::NeedBeats); }
        steps.push(Step::NeonEdges { color: named_color.map(|c| c.1), rainbow, pulse });
        summary.push(format!("{}{}neon edges{}", named_color.map(|c| format!("{} ", c.0)).unwrap_or_default(),
            if rainbow { "rainbow " } else { "" }, if pulse { " pulsing on the beat" } else { "" }));
    }
    if let Some((name, hex)) = named_color.filter(|_| has(t, &["keep only", "only the", "color pop", "colour pop", "isolate", "everything else gray", "everything else grey", "everything else black and white"])) {
        steps.retain(|s| !matches!(s, Step::Look("Color pop")));
        summary.retain(|s| s != "Color pop look");
        steps.push(Step::Isolate(hex)); summary.push(format!("keep only {name}"));
    }
    if has(t, &["remove the grade", "reset the grade", "clear the grade", "clean look", "remove the look", "reset the look", "no grade"]) {
        steps.push(Step::Look("Clean")); summary.push("clean grade".into());
    }
    let beaty = has(t, &["on the beat", "on every beat", "on beat", "each beat", "to the beat", "with the beat"]);
    for (keys, name) in [(&["impact", "hit effect"][..], "Impact hit"), (&["flash"][..], "Flash"), (&["zoom punch", "punch zoom", "punch in", "zoom hit"][..], "Zoom punch"), (&["camera shake", "shake effect", "add shake", "screen shake"][..], "Shake")] {
        if has(t, keys) && !has(t, &["text", "caption"]) {
            if beaty { steps.push(Step::NeedBeats); }
            steps.push(Step::Impact(name, beaty)); summary.push(format!("{}{}", name.to_lowercase(), if beaty { " on the beat" } else { "" }));
        }
    }
    if has(t, &["velocity", "speed ramp", "ramp the speed", "ramp it"]) {
        let at = ts.first().copied().unwrap_or(playhead);
        steps.push(Step::VelocityRamp(at)); summary.push(format!("velocity ramp at {}", tc(at)));
    }
    if has(t, &["beat sync", "beat-sync", "sync to the beat", "sync cuts", "cut on the beat", "cut to the beat", "cut on every beat", "cut on beat", "cuts to the beat", "cut every 2 beats", "cut every two beats", "snap cuts", "snap the cuts"]) {
        let kind = if has(t, &["snap"]) { 3 } else if has(t, &["2 beats", "two beats", "other beat"]) { 2 } else { 1 };
        steps.push(Step::NeedBeats); steps.push(Step::BeatCut(kind)); summary.push("beat-synced cuts".into());
    }
    let text_target = has(t, &["text", "caption", "lyric", "subtitle", "title", "words"]);
    for (keys, preset) in [(&["karaoke"][..], "Karaoke"), (&["glitch"][..], "Glitch"), (&["chrome", "metallic"][..], "Chrome"),
        (&["gradient"][..], "Gradient"), (&["video in text", "video inside", "footage inside", "through the letters", "hollow"][..], "Video in text"),
        (&["blur in", "blur-in"][..], "Blur in"), (&["scale pop", "pop in", "pop-in"][..], "Scale pop"), (&["typewriter", "type on", "type-on"][..], "Typewriter"),
        (&["word pop", "word by word", "each word"][..], "Word pop"), (&["3d", "drift"][..], "3D drift"), (&["neon text", "neon caption", "neon sign", "neon lyric", "glowing text"][..], "Neon sign")] {
        if has(t, keys) && (text_target || matches!(preset, "Karaoke" | "Typewriter" | "Video in text")) {
            steps.push(Step::TextFx(preset)); summary.push(format!("{} text", preset.to_lowercase()));
        }
    }
    if has(t, &["clear text effects", "remove text effects", "no text effects"]) { steps.push(Step::TextFx("Clear effects")); summary.push("clear text effects".into()); }
    if steps.is_empty() { return None; }
    steps.dedup();
    if steps.iter().filter(|s| matches!(s, Step::Transcript { .. })).count() > 1 {
        let mut seen = false;
        steps.retain(|s| if matches!(s, Step::Transcript { .. }) { !std::mem::replace(&mut seen, true) } else { true });
    }
    if steps.iter().filter(|s| **s == Step::NeedMedia).count() > 1 {
        let mut seen = false;
        steps.retain(|s| if *s == Step::NeedMedia { !std::mem::replace(&mut seen, true) } else { true });
    }
    if steps.len() > 1 { steps.push(Step::Review); }
    Some((steps, 0.0, summary.join(", ")))
}

pub fn answer_project(t: &str, p: &Project, playhead: f64, selected_clip: Option<usize>) -> String {
    let dur = p.duration();
    let music = p.song.as_ref().and_then(|s| s.file_name()).map(|n| n.to_string_lossy().into_owned())
        .into_iter().chain(p.audio_tracks.iter().map(|a| a.name.clone())).collect::<Vec<_>>();
    if p.clips.is_empty() && p.lyrics.is_empty() && music.is_empty() {
        return "Your project is empty. Import media to start (File > Import media), or drop a video onto the editor.".into();
    }
    if has(t, &["how long", "duration", "length", "runtime"]) {
        return format!("Your edit runs {} ({:.1} s) with {} clip{}.", tc(dur), dur, p.clips.len(), if p.clips.len() == 1 { "" } else { "s" });
    }
    if has(t, &["resolution", "format", "aspect", "size", "frame rate", "fps", "vertical", "portrait"]) {
        let shape = if p.export_height > p.export_width { "vertical" } else if p.export_height == p.export_width { "square" } else { "landscape" };
        return format!("Output is {}×{} ({shape}) at {:.0} fps.", p.export_width, p.export_height, p.fps);
    }
    if has(t, &["caption", "lyric", "subtitle"]) {
        if p.lyrics.is_empty() { return "There are no captions yet. Ask me to “add captions” and I'll transcribe the dialogue.".into(); }
        let review = p.lyrics.iter().filter(|l| !l.reviewed && l.confidence.is_some_and(|c| c < 75)).count();
        return format!("{} caption line{}{}{}. Size {:.0} px{}.", p.lyrics.len(), if p.lyrics.len() == 1 { "" } else { "s" },
            if review > 0 { format!(", {review} need review") } else { String::new() },
            if p.lock_lyrics { ", locked" } else { "" }, p.style.size, if p.style.bold { ", bold" } else { "" });
    }
    if has(t, &["music", "song", "audio"]) {
        if music.is_empty() { return "No music yet. Use File > Add audio, then I can lower it under dialogue.".into(); }
        return format!("Music: {}. Ducking under dialogue is {}.", music.join(", "),
            if p.ducking.enabled { format!("on ({} ranges, {:.0}% level)", p.ducking.merged().len(), p.ducking.level * 100.0) } else { "off".into() });
    }
    if has(t, &["playhead", "where am i"]) {
        let clip = p.clip_at(playhead).map(|(i, _)| format!(" on clip {} ({})", i + 1, p.clips[i].name)).unwrap_or_default();
        return format!("The playhead is at {}{clip}.", tc(playhead));
    }
    if has(t, &["selected"]) {
        return selected_clip.and_then(|i| p.clips.get(i).map(|c| format!("Clip {} is selected: {} ({:.1} s).", i + 1, c.name, c.duration())))
            .unwrap_or_else(|| "Nothing is selected on the timeline.".into());
    }
    if has(t, &["clips", "how many"]) {
        let list = p.clips.iter().zip(p.clip_starts()).enumerate().take(8)
            .map(|(i, (c, s))| format!("{}. {} at {} ({:.1} s)", i + 1, c.name, tc(s), c.duration())).collect::<Vec<_>>().join("\n");
        return format!("{} clip{}:\n{list}", p.clips.len(), if p.clips.len() == 1 { "" } else { "s" });
    }
    format!("“{}”: {} clip{}, {} long, {}×{}, {} caption line{}, music: {}.", p.name, p.clips.len(),
        if p.clips.len() == 1 { "" } else { "s" }, tc(dur), p.export_width, p.export_height, p.lyrics.len(),
        if p.lyrics.len() == 1 { "" } else { "s" }, if music.is_empty() { "none".into() } else { music.join(", ") })
}

// ───────────────────────────── Editor side ─────────────────────────────


// ───────────────────────────── Intent ─────────────────────────────

#[derive(Debug, PartialEq)]
pub enum Intent {
    Greeting,
    Project(String),
    Plan(Vec<Step>, f64, String),
    Undo(bool),
    OffTopic,
    /// Open-ended: hand it to the language model.
    Llm,
    Refused(crate::safety::Concern),
}

pub const OFF_TOPIC: &str = "I can help with editing and tools in this app.";

const EDIT_WORDS: &[&str] = &["clip", "video", "caption", "subtitle", "lyric", "music", "audio", "sound", "cut", "trim",
    "edit", "timeline", "scene", "shot", "color", "colour", "style", "font", "text", "fade", "speed", "volume",
    "frame", "export", "render", "transition", "effect", "zoom", "crop", "promo", "intro", "outro", "title", "quote",
    "interview", "footage", "voice", "dialogue", "track", "song", "beat", "overlay", "image", "logo", "filter", "grade", "whisper", "transcribe"];

fn project_question(t: &str) -> bool {
    let asks = t.contains('?') || has(t, &["how long", "how many", "what is", "what's", "whats", "which", "is there", "are there",
        "do i have", "tell me about", "summary", "summarize", "overview", "where is the playhead", "where am i"]);
    asks && has(t, &["my project", "this project", "the project", "my video", "this video", "timeline", "my edit", "this edit",
        "clips", "duration", "length", "resolution", "format", "captions", "lyrics", "music", "song", "audio tracks",
        "playhead", "how long", "frame rate", "fps", "selected"])
}

/// Turns one request into an intent. Pure, so it is unit tested.
pub fn understand(text: &str, project: &Project, playhead: f64) -> Intent {
    let t = text.trim().to_lowercase();
    let w = words(&t);
    if w.is_empty() { return Intent::OffTopic; }
    if let Some(concern) = crate::safety::screen_request(text) { return Intent::Refused(concern); }
    let greeting = ["hi", "hello", "hey", "thanks", "thank", "yo", "bonjour", "salut", "merci"];
    if w.len() <= 3 && w.iter().all(|x| greeting.contains(&x.as_str()) || matches!(x.as_str(), "you" | "céline" | "celine" | "there")) {
        return Intent::Greeting;
    }
    if matches!(t.as_str(), "undo" | "undo that" | "undo it" | "revert" | "revert that") { return Intent::Undo(false); }
    if matches!(t.as_str(), "redo" | "redo that") { return Intent::Undo(true); }
    let question = t.ends_with('?') || has(&t, &["how do i", "how to", "how can i", "what does", "where is", "where do i", "where can i", "what is the", "explain", "help me with", "what can you do", "can you"]);
    if project_question(&t) && !has(&t, &["how do i", "how to", "how can i"]) { return Intent::Project(t); }
    // "can you transcribe the music?" is a request, not a question about abilities.
    if !question || has(&t, &["can you", "could you", "would you", "will you"]) && !has(&t, &["what can you", "how can you"]) {
        if let Some((steps, seconds, summary)) = plan(&t, project, playhead) { return Intent::Plan(steps, seconds, summary); }
    }
    if EDIT_WORDS.iter().any(|k| w.iter().any(|x| x.starts_with(k))) { return Intent::Llm; }
    Intent::OffTopic
}

// ───────────────────────────── Workers ─────────────────────────────

/// What the workers need from the machine they run on.
pub trait Tools {
    /// Whisper on the dialogue (the video's own sound).
    fn dialogue(&mut self, project: &Project) -> Result<Vec<Lyric>, String>;
    /// Whisper on the music: the song, or the first music track.
    fn music(&mut self, project: &Project) -> Result<Vec<Lyric>, String>;
    /// Beat times (seconds in the source file) of the music that plays.
    fn beats(&mut self, project: &Project) -> Result<Vec<f64>, String>;
    /// A short note shown while a long step runs.
    fn working(&mut self, _what: &str) {}
}

/// The draft the workers build up, and what they found along the way.
pub struct Run {
    pub draft: Project,
    pub transcript: Vec<Lyric>,
    pub segments: Vec<Seg>,
    pub seconds: f64,
    quote: Option<usize>,
    picks: Vec<usize>,
}

impl Run {
    pub fn new(project: &Project, seconds: f64) -> Self {
        Run { draft: project.clone(), transcript: Vec::new(), segments: Vec::new(), seconds, quote: None, picks: Vec::new() }
    }
}

fn clips_do(run: &mut Run, target: Option<usize>, change: impl Fn(&mut Clip)) -> Result<String, String> {
    let n = run.draft.clips.len();
    if n == 0 { return Err("there are no clips: import a video first".into()); }
    if let Some(i) = target.filter(|i| *i >= n) { return Err(format!("there is no clip {} (the timeline has {n})", i + 1)); }
    let indices: Vec<usize> = match target { Some(i) => vec![i], None => (0..n).collect() };
    for &i in &indices { change(&mut run.draft.clips[i]); }
    Ok(if indices.len() == 1 { format!("clip {}", indices[0] + 1) } else { format!("all {} clips", indices.len()) })
}

/// Runs one step on the draft. Ok is the line to show ("added 12 captions");
/// Err is why the step couldn't run, in plain words.
pub fn execute(step: &Step, run: &mut Run, playhead: f64, tools: &mut dyn Tools) -> Result<String, String> {
    match step {
        Step::NeedMedia => {
            if run.draft.clips.is_empty() { return Err("there is no footage on the timeline. Import a video first".into()); }
            let n = run.draft.clips.len();
            Ok(format!("found {n} clip{} on the timeline, {}", if n == 1 { "" } else { "s" }, tc(run.draft.video_duration())))
        }
        Step::MusicLyrics => {
            if run.draft.lock_lyrics { return Err("the captions are locked. Unlock the Lyrics track first".into()); }
            if run.draft.song.is_none() && run.draft.audio_tracks.is_empty() { return Err("there is no music on the timeline to transcribe. Add a song first".into()); }
            tools.working("Whisper is listening to your music");
            let lines = tools.music(&run.draft)?;
            if lines.is_empty() { return Err("Whisper didn't hear any words in the music (it may be instrumental)".into()); }
            let n = lines.len();
            run.draft.lyrics = lines.clone();
            run.draft.show_lyrics = true;
            run.transcript = lines;
            Ok(format!("wrote {n} timed lyric line{} from your music with Whisper", if n == 1 { "" } else { "s" }))
        }
        Step::Transcript { .. } => {
            let reuse = !run.draft.lyrics.is_empty() && run.draft.lyrics.iter().map(|l| l.text.split_whitespace().count()).sum::<usize>() >= 6;
            if reuse {
                run.transcript = run.draft.lyrics.clone();
                return Ok(format!("using the existing transcript: {} lines", run.transcript.len()));
            }
            let mut source = run.draft.clone();
            source.song = None; source.audio_tracks.clear(); source.mix_game_audio = true; source.lyrics.clear();
            tools.working("Whisper is transcribing the dialogue");
            run.transcript = tools.dialogue(&source)?;
            if run.transcript.is_empty() { return Err("Whisper didn't hear any speech".into()); }
            Ok(format!("transcribed {} lines of dialogue with Whisper", run.transcript.len()))
        }
        Step::FindQuote => {
            let best = run.transcript.iter().enumerate()
                .filter(|(_, l)| l.end - l.start >= 0.8 && l.end - l.start <= run.seconds.max(4.0))
                .map(|(i, l)| (i, quote_score(l))).max_by(|a, b| a.1.total_cmp(&b.1));
            let (i, score) = best.ok_or("no usable quote in the transcript")?;
            run.quote = Some(i);
            let l = &run.transcript[i];
            Ok(format!("strongest quote: “{}” at {}–{} (score {:.2})", l.text.trim(), tc(l.start), tc(l.end), score))
        }
        Step::PickMoments => {
            let quote = run.quote.unwrap_or(0);
            let pad = 0.25;
            let q = run.transcript.get(quote).ok_or("no quote to build around")?;
            let mut used = (q.end - q.start) + pad;
            let mut ranked: Vec<(usize, f64)> = run.transcript.iter().enumerate().filter(|(i, _)| *i != quote).map(|(i, l)| (i, quote_score(l))).collect();
            ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
            let mut picks = Vec::new();
            for (i, _) in ranked {
                let l = &run.transcript[i];
                let len = l.end - l.start + pad;
                if used + len <= run.seconds + 0.05 { picks.push(i); used += len; }
            }
            picks.sort();
            run.picks = picks;
            Ok(format!("picked {} supporting moment{} ({:.1} s with the quote)", run.picks.len(), if run.picks.len() == 1 { "" } else { "s" }, used.min(run.seconds)))
        }
        Step::AssembleCut => {
            let quote = run.quote.ok_or("no quote to open with")?;
            let line = |l: &Lyric| (l.start - 0.1, l.end + 0.15);
            let mut ranges: Vec<(f64, f64, String)> = Vec::new();
            let (qa, qb) = line(&run.transcript[quote]);
            ranges.push((qa, qb, "opening quote".into()));
            for &i in &run.picks {
                let (a, b) = line(&run.transcript[i]);
                let multi = ranges.len() > 1;
                match ranges.last_mut() {
                    Some(last) if multi && a - last.1 < 0.5 => last.1 = b,
                    _ => ranges.push((a, b, "moment".into())),
                }
            }
            for r in ranges.iter_mut().skip(1) {
                if r.0 < qb && r.1 > qa { if r.0 < qa { r.1 = qa; } else { r.0 = qb; } }
            }
            ranges.retain(|r| r.1 - r.0 > 0.3);
            let before = run.draft.clone();
            let (clips, segs) = assemble(&before, &ranges);
            if clips.is_empty() { return Err("the cut came out empty: the chosen ranges are outside the video".into()); }
            run.draft.clips = clips;
            run.draft.lyrics = remap_lines(&before.lyrics, &segs);
            let n = segs.len();
            run.segments = segs;
            Ok(format!("built a {} cut from {n} takes, opening with the quote", tc(run.draft.video_duration())))
        }
        Step::Reframe { w, h } => {
            run.draft.export_width = *w;
            run.draft.export_height = *h;
            let zoom = run.draft.clips.first().map(|c| {
                let source = c.width.max(1) as f64 / c.height.max(1) as f64;
                let frame = *w as f64 / *h as f64;
                let ratio = if source > frame { source / frame } else { frame / source };
                (ratio * 100.0).clamp(100.0, 400.0).ceil()
            }).unwrap_or(100.0);
            run.draft.video_effects.zoom = zoom;
            Ok(format!("set {w}×{h} with a centered {zoom:.0}% reframe"))
        }
        Step::Format(w, h) => { (run.draft.export_width, run.draft.export_height) = (*w, *h); Ok(format!("set the output to {w}×{h}")) }
        Step::CaptionsFromTranscript { vertical } => {
            if run.draft.lock_lyrics { return Err("the captions are locked. Unlock the Lyrics track first".into()); }
            let lines = if run.segments.is_empty() { run.transcript.clone() } else { remap_lines(&run.transcript, &run.segments) };
            if lines.is_empty() { return Err("there is no dialogue to caption".into()); }
            let mut captions = chunk_lines(&lines);
            for c in &mut captions { c.confidence = None; c.reviewed = true; c.look = None; c.color = None; }
            run.draft.lyrics = captions;
            run.draft.show_lyrics = true;
            if *vertical || run.draft.export_height > run.draft.export_width {
                run.draft.style.size = run.draft.style.size.max(64.0);
                run.draft.style.bold = true;
                run.draft.style.text_position_pct = Some([50.0, 70.0]);
            }
            Ok(format!("wrote {} captions, up to four words each, timed to the dialogue", run.draft.lyrics.len()))
        }
        Step::DuckUnderDialogue => {
            let ranges = if !run.transcript.is_empty() {
                if run.segments.is_empty() { speech_ranges(&run.transcript) } else { speech_ranges(&remap_lines(&run.transcript, &run.segments)) }
            } else { speech_ranges(&run.draft.lyrics) };
            if ranges.is_empty() { return Err("there is no dialogue to duck under".into()); }
            run.draft.ducking.enabled = true;
            run.draft.ducking.level = 0.25;
            run.draft.ducking.ramp = 0.25;
            run.draft.ducking.ranges = ranges;
            run.draft.mix_game_audio = true;
            Ok(format!("lowered the music −12 dB under {} dialogue range{}", run.draft.ducking.merged().len(), if run.draft.ducking.merged().len() == 1 { "" } else { "s" }))
        }
        Step::FitMusic => {
            let length = run.draft.video_duration();
            if let Some(song) = run.draft.song.take() {
                let name = song.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Music".into());
                run.draft.audio_tracks.insert(0, AudioTrack { path: song, name, start: 0.0, source_start: 0.0, length,
                    media_duration: run.draft.song_duration.take(), volume: run.draft.song_volume.min(1.0), fade_out: 1.5, ..AudioTrack::default() });
            }
            for track in &mut run.draft.audio_tracks {
                if track.start >= length { track.muted = true; continue; }
                if track.length <= 0.0 || track.start + track.length > length { track.length = length - track.start; track.fade_out = track.fade_out.max(1.5); }
            }
            if run.draft.audio_tracks.is_empty() { return Ok("no music to fit".into()); }
            Ok(format!("trimmed the music to {} with a 1.5 s fade out", tc(length)))
        }
        Step::Review => {
            let p = &run.draft;
            let mut notes = Vec::new();
            if run.seconds > 0.0 { notes.push(format!("cut runs {} (target {:.0} s)", tc(p.video_duration()), run.seconds)); }
            let short = p.clips.iter().filter(|c| c.duration() < 0.3).count();
            notes.push(if short == 0 { "no flash frames".into() } else { format!("{short} very short clips") });
            let late = p.lyrics.iter().filter(|c| c.end > p.duration() + 0.05).count();
            if late > 0 { notes.push(format!("{late} captions run past the end")); }
            Ok(format!("checked the draft: {}", notes.join(", ")))
        }
        Step::Search(q) => {
            let terms: Vec<String> = words(q).into_iter().filter(|w| w.len() > 2 && !["the", "and", "they", "them", "that", "this", "where", "about"].contains(&w.as_str())).collect();
            let mut hits: Vec<(usize, usize)> = run.transcript.iter().enumerate()
                .map(|(i, l)| (i, terms.iter().filter(|t| l.text.to_lowercase().contains(t.as_str())).count())).filter(|(_, n)| *n > 0).collect();
            hits.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            if hits.is_empty() { return Ok(format!("no spoken match for “{q}”")); }
            let list: Vec<String> = hits.iter().take(5).map(|&(i, _)| { let l = &run.transcript[i]; format!("{} “{}”", tc(l.start), l.text.trim()) }).collect();
            Ok(format!("found {} match{}: {}", hits.len(), if hits.len() == 1 { "" } else { "es" }, list.join("; ")))
        }
        Step::RemoveRange(a, b) => {
            if run.draft.clips.iter().any(|c| c.timeline_start.is_some()) { return Err("can't ripple-cut a layered timeline. Use Cut on the timeline instead".into()); }
            let end = run.draft.video_duration();
            let (a, b) = (a.clamp(0.0, end), b.clamp(0.0, end));
            if b - a < 0.05 { return Err(format!("that range is outside the video (it runs {})", tc(end))); }
            let before = run.draft.clone();
            let (clips, segs) = assemble(&before, &[(0.0, a, "before".into()), (b, end, "after".into())]);
            run.draft.clips = clips;
            run.draft.lyrics = remap_lines(&before.lyrics, &segs);
            run.segments = segs;
            Ok(format!("cut {}–{} ({:.1} s) and closed the gap; captions after it move up", tc(a), tc(b), b - a))
        }
        Step::Filler => {
            let fillers: Vec<(f64, f64)> = run.draft.lyrics.iter().filter(|l| { let w = words(&l.text); !w.is_empty() && w.iter().all(|x| FILLER.contains(&x.as_str())) }).map(|l| (l.start, l.end)).collect();
            if fillers.is_empty() { return Ok("no filler-only captions found. Generate captions in Word mode first for finer cleanup".into()); }
            let end = run.draft.video_duration();
            let mut keep = Vec::new();
            let mut t = 0.0;
            for &(a, b) in &fillers { if a > t { keep.push((t, a, "keep".to_owned())); } t = t.max(b); }
            if end > t { keep.push((t, end, "keep".into())); }
            let before = run.draft.clone();
            let (clips, segs) = assemble(&before, &keep);
            run.draft.clips = clips;
            run.draft.lyrics = remap_lines(&before.lyrics, &segs);
            Ok(format!("removed {} filler moments", fillers.len()))
        }
        Step::Split(at) => {
            if !run.draft.split_at(*at) { return Err(format!("can't split at {}: no clip there, or too close to an edge", tc(*at))); }
            Ok(format!("split at {}", tc(*at)))
        }
        Step::Speed(target, value) => { let v = *value; let s = clips_do(run, *target, |c| c.speed = v)?; Ok(format!("set speed {value}× on {s}")) }
        Step::Mute(target, on) => { let on = *on; let s = clips_do(run, *target, |c| c.muted = on)?; Ok(format!("{} the sound of {s}", if on { "muted" } else { "unmuted" })) }
        Step::Fades(target, fin, fout) => {
            let (fin, fout) = (*fin, *fout);
            let s = clips_do(run, *target, |c| { let len = c.duration() / 2.0; if fin >= 0.0 { c.fade_in = fin.min(len); } if fout >= 0.0 { c.fade_out = fout.min(len); } })?;
            Ok(format!("added fades on {s}"))
        }
        Step::DeleteClip(i) => {
            if *i >= run.draft.clips.len() { return Err(format!("there is no clip {} (the timeline has {})", i + 1, run.draft.clips.len())); }
            let name = run.draft.clips.remove(*i).name;
            Ok(format!("deleted clip {} ({name})", i + 1))
        }
        Step::Grade { saturation, contrast, brightness } => {
            let fx = &mut run.draft.video_effects;
            if let Some(v) = saturation { fx.saturation = v.clamp(0.0, 300.0); }
            if let Some(v) = contrast { fx.contrast = v.clamp(50.0, 200.0); }
            if let Some(v) = brightness { fx.brightness = (fx.brightness + v).clamp(-50.0, 50.0); }
            Ok(format!("set saturation {:.0}%, contrast {:.0}%, brightness {:+.0}", fx.saturation, fx.contrast, fx.brightness))
        }
        Step::CaptionStyle(change) => {
            if run.draft.lock_lyrics { return Err("the captions are locked".into()); }
            if run.draft.lyrics.is_empty() { return Err("there are no captions to restyle yet. Ask me to add captions first".into()); }
            let s = &mut run.draft.style;
            let mut parts = Vec::new();
            if let Some(k) = change.scale { s.size = (s.size * k).clamp(12.0, 200.0); parts.push(format!("size {:.0} px", s.size)); }
            if let Some(v) = change.bold { s.bold = v; parts.push(if v { "bold".into() } else { "regular weight".into() }); }
            if let Some(v) = change.italic { s.italic = v; parts.push(if v { "italic".into() } else { "upright".into() }); }
            if let Some(v) = change.uppercase { s.uppercase = v; parts.push(if v { "uppercase".into() } else { "sentence case".into() }); }
            if let Some(c) = &change.color { s.text_color = c.clone(); parts.push(format!("color {c}")); for l in &mut run.draft.lyrics { l.color = None; } }
            Ok(format!("captions: {}", parts.join(", ")))
        }
        Step::MusicVolume(v) => {
            if run.draft.song.is_none() && run.draft.audio_tracks.is_empty() { return Err("there is no music in the project".into()); }
            run.draft.song_volume = *v;
            for t in &mut run.draft.audio_tracks { t.volume = *v; }
            Ok(format!("music volume {:.0}%", v * 100.0))
        }
        Step::CloseGaps => {
            let gaps = run.draft.video_gaps();
            if gaps.is_empty() { return Ok("no video gaps to close".into()); }
            run.draft.close_gaps(&gaps, false);
            Ok(format!("closed {} gap{}", gaps.len(), if gaps.len() == 1 { "" } else { "s" }))
        }
        Step::Seek(t) => Ok(format!("the playhead goes to {}", tc(*t))),
        Step::NeedBeats => {
            let have = crate::beats::timeline_beats(&run.draft).len();
            if have > 0 { return Ok(format!("found {have} beats on the timeline")); }
            let path = crate::beats::Source::active(&run.draft, None).map(|s| s.path.to_owned()).ok_or("there is no music to find beats in. Add a song first")?;
            tools.working("finding the beats in your music");
            let times = tools.beats(&run.draft)?;
            if times.is_empty() { return Err("I couldn't find a beat in that music".into()); }
            let n = times.len();
            run.draft.detected_beats.insert(path, times);
            Ok(format!("detected {n} beats in your music"))
        }
        Step::Look(name) => { run.draft.video_effects.apply_look(name); Ok(format!("applied the {name} look (the grade sliders stay editable)")) }
        Step::Isolate(hex) => {
            run.draft.video_effects.apply_look("Color pop");
            run.draft.video_effects.isolate_color = (*hex).into();
            Ok("kept one colour and grayed the rest".into())
        }
        Step::NeonEdges { color, rainbow, pulse } => {
            let beats = crate::beats::timeline_beats(&run.draft);
            let fx = &mut run.draft.video_effects;
            fx.edge_outline = true;
            if let Some(hex) = color { fx.neon_color = (*hex).into(); }
            if *rainbow { fx.neon_rainbow = true; }
            if *pulse && !beats.is_empty() { fx.neon_pulse = fx.neon_pulse.max(60.0); }
            Ok("added neon edges: wide, medium and core glow".into())
        }
        Step::Impact(name, on_beats) => {
            let beats = crate::beats::timeline_beats(&run.draft);
            let n = crate::effects::add_impacts(&mut run.draft, name, playhead, *on_beats, &beats);
            if n == 0 { return Err("nothing to place the impact on: move the playhead onto the video".into()); }
            Ok(format!("added {n} {} from {}", name.to_lowercase(), tc(playhead)))
        }
        Step::VelocityRamp(at) => {
            if !crate::slow::velocity_ramp(&mut run.draft, *at) { return Err("can't ramp here: there is no video at that time".into()); }
            Ok(format!("added a velocity ramp at {}: fast in, slow motion, fast out", tc(*at)))
        }
        Step::BeatCut(kind) => {
            let n = match kind { 3 => crate::beats::snap_cuts_to_beats(&mut run.draft), k => crate::beats::cut_on_beats(&mut run.draft, *k as usize, 0.0) };
            if n == 0 { return Ok("the cuts already sit on the beat".into()); }
            Ok(format!("made {n} cut{} on the beat", if n == 1 { "" } else { "s" }))
        }
        Step::TextFx(name) => {
            if run.draft.lyrics.is_empty() && *name != "Clear effects" { return Err("there are no captions to style yet. Ask me to add captions first".into()); }
            run.draft.style.apply_text_fx(name);
            Ok(format!("applied the {} effect to all captions", name.to_lowercase()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_music() -> Project {
        let mut p = Project::default();
        p.song = Some("song.mp3".into());
        p.clips.push(clip(10.0));
        p
    }

    fn clip(seconds: f64) -> Clip {
        Clip { path: "a.mp4".into(), name: "a.mp4".into(), source_start: 0.0, source_end: seconds, media_duration: Some(seconds), chroma_key: None, fps: 30.0, width: 1920, height: 1080, has_audio: true,
            timeline_start: None, track: 0, uid: 1, timeline_color: None, fade_in: 0.0, fade_out: 0.0, speed: 1.0, muted: false }
    }

    fn line(start: f64, end: f64, text: &str) -> Lyric {
        Lyric { start, end, text: text.into(), confidence: None, reviewed: false, color: None, keyframes: vec![], look: None, look_overrides: Default::default() }
    }

    #[test]
    fn music_lyrics_requests_run_whisper_instead_of_inventing_words() {
        let p = with_music();
        for ask in ["can u generate lyrics from the timeline music", "can u transcribe the music audio", "use the whisper engine", "get the lyrics from my song"] {
            match understand(ask, &p, 0.0) {
                Intent::Plan(steps, _, _) => assert_eq!(steps, vec![Step::MusicLyrics], "{ask}"),
                other => panic!("{ask}: {other:?}"),
            }
        }
        // Original songwriting still goes to the model.
        assert_eq!(understand("write original lyrics about the sea", &p, 0.0), Intent::Llm);
    }

    #[test]
    fn everyday_edits_plan_real_steps() {
        let p = with_music();
        assert!(matches!(understand("add captions to the video", &p, 0.0), Intent::Plan(..)));
        assert!(matches!(understand("cut on the beat", &p, 0.0), Intent::Plan(..)));
        assert!(matches!(understand("make it black and white", &p, 0.0), Intent::Plan(..)));
        assert!(matches!(understand("make the music quieter", &p, 0.0), Intent::Plan(..)));
    }

    struct Fake;
    impl Tools for Fake {
        fn dialogue(&mut self, _: &Project) -> Result<Vec<Lyric>, String> { Ok(vec![]) }
        fn music(&mut self, _: &Project) -> Result<Vec<Lyric>, String> {
            Ok(vec![line(1.0, 2.0, "hello world"), line(2.5, 4.0, "second line")])
        }
        fn beats(&mut self, _: &Project) -> Result<Vec<f64>, String> { Ok((1..20).map(|i| i as f64 * 0.5).collect()) }
    }

    #[test]
    fn music_lyrics_land_in_the_draft() {
        let p = with_music();
        let mut run = Run::new(&p, 0.0);
        let line = execute(&Step::MusicLyrics, &mut run, 0.0, &mut Fake).unwrap();
        assert!(line.contains("2 timed lyric lines"), "{line}");
        assert_eq!(run.draft.lyrics.len(), 2);
    }

    #[test]
    fn beat_cuts_detect_beats_first() {
        let p = with_music();
        let mut run = Run::new(&p, 0.0);
        execute(&Step::NeedBeats, &mut run, 0.0, &mut Fake).unwrap();
        assert!(!run.draft.detected_beats.is_empty());
        execute(&Step::BeatCut(1), &mut run, 0.0, &mut Fake).unwrap();
        assert!(run.draft.clips.len() > 1);
    }
}

#[cfg(test)]
mod request_tests {
    use super::*;

    fn project() -> Project {
        let mut p = Project::default();
        p.song = Some("song.mp3".into());
        p.song_duration = Some(60.0);
        p.clips.push(Clip { path: "a.mp4".into(), name: "a.mp4".into(), source_start: 0.0, source_end: 20.0, media_duration: Some(20.0), chroma_key: None, fps: 30.0, width: 1920, height: 1080, has_audio: true,
            timeline_start: None, track: 0, uid: 1, timeline_color: None, fade_in: 0.0, fade_out: 0.0, speed: 1.0, muted: false });
        p.lyrics.push(Lyric { start: 1.0, end: 3.0, text: "line".into(), confidence: None, reviewed: false, color: None, keyframes: vec![], look: None, look_overrides: Default::default() });
        p
    }

    struct Quiet;
    impl Tools for Quiet {
        fn dialogue(&mut self, _: &Project) -> Result<Vec<Lyric>, String> { Err("no whisper".into()) }
        fn music(&mut self, _: &Project) -> Result<Vec<Lyric>, String> { Err("no whisper".into()) }
        fn beats(&mut self, _: &Project) -> Result<Vec<f64>, String> { Ok((1..40).map(|i| i as f64 * 0.5).collect()) }
    }

    /// Runs a whole request the way Studio does and returns the lines and the draft.
    fn run(ask: &str) -> (Vec<String>, Project, Option<String>) {
        let p = project();
        let Intent::Plan(steps, seconds, _) = understand(ask, &p, 5.0) else { panic!("{ask} wasn't planned") };
        let mut run = Run::new(&p, seconds);
        let mut lines = Vec::new();
        let mut err = None;
        for step in &steps {
            match execute(step, &mut run, 5.0, &mut Quiet) { Ok(l) => lines.push(l), Err(e) => { err = Some(e); break; } }
        }
        (lines, run.draft, err)
    }

    #[test]
    fn cut_to_the_beat() {
        let (lines, draft, err) = run("cut to the beat");
        assert!(err.is_none(), "{err:?}");
        assert!(draft.clips.len() > 5, "{lines:?}");
    }
    #[test]
    fn change_the_look() {
        let (_, draft, err) = run("give it a teal and orange look");
        assert!(err.is_none());
        assert!(draft.video_effects.temperature != 0.0 || draft.video_effects.split_tone > 0.0 || draft.video_effects.saturation != 100.0);
        let (_, draft, _) = run("make it black and white");
        assert_eq!(draft.video_effects.saturation, 0.0);
    }
    #[test]
    fn restyle_captions_and_volume() {
        let (_, draft, err) = run("make the captions bold and bigger");
        assert!(err.is_none() && draft.style.bold);
        let (_, draft, err) = run("make the music quieter");
        assert!(err.is_none() && draft.song_volume < 1.0);
    }
    #[test]
    fn clip_edits() {
        let (_, draft, _) = run("speed up all clips 1.5x");
        assert_eq!(draft.clips[0].speed, 1.5);
        let (_, draft, _) = run("split at the playhead");
        assert_eq!(draft.clips.len(), 2);
        let (_, draft, _) = run("add a camera shake");
        assert_eq!(draft.adjustments.len(), 1);
    }
    #[test]
    fn missing_whisper_is_said_plainly() {
        let (_, _, err) = run("transcribe the music");
        assert_eq!(err.as_deref(), Some("no whisper"));
    }
}
