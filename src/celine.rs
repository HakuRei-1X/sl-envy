//! Céline, the built-in editing assistant.
//!
//! She answers questions about the app and the open project, explains tools,
//! opens the exact control when a feature needs hands-on input, and carries
//! out edits through a small swarm of workers (footage search, timeline,
//! captions & graphics, audio, review). Workers never touch the live project:
//! they work on a draft and *propose* changes. Approving a proposal writes the
//! changed parts into the project through `modified()`, so every approval is
//! one normal undo step and stays editable on the timeline.

use crate::{model::{AudioTrack, Clip, Lyric, Project}, workspace_ui, Inspector, NativeEditor,
    BORDER, HEADER, PANEL, SEAM, TEXT, TEXT_DIM, accent, accent_ink};
use eframe::egui::{self, Color32, RichText};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

pub const NAME: &str = "Céline";
pub const OFF_TOPIC: &str = "I can help with editing and tools in this app.";

// ───────────────────────────── Inventory ─────────────────────────────

/// Direct editor actions. Each one calls the same method the menus,
/// buttons and shortcuts call, so validation and enable rules match.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Cmd {
    NewProject, OpenProject, ImportLegacy, Save, SaveAs, ImportMedia, ImportAudio, AddSong, ImportImages,
    ImportLyrics, ExportSrt, Deliver, Autosaves, Medal, Undo, Redo, Split, SelectAllLyrics, Preferences,
    SearchActions, ToggleInspector, ToggleMediaPool, FocusViewer, Fullscreen, LitePreview, AmbientMotion,
    ReduceMotion, PlayPause, GoStart, GoEnd, Back1, Forward1, PrevFrame, NextFrame, Page(Inspector),
    FitTimeline, ToggleSnap, ToggleFollow, Tracks, JoinClip, CloseGaps, AddCinemaBars, Track(u8),
    Shortcuts, ExportNow,
}

/// How Céline reaches a feature.
#[derive(Clone, Copy)]
pub(crate) enum How {
    /// Runs the action directly.
    Run(Cmd),
    /// Needs hands-on input: opens the page and points at the control.
    Open(Inspector, &'static str),
    /// A setting in the Preferences window: section, then row.
    Prefs(&'static str, &'static str),
    /// Done by asking Céline in words (an edit she plans and proposes).
    Ask(&'static str),
}

pub(crate) struct Feature {
    pub name: &'static str,
    pub area: &'static str,
    /// Extra words people use for it.
    pub words: &'static str,
    pub help: &'static str,
    pub how: How,
}

const fn f(name: &'static str, area: &'static str, words: &'static str, help: &'static str, how: How) -> Feature {
    Feature { name, area, words, help, how }
}

use Cmd as C;
use How::{Ask, Open, Prefs, Run};
use Inspector as I;

/// Every tool, menu action, setting and workflow in the editor. The coverage
/// test checks this list against the menus, the command palette and the
/// inspector so nothing is left out of Céline's reach.
pub(crate) const FEATURES: &[Feature] = &[
    // File
    f("New project", "File", "start over blank fresh", "Clears the timeline and starts an empty project. Your autosaves stay available.", Run(C::NewProject)),
    f("Open project", "File", "load native json open file", "Opens a native Sl-Envy project (.json).", Run(C::OpenProject)),
    f("Import original .lyricsproj", "File", "legacy lyricsproj old project", "Converts a project from the original app. The original file is not modified.", Run(C::ImportLegacy)),
    f("Save project", "File", "save ctrl s", "Saves the project (Ctrl+S).", Run(C::Save)),
    f("Save as", "File", "save copy native json", "Saves the project under a new name.", Run(C::SaveAs)),
    f("Import media", "File", "import video footage add video open video clip", "Adds video files to the Media Pool and the timeline. You can also drag files onto the editor.", Run(C::ImportMedia)),
    f("Add audio", "File", "import sound music audio track add music", "Adds music or sound effects as audio tracks.", Run(C::ImportAudio)),
    f("Add main song", "File", "song main song replacement track", "Sets the main song that plays under the edit.", Run(C::AddSong)),
    f("Add image", "File", "image picture logo overlay png", "Adds an image overlay. Position and keyframe it on the Look page under Overlays.", Run(C::ImportImages)),
    f("Import lyrics (.srt)", "File", "srt subtitles import captions file", "Loads captions from an .srt file.", Run(C::ImportLyrics)),
    f("Save lyrics (.srt)", "File", "export srt subtitles captions file", "Writes the captions to an .srt file.", Run(C::ExportSrt)),
    f("Autosaves", "File", "recover recovery autosave crash backup", "Lists autosaved drafts you can reopen.", Run(C::Autosaves)),
    f("Medal clips", "File", "medal game recordings library clips browse", "Browses your Medal game recordings and imports a clip.", Run(C::Medal)),
    // Edit
    f("Undo", "Edit", "undo ctrl z revert back", "Restores the previous state (Ctrl+Z). Céline's approved edits undo the same way.", Run(C::Undo)),
    f("Redo", "Edit", "redo ctrl y", "Reapplies the last undone change (Ctrl+Y).", Run(C::Redo)),
    f("Split at playhead", "Edit", "split cut blade razor s", "Cuts the clip under the playhead in two (S).", Run(C::Split)),
    f("Select all lyrics", "Edit", "select all captions lines ctrl a", "Selects every caption line on the Lyrics page (Ctrl+A).", Run(C::SelectAllLyrics)),
    f("Preferences", "Edit", "settings options preferences ctrl comma", "Opens Preferences (Ctrl+,).", Run(C::Preferences)),
    f("Search actions", "Edit", "command palette ctrl k quick command", "Opens the action search (Ctrl+K).", Run(C::SearchActions)),
    // View
    f("Inspector", "View", "inspector side panel show hide", "Shows or hides the Inspector on the right.", Run(C::ToggleInspector)),
    f("Media pool", "View", "media pool bin thumbnails", "Shows or hides the Media Pool on the Edit page.", Run(C::ToggleMediaPool)),
    f("Focus viewer", "View", "focus preview distraction free alt p", "Gives the viewer the whole window (Alt+P).", Run(C::FocusViewer)),
    f("Fullscreen", "View", "fullscreen f11", "Toggles fullscreen (F11).", Run(C::Fullscreen)),
    f("Lite preview", "View", "lite preview faster slow pc", "Lower-cost preview for slower PCs. Export quality is not affected.", Run(C::LitePreview)),
    f("Ambient animation", "View", "ambient animation background", "Turns the ambient background animation on or off.", Run(C::AmbientMotion)),
    f("Reduce interface motion", "View", "reduce motion animations", "Turns interface animations off.", Run(C::ReduceMotion)),
    // Playback
    f("Play / pause", "Playback", "play pause space start stop playback", "Plays or pauses the timeline (Space).", Run(C::PlayPause)),
    f("Go to start", "Playback", "start beginning home", "Moves the playhead to the start (Home).", Run(C::GoStart)),
    f("Go to end", "Playback", "end finish", "Moves the playhead to the end (End).", Run(C::GoEnd)),
    f("Back 1 second", "Playback", "back rewind second", "Steps back one second (Shift+Left).", Run(C::Back1)),
    f("Forward 1 second", "Playback", "forward second skip", "Steps forward one second (Shift+Right).", Run(C::Forward1)),
    f("Previous frame", "Playback", "previous frame comma step", "Steps back one frame (,).", Run(C::PrevFrame)),
    f("Next frame", "Playback", "next frame period step", "Steps forward one frame (.).", Run(C::NextFrame)),
    // Workspace pages
    f("Media page", "Workspace", "media page project", "Project files, media and the Medal library.", Run(C::Page(I::Media))),
    f("Edit page", "Workspace", "edit page cut", "Viewer, Media Pool, Inspector and timeline for cutting.", Run(C::Page(I::Edit))),
    f("Audio page", "Workspace", "audio page mixer mix", "Music, sound tracks, volumes and ducking.", Run(C::Page(I::Audio))),
    f("Lyrics page", "Workspace", "lyrics page captions subtitles", "Generate, review and time captions.", Run(C::Page(I::Lyrics))),
    f("Look page", "Workspace", "look page style motion", "Caption style, motion, video effects and overlays.", Run(C::Page(I::Style))),
    f("Deliver page", "Workspace", "deliver page export render", "Export settings and the render queue.", Run(C::Page(I::Export))),
    // Timeline
    f("Fit timeline", "Timeline", "fit zoom whole timeline", "Zooms the timeline to show the whole edit.", Run(C::FitTimeline)),
    f("Zoom", "Timeline", "zoom timeline in out", "Use the Zoom slider in the timeline toolbar, or + / - / 0.", Open(I::Edit, "Zoom")),
    f("Snap", "Timeline", "snap snapping magnet", "Snaps clips and captions to edit points.", Run(C::ToggleSnap)),
    f("Follow playhead", "Timeline", "follow scroll playhead", "Keeps the playhead in view while playing.", Run(C::ToggleFollow)),
    f("Tracks", "Timeline", "tracks dialog layers lanes", "Opens the Tracks dialog to arrange video layers.", Run(C::Tracks)),
    f("Join next clip", "Timeline", "join merge clips heal", "Rejoins a split pair at the playhead.", Run(C::JoinClip)),
    f("Close video gaps", "Timeline", "gaps close ripple", "Closes empty gaps between video clips.", Ask("close gaps")),
    f("Cinematic bars", "Timeline", "letterbox cinematic bars black bars", "Adds animated letterbox bars. Edit them on the Look page under Overlays.", Run(C::AddCinemaBars)),
    f("Beats", "Timeline", "beats beat markers rhythm detect", "Detects beats in the music and shows markers on the timeline.", Open(I::Edit, "Beats")),
    f("Track size", "Timeline", "track height lane size", "Changes the video and audio lane heights.", Prefs("Timeline", "Video track height")),
    f("Show video track", "Tracks", "hide video track eye", "Shows or hides the video track.", Run(C::Track(0))),
    f("Mute video audio", "Tracks", "mute video sound game audio", "Mutes the sound of the video clips.", Run(C::Track(1))),
    f("Show audio track", "Tracks", "hide music track", "Shows or hides music and sound tracks.", Run(C::Track(2))),
    f("Mute music", "Tracks", "mute music audio tracks", "Mutes music and sound tracks.", Run(C::Track(3))),
    f("Show lyrics track", "Tracks", "hide captions track", "Shows or hides captions.", Run(C::Track(4))),
    f("Lock lyrics", "Tracks", "lock unlock captions", "Locks captions so they can't be edited by accident.", Run(C::Track(5))),
    f("Show overlays", "Tracks", "images overlays hide", "Shows or hides image overlays.", Run(C::Track(6))),
    f("Show adjustments", "Tracks", "adjustment layers hide", "Shows or hides timed adjustment layers.", Run(C::Track(7))),
    // Viewer
    f("Jump to timecode", "Viewer", "jump go to time timecode", "Click the timecode under the viewer and type a time. Or ask me: \"go to 1:23\".", Open(I::Edit, "Timeline Viewer")),
    f("Preview volume", "Viewer", "preview volume loudness", "Preview menu under the viewer: preview volume and scale.", Open(I::Edit, "Timeline Viewer")),
    f("Reset caption position", "Viewer", "reset caption position drag text", "Preview menu under the viewer resets dragged captions.", Open(I::Edit, "Timeline Viewer")),
    // Inspector · Edit (clip)
    f("Clip position", "Clip", "custom timeline position place layer track", "Places a clip freely on any video track.", Open(I::Edit, "Position")),
    f("Clip speed", "Clip", "speed slow fast clip speed", "Changes clip speed from 0.25× to 2×. Ask me: \"speed up clip 2 to 1.5×\".", Open(I::Edit, "Speed")),
    f("Clip fades", "Clip", "fade in fade out clip", "Fades a clip in or out. Ask me: \"fade in all clips 0.5 s\".", Open(I::Edit, "Fade")),
    f("Source range", "Clip", "in out trim source range", "Trims the clip's source in and out points.", Open(I::Edit, "Source range")),
    f("Timed speed", "Clip", "speed ramp timed speed ramping", "Speed ramps over a time range.", Open(I::Edit, "Timed speed")),
    f("Local slow motion", "Clip", "slow motion slowmo interpolation", "Slow motion over a range with frame blending.", Open(I::Edit, "Local slow motion")),
    f("Delete clip", "Clip", "delete remove clip", "Removes the selected clip. Ask me: \"delete clip 3\".", Ask("delete clip")),
    // Audio
    f("Track volume", "Audio", "volume loudness music volume level", "Sets the selected track's volume. Ask me: \"music to 40%\".", Open(I::Audio, "Music ducking")),
    f("Music ducking", "Audio", "duck ducking lower music under dialogue voice", "Lowers music automatically under dialogue. Ask me: \"lower the music under dialogue\".", Open(I::Audio, "Music ducking")),
    f("Project audio mix", "Audio", "mix gameplay audio stop at last item", "Mixing gameplay or interview sound with music, and where the edit ends.", Open(I::Audio, "Project audio mix")),
    // Lyrics
    f("Generate captions", "Lyrics", "transcribe generate captions subtitles whisper speech to text auto captions", "Transcribes speech with Whisper on this PC. Ask me: \"add captions\".", Open(I::Lyrics, "Generate from audio")),
    f("Correct lyric timing", "Lyrics", "timing sync offset shift captions", "Shifts or stretches caption timing.", Open(I::Lyrics, "Correct lyric timing")),
    f("Shading & foreground", "Lyrics", "behind subject depth shading", "Places captions behind the subject using the chroma key.", Open(I::Lyrics, "Shading & foreground")),
    f("Review lyrics", "Lyrics", "review confidence check captions", "Filter lines that need review on the Lyrics page.", Open(I::Lyrics, "Generate from audio")),
    // Look
    f("Caption style presets", "Look", "presets caption style templates", "One-click caption looks.", Open(I::Style, "Presets")),
    f("Font size", "Look", "font size caption size bigger smaller", "Caption size. Ask me: \"make captions bigger\".", Open(I::Style, "Font size")),
    f("Caption position & fade", "Look", "caption position fade placement", "Where captions sit and how they fade.", Open(I::Style, "Position & fade")),
    f("Caption background", "Look", "caption background card panel box", "Caption cards and panels.", Open(I::Style, "Background")),
    f("Outline", "Look", "outline stroke caption border", "Caption outline width and color.", Open(I::Style, "Outline width")),
    f("Shadow", "Look", "shadow drop shadow", "Caption shadow size.", Open(I::Style, "Shadow size")),
    f("Timed lyrics", "Look", "timed lyric looks per line", "Per-line looks over time.", Open(I::Style, "Timed lyrics")),
    f("Customize this line", "Look", "single line style override", "Styles one selected line differently.", Open(I::Style, "Customize this line")),
    f("Lyric motion", "Look", "animation keyframes motion caption animation", "Caption animation and keyframes.", Open(I::Animate, "Project lyric animation")),
    f("Color grade", "Look", "saturation contrast brightness grade color black and white", "Grade sliders on the Video tab. Ask me: \"black and white\" or \"more contrast\".", Open(I::VideoFx, "Saturation")),
    f("Film effects", "Look", "vignette grain sharpen film", "Vignette, grain, sharpen, RGB split.", Open(I::VideoFx, "Vignette")),
    f("Frame zoom & rotation", "Look", "zoom reframe crop rotate flip", "Zooms, rotates or flips the frame. Ask me: \"reframe for vertical\".", Open(I::VideoFx, "Zoom")),
    f("Stylize effects", "Look", "posterize pixelate shake flicker duotone", "Stylized looks: posterize, pixelate, shake.", Open(I::VideoFx, "Posterize")),
    f("Timed adjustments", "Look", "adjustment layer timed effect", "Effects for part of the timeline.", Open(I::VideoFx, "Timed adjustments")),
    f("Motion blur", "Look", "motion blur shutter", "Shared-renderer motion blur.", Open(I::VideoFx, "Motion blur")),
    f("Chroma key", "Look", "green screen chroma key keyer remove background", "Removes a green or blue screen. Pick the key color, then refine with Choke and Feather.", Open(I::VideoFx, "Chroma Key")),
    f("Image overlays", "Look", "overlay image logo keyframes", "Position, size, fade and keyframes for images.", Open(I::Image, "Image keyframes")),
    f("Cinematic bars settings", "Look", "letterbox bars settings", "Bar height and enter/exit animation.", Open(I::Image, "Cinematic bars")),
    // Deliver
    f("Export video", "Deliver", "export render mp4 deliver save video", "Choose a preset and file on the Deliver page, then Export. I'll open it for you.", Open(I::Export, "Output")),
    f("Export presets", "Deliver", "portrait 9:16 square 1:1 4:5 720p 1080p preset", "Output sizes on the Deliver page. Ask me: \"make it vertical\".", Open(I::Export, "Output")),
    f("Hardware encoder", "Deliver", "nvidia nvenc gpu encoder", "Uses the GPU encoder when available.", Prefs("Saving & export", "Encoder")),
    f("Render queue", "Deliver", "queue render jobs cancel retry", "Queued, running and finished exports.", Open(I::Export, "Output")),
    // Preferences
    f("Interface scale", "Preferences", "ui scale size zoom interface", "Makes the whole interface bigger or smaller.", Prefs("Interface", "Interface scale")),
    f("Accent colour", "Preferences", "accent color colour theme highlight", "The highlight color.", Prefs("Interface", "Accent colour")),
    f("Open on page", "Preferences", "start page startup page", "The page the app opens on.", Prefs("Interface", "Open on page")),
    f("Preview audio", "Preferences", "start muted preview audio", "Starts with preview audio muted.", Prefs("Playback", "Preview audio")),
    f("Arrow-key step", "Preferences", "arrow key step seek", "How far the arrow keys move the playhead.", Prefs("Playback", "Arrow-key step")),
    f("Default Whisper model", "Preferences", "whisper model transcription model", "Model used for captions.", Prefs("Lyrics", "Default model")),
    f("Caption language", "Preferences", "language transcription language", "Language for captions, or auto.", Prefs("Lyrics", "Language")),
    f("Caption length", "Preferences", "caption length impact word line", "Impact phrases, single words or full lines.", Prefs("Lyrics", "Caption length")),
    f("Autosave interval", "Preferences", "autosave interval minutes", "How often drafts autosave.", Prefs("Saving & export", "Autosave every")),
    f("AI model for Céline", "Preferences", "ai model own ai ollama gguf server api", "Which AI Céline uses for open-ended requests: built-in, your own model file, or your own server.", Prefs("AI assistant", "Envy uses")),
    // Edit-style research effects
    f("Grade looks", "Look", "look grade 4k contrast purple neon teal orange red black color pop isolation", "One-click grades: 4K contrast, Purple neon, Teal & orange, Red & black, Color pop. Ask me: \"give it a teal and orange look\".", Open(I::VideoFx, "Looks")),
    f("Neon edges", "Look", "neon edges outline glow edges trace", "Traces edges and makes them glow (wide, medium and core), with rainbow and beat pulse options.", Open(I::VideoFx, "Neon edges")),
    f("Impacts", "Look", "impact flash zoom punch shake hit", "Impact hit, flash, zoom punch and shake at the playhead or on every beat. Ask me: \"add a zoom punch on the beat\".", Open(I::VideoFx, "Impacts")),
    f("Velocity ramp", "Clip", "velocity speed ramp fast slow", "Fast in, slow motion on the hit, fast out. Ask me: \"velocity ramp at 0:12\".", Open(I::Edit, "Velocity ramp at playhead")),
    f("Beat-synced cuts", "Timeline", "beat sync cut on the beat snap cuts", "Cuts on every beat or every 2 beats, or snaps existing cuts to the beat. Ask me: \"cut to the beat\".", Open(I::Edit, "Beats")),
    f("Text effects", "Look", "text effects karaoke glitch chrome gradient typewriter word pop blur in neon text 3d video in text scanlines wave", "Stackable text effects with presets and sliders. Ask me: \"make the captions karaoke\" or \"glitch the text\".", Open(I::Style, "Text effects")),
    // Céline workflows
    f("Make a promo", "Céline", "promo highlight teaser trailer reel short clip vertical promo", "Ask: \"Make a 30-second vertical promo from this interview. Open with the strongest quote, add captions, and lower the music under dialogue.\"", Ask("promo")),
    f("Find a spoken moment", "Céline", "find search where say said mention talk", "Ask: \"find where they talk about the launch\". I search the transcript and jump there.", Ask("find")),
    f("Remove a range", "Céline", "cut remove range trim section ripple delete", "Ask: \"cut 00:08.2–00:11.4\". The timeline closes up and captions follow.", Ask("cut range")),
    f("Remove filler words", "Céline", "filler um uh ums", "Ask: \"remove filler words\".", Ask("filler")),
    f("Vertical format", "Céline", "vertical portrait 9:16 tiktok reels shorts square landscape", "Ask: \"make it vertical\". I set 1080×1920 and reframe the shot.", Ask("vertical")),
    f("Keyboard shortcuts", "Help", "shortcuts keys hotkeys keyboard", "Lists every key command (?).", Run(C::Shortcuts)),
];

// ───────────────────────────── Swarm model ─────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Worker { Celine, Footage, Timeline, Captions, Audio, Review }

impl Worker {
    const ALL: [Worker; 5] = [Worker::Footage, Worker::Timeline, Worker::Captions, Worker::Audio, Worker::Review];
    fn name(self) -> &'static str {
        match self {
            Worker::Celine => NAME, Worker::Footage => "Footage worker", Worker::Timeline => "Timeline worker",
            Worker::Captions => "Captions & graphics worker", Worker::Audio => "Audio worker", Worker::Review => "Review worker",
        }
    }
    fn short(self) -> &'static str {
        match self {
            Worker::Celine => NAME, Worker::Footage => "Footage", Worker::Timeline => "Timeline",
            Worker::Captions => "Captions", Worker::Audio => "Audio", Worker::Review => "Review",
        }
    }
    fn color(self) -> Color32 {
        match self {
            Worker::Celine => accent_ink(),
            Worker::Footage => Color32::from_rgb(120, 170, 255),
            Worker::Timeline => Color32::from_rgb(110, 155, 255),
            Worker::Captions => Color32::from_rgb(224, 176, 74),
            Worker::Audio => Color32::from_rgb(79, 209, 165),
            Worker::Review => Color32::from_rgb(190, 160, 255),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum State { Running, Done, Proposed, Applied, Rejected, Failed, Skipped, Stale, Undone }

impl State {
    fn label(self) -> &'static str {
        match self {
            State::Running => "Working", State::Done => "Done", State::Proposed => "Proposed", State::Applied => "Applied",
            State::Rejected => "Rejected", State::Failed => "Failed", State::Skipped => "Skipped", State::Stale => "Out of date",
            State::Undone => "Undone",
        }
    }
    fn color(self) -> Color32 {
        match self {
            State::Running => Color32::from_rgb(120, 170, 255),
            State::Done | State::Applied => Color32::from_rgb(110, 205, 150),
            State::Proposed => accent_ink(),
            State::Failed | State::Stale => Color32::from_rgb(240, 120, 110),
            State::Rejected | State::Skipped | State::Undone => TEXT_DIM,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Target { None, Time(f64), Range(f64, f64), Clip(usize), Lyric(usize), Control(Inspector, &'static str), Prefs(&'static str, &'static str) }

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Part { Clips, Lyrics, Style, Format, Effects, Ducking, Audio }

const PARTS: [Part; 7] = [Part::Clips, Part::Lyrics, Part::Style, Part::Format, Part::Effects, Part::Ducking, Part::Audio];

#[derive(Serialize, Deserialize)]
struct AudioPart {
    song: Option<std::path::PathBuf>,
    song_duration: Option<f64>,
    song_volume: f32,
    audio_tracks: Vec<AudioTrack>,
    mix_game_audio: bool,
    end_at_audio: bool,
}

/// A part of the project as bytes. Timeline colors are left out: the editor
/// reassigns them on every change, and they are not an edit.
fn read_part(p: &Project, part: Part) -> Vec<u8> {
    let uncolored_clips = || p.clips.iter().cloned().map(|mut c| { c.timeline_color = None; c }).collect::<Vec<_>>();
    let uncolored_tracks = || p.audio_tracks.iter().cloned().map(|mut a| { a.timeline_color = None; a }).collect::<Vec<_>>();
    match part {
        Part::Clips => serde_json::to_vec(&uncolored_clips()),
        Part::Lyrics => serde_json::to_vec(&p.lyrics),
        Part::Style => serde_json::to_vec(&p.style),
        Part::Format => serde_json::to_vec(&(p.export_width, p.export_height)),
        Part::Effects => serde_json::to_vec(&p.video_effects),
        Part::Ducking => serde_json::to_vec(&p.ducking),
        Part::Audio => serde_json::to_vec(&AudioPart { song: p.song.clone(), song_duration: p.song_duration,
            song_volume: p.song_volume, audio_tracks: uncolored_tracks(), mix_game_audio: p.mix_game_audio,
            end_at_audio: p.end_at_audio }),
    }.unwrap_or_default()
}

fn write_part(p: &mut Project, part: Part, bytes: &[u8]) -> Result<(), String> {
    let bad = |e: serde_json::Error| e.to_string();
    match part {
        Part::Clips => p.clips = serde_json::from_slice(bytes).map_err(bad)?,
        Part::Lyrics => p.lyrics = serde_json::from_slice(bytes).map_err(bad)?,
        Part::Style => p.style = serde_json::from_slice(bytes).map_err(bad)?,
        Part::Format => (p.export_width, p.export_height) = serde_json::from_slice(bytes).map_err(bad)?,
        Part::Effects => p.video_effects = serde_json::from_slice(bytes).map_err(bad)?,
        Part::Ducking => p.ducking = serde_json::from_slice(bytes).map_err(bad)?,
        Part::Audio => {
            let a: AudioPart = serde_json::from_slice(bytes).map_err(bad)?;
            p.song = a.song; p.song_duration = a.song_duration; p.song_volume = a.song_volume;
            p.audio_tracks = a.audio_tracks; p.mix_game_audio = a.mix_game_audio; p.end_at_audio = a.end_at_audio;
        }
    }
    Ok(())
}

/// Paths (JSON pointers) where `a` and `b` differ. Arrays of different
/// length count as one change at the array.
fn diff_paths(a: &serde_json::Value, b: &serde_json::Value, path: String, out: &mut Vec<String>) {
    use serde_json::Value;
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            for key in x.keys().chain(y.keys().filter(|k| !x.contains_key(*k))) {
                diff_paths(x.get(key).unwrap_or(&Value::Null), y.get(key).unwrap_or(&Value::Null), format!("{path}/{key}"), out);
            }
        }
        (Value::Array(x), Value::Array(y)) if x.len() == y.len() => {
            for (i, (p, q)) in x.iter().zip(y).enumerate() { diff_paths(p, q, format!("{path}/{i}"), out); }
        }
        _ => if a != b { out.push(path); },
    }
}

/// True when every value the proposal changed still holds its new value in
/// `live`. Values the editor fills in later (probed durations, colors) and
/// unrelated edits do not count.
fn still_applied(before: &[u8], after: &[u8], live: &[u8]) -> Result<(), String> {
    let parse = |b: &[u8]| serde_json::from_slice::<serde_json::Value>(b).unwrap_or(serde_json::Value::Null);
    let (before, after, live) = (parse(before), parse(after), parse(live));
    let mut paths = Vec::new();
    diff_paths(&before, &after, String::new(), &mut paths);
    match paths.iter().find(|p| after.pointer(p) != live.pointer(p)) {
        Some(p) => Err(p.clone()),
        None => Ok(()),
    }
}

pub(crate) struct Proposal {
    pub id: usize,
    run: u64,
    pub worker: Worker,
    pub title: String,
    changes: Vec<(Part, Vec<u8>, Vec<u8>)>,
    deps: Vec<usize>,
    pub state: State,
    preview_at: f64,
    target: Target,
}

pub(crate) struct Entry {
    id: u64,
    run: u64,
    pub worker: Worker,
    pub text: String,
    detail: String,
    pub state: State,
    target: Target,
    proposal: Option<usize>,
    preview_at: Option<f64>,
    started: Instant,
}

struct Msg { mine: bool, text: String, actions: Vec<(String, usize)> }

/// One timeline piece of a cut: original timeline range and its new start.
#[derive(Clone, Debug)]
struct Seg { a: f64, b: f64, at: f64, label: String }

#[derive(Clone, Debug, PartialEq)]
enum Step {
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
struct StyleChange { scale: Option<f32>, bold: Option<bool>, italic: Option<bool>, uppercase: Option<bool>, color: Option<String> }

struct Job {
    id: u64,
    steps: VecDeque<Step>,
    draft: Project,
    current: Option<(u64, Step)>,
    next_at: Instant,
    waiting: bool,
    waiting_beats: bool,
    transcript: Vec<Lyric>,
    quote: Option<usize>,
    picks: Vec<usize>,
    segments: Vec<Seg>,
    seconds: f64,
    cut_proposal: Option<usize>,
    failed: bool,
}

pub(crate) struct LlmDraft { pub title: String, pub lines: Vec<String>, pub project: Project }

#[derive(Default)]
pub(crate) struct Celine {
    pub open: bool,
    pub input: String,
    pub focus_bar: bool,
    messages: Vec<Msg>,
    pub entries: Vec<Entry>,
    pub proposals: Vec<Proposal>,
    run: Option<Job>,
    queue: VecDeque<(String, Vec<Step>, f64)>,
    next_entry: u64,
    runs: u64,
    filter: Option<Worker>,
    inspect: Option<u64>,
    player: Option<crate::player::VideoPlayer>,
    preview: Option<(u64, egui::TextureHandle)>,
    preview_entry: Option<u64>,
    last_check: Option<Instant>,
    generation: u64,
    llm: Option<(u64, std::sync::mpsc::Receiver<Result<(String, Vec<LlmDraft>), String>>)>,
    last_request: String,
    applied_order: Vec<usize>,
}

// ───────────────────────────── Text helpers ─────────────────────────────

pub(crate) fn tc(t: f64) -> String {
    let t = t.max(0.0);
    let m = (t / 60.0).floor();
    format!("{:02}:{:04.1}", m as u32, t - m * 60.0)
}

fn words(text: &str) -> Vec<String> {
    text.to_lowercase().split(|c: char| !(c.is_alphanumeric() || c == ':' || c == '.' || c == '%' || c == '×' || c == '\''))
        .filter(|w| !w.is_empty()).map(|w| w.trim_matches('.').to_owned()).filter(|w| !w.is_empty()).collect()
}

fn has(text: &str, any: &[&str]) -> bool { any.iter().any(|k| text.contains(k)) }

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

// ───────────────────────────── Quote scoring ─────────────────────────────

const STRONG: &[&str] = &["never", "always", "best", "worst", "love", "hate", "believe", "changed", "change", "everything",
    "nothing", "truth", "real", "biggest", "first", "only", "must", "need", "dream", "fear", "proud", "important",
    "secret", "honestly", "matters", "matter", "life", "world", "future", "because", "why", "every", "impossible",
    "incredible", "amazing", "will", "can't", "won't", "together", "power", "free", "win", "built", "started", "anyone"];
const FILLER: &[&str] = &["um", "uh", "erm", "hmm", "uhm", "ah", "er", "mm", "like", "you know", "so", "okay"];

/// How quotable a transcript line is, 0..~1.6.
pub(crate) fn quote_score(line: &Lyric) -> f64 {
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

/// Rebuilds the sequence from original-timeline ranges, in the given order.
/// Returns the new clips and the segment map (original range → new start).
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

// ───────────────────────────── Planning ─────────────────────────────

#[derive(Debug, PartialEq)]
pub(crate) enum Intent {
    Greeting,
    Project(String),
    Feature(usize, bool),
    Plan(Vec<Step>, f64, String),
    Undo(bool),
    OffTopic,
    Llm,
    /// Refused by the safety gate before any model sees it.
    Refused(sl_envy_engine::safety::Concern),
}

const EDIT_WORDS: &[&str] = &["clip", "video", "caption", "subtitle", "lyric", "music", "audio", "sound", "cut", "trim",
    "edit", "timeline", "scene", "shot", "color", "colour", "style", "font", "text", "fade", "speed", "volume",
    "frame", "export", "render", "transition", "effect", "zoom", "crop", "promo", "intro", "outro", "title", "quote",
    "interview", "footage", "voice", "dialogue", "track", "song", "beat", "overlay", "image", "logo", "filter", "grade"];

fn project_question(t: &str) -> bool {
    let asks = t.contains('?') || has(t, &["how long", "how many", "what is", "what's", "whats", "which", "is there", "are there",
        "do i have", "tell me about", "summary", "summarize", "overview", "where is the playhead", "where am i"]);
    asks && has(t, &["my project", "this project", "the project", "my video", "this video", "timeline", "my edit", "this edit",
        "clips", "duration", "length", "resolution", "format", "captions", "lyrics", "music", "song", "audio tracks",
        "playhead", "how long", "frame rate", "fps", "selected"])
}

/// Turns one request into an intent. Pure, so it is unit tested.
pub(crate) fn understand(text: &str, project: &Project, playhead: f64) -> Intent {
    let t = text.trim().to_lowercase();
    let w = words(&t);
    if w.is_empty() { return Intent::OffTopic; }
    if let Some(concern) = sl_envy_engine::safety::screen_request(text) { return Intent::Refused(concern); }
    let greeting = ["hi", "hello", "hey", "thanks", "thank", "yo", "bonjour", "salut", "merci"];
    if w.len() <= 3 && w.iter().all(|x| greeting.contains(&x.as_str()) || matches!(x.as_str(), "you" | "céline" | "celine" | "there")) {
        return Intent::Greeting;
    }
    if matches!(t.as_str(), "undo" | "undo that" | "undo it" | "revert" | "revert that") { return Intent::Undo(false); }
    if matches!(t.as_str(), "redo" | "redo that") { return Intent::Undo(true); }
    let question = t.ends_with('?') || has(&t, &["how do i", "how to", "how can i", "what does", "where is", "where do i", "where can i", "what is the", "explain", "help me with", "what can you do", "can you"]);
    if project_question(&t) && !has(&t, &["how do i", "how to", "how can i"]) { return Intent::Project(t); }
    if !question || has(&t, &["can you make", "can you add", "can you cut", "can you lower", "can you remove", "can you trim"]) {
        if let Some((steps, seconds, summary)) = plan(&t, project, playhead) { return Intent::Plan(steps, seconds, summary); }
    }
    if has(&t, &["what can you do", "help", "what are you"]) && w.len() <= 6 { return Intent::Feature(usize::MAX, true); }
    if let Some((index, score)) = best_feature(&t) {
        if score >= 2 || (score >= 1 && w.len() <= 4) {
            return Intent::Feature(index, question);
        }
    }
    if EDIT_WORDS.iter().any(|k| w.iter().any(|x| x.starts_with(k))) { return Intent::Llm; }
    Intent::OffTopic
}

fn best_feature(t: &str) -> Option<(usize, usize)> {
    let w = words(t);
    let stop = ["the", "a", "an", "to", "my", "in", "on", "of", "and", "how", "do", "i", "is", "it", "what", "where",
        "can", "you", "me", "this", "that", "for", "with", "use", "does", "open", "show", "turn", "set", "please"];
    FEATURES.iter().enumerate().map(|(i, feature)| {
        let name = feature.name.to_lowercase();
        let mut score = 0;
        if t.contains(&name) { score += 3; }
        let vocab: Vec<String> = words(&format!("{} {}", name, feature.words));
        for word in w.iter().filter(|x| !stop.contains(&x.as_str()) && x.len() > 1) {
            if vocab.iter().any(|v| v == word || (word.len() > 4 && v.starts_with(word.as_str()))) { score += 1; }
        }
        (i, score)
    }).filter(|(_, s)| *s > 0).max_by_key(|(i, s)| (*s, usize::MAX - i))
}

/// The edit planner: maps a command to worker steps. Returns None when the
/// request is not an edit it understands.
fn plan(t: &str, project: &Project, playhead: f64) -> Option<(Vec<Step>, f64, String)> {
    let mut steps = Vec::new();
    let ts = times(t);
    let count = project.clips.len();
    let vertical = has(t, &["vertical", "portrait", "9:16", "tiktok", "reels", "shorts", "story"]);
    let square = has(t, &["square", "1:1"]);
    let landscape = has(t, &["landscape", "16:9", "horizontal", "widescreen"]);
    let wants_captions = has(t, &["caption", "subtitle", "transcribe"]);
    let wants_duck = has(t, &["music", "song", "background"]) && has(t, &["under dialogue", "under the dialogue", "under voice", "under the voice", "under speech", "under the speech", "duck", "under talking", "while they talk", "when they talk", "under the interview"]);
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

// ───────────────────────────── Project answers ─────────────────────────────

fn answer_project(t: &str, p: &Project, playhead: f64, selected_clip: Option<usize>) -> String {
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

impl NativeEditor {
    fn celine_say(&mut self, text: impl Into<String>, actions: Vec<(String, usize)>) {
        self.celine.messages.push(Msg { mine: false, text: text.into(), actions });
        if self.celine.messages.len() > 40 { self.celine.messages.drain(..2); }
    }

    fn celine_log(&mut self, run: u64, worker: Worker, text: impl Into<String>, state: State, target: Target) -> u64 {
        let c = &mut self.celine;
        c.next_entry += 1;
        c.entries.push(Entry { id: c.next_entry, run, worker, text: text.into(), detail: String::new(), state, target,
            proposal: None, preview_at: None, started: Instant::now() });
        if c.entries.len() > 400 { c.entries.drain(..50); }
        c.next_entry
    }

    fn entry_mut(&mut self, id: u64) -> Option<&mut Entry> { self.celine.entries.iter_mut().find(|e| e.id == id) }

    /// Entry point for the command bar.
    pub(crate) fn celine_submit(&mut self, ctx: &egui::Context, text: String) {
        let text = text.trim().to_owned();
        if text.is_empty() { return; }
        self.celine.open = true;
        self.celine.messages.push(Msg { mine: true, text: text.clone(), actions: Vec::new() });
        self.celine.last_request = text.clone();
        match understand(&text, &self.project, self.playhead) {
            Intent::Greeting => self.celine_say(format!("Hi, I'm {NAME}. Ask me about any tool or your project, or tell me an edit. I'll show each step here before anything changes."), vec![]),
            Intent::Undo(redo) => {
                if if redo { self.history.can_redo() } else { self.history.can_undo() } {
                    self.undo(ctx, redo);
                    self.celine_say(if redo { "Redone." } else { "Undone. Use Redo (Ctrl+Y) to bring it back." }, vec![]);
                } else { self.celine_say(if redo { "There's nothing to redo." } else { "There's nothing to undo." }, vec![]); }
            }
            Intent::Project(q) => {
                let answer = answer_project(&q, &self.project, self.playhead, self.selected_clip);
                self.celine_say(answer, vec![]);
            }
            Intent::Feature(index, question) => {
                if index == usize::MAX {
                    let areas: Vec<&str> = { let mut a: Vec<&str> = FEATURES.iter().map(|f| f.area).collect(); a.dedup(); a };
                    self.celine_say(format!("I can reach all {} tools in the app ({}), answer questions about your project, and carry out edits with my workers: footage search, timeline, captions & graphics, audio and review. Try “make a 30-second vertical promo with captions”.", FEATURES.len(), areas.join(", ")), vec![]);
                } else {
                    self.celine_feature(ctx, index, question);
                }
            }
            Intent::Plan(steps, seconds, summary) => {
                self.celine_say(format!("On it: {summary}. Watch the workers below. Nothing changes until you approve."), vec![]);
                self.celine.queue.push_back((summary, steps, seconds));
            }
            Intent::Llm => self.celine_llm(ctx, text),
            Intent::OffTopic => self.celine_say(OFF_TOPIC, vec![]),
            Intent::Refused(concern) => self.celine_say(concern.message(), vec![]),
        }
        ctx.request_repaint();
    }

    fn celine_feature(&mut self, ctx: &egui::Context, index: usize, question: bool) {
        let feature = &FEATURES[index];
        let (name, help, how) = (feature.name, feature.help, feature.how);
        match how {
            Run(cmd) if !question => {
                let note = self.celine_run(ctx, cmd);
                self.celine_say(note.unwrap_or_else(|| format!("{name}: done.")), vec![]);
            }
            Run(_) => self.celine_say(format!("{name}. {help}"), vec![(format!("Do it: {name}"), index)]),
            Open(page, control) => {
                self.celine_open(ctx, page, control);
                self.celine_say(format!("{name}. {help} I've opened it and highlighted “{control}”."), vec![(format!("Show me again"), index)]);
            }
            Prefs(section, row) => {
                self.prefs_window.open_at(section);
                workspace_ui::set_spotlight(ctx, row);
                self.celine_say(format!("{name}. {help} It's in Preferences > {section}, highlighted."), vec![]);
            }
            Ask(_) => self.celine_say(format!("{name}. {help}"), vec![]),
        }
    }

    /// Runs a direct action through the same editor method the UI uses.
    /// Returns a note when the action could not run or needs the user.
    fn celine_run(&mut self, ctx: &egui::Context, cmd: Cmd) -> Option<String> {
        let loaded = self.project.full_duration() > 0.0;
        match cmd {
            C::NewProject => self.new_project(ctx),
            C::OpenProject => { self.open_project(ctx); return Some("Pick the project file in the dialog.".into()); }
            C::ImportLegacy => { self.import_legacy_project(ctx); return Some("Pick the .lyricsproj file in the dialog.".into()); }
            C::Save => self.save_project(),
            C::SaveAs => self.save_project_as(),
            C::ImportMedia => { self.open_primary_video(ctx); return Some("Choose the video files in the dialog.".into()); }
            C::ImportAudio => { self.import_audio_tracks(ctx); return Some("Choose the music or sound files in the dialog.".into()); }
            C::AddSong => { self.import_song(ctx); return Some("Choose the song in the dialog.".into()); }
            C::ImportImages => { self.import_images(ctx); return Some("Choose the images in the dialog.".into()); }
            C::ImportLyrics => {
                if self.project.lock_lyrics { return Some("Captions are locked. Unlock the Lyrics track first.".into()); }
                self.import_lyrics(ctx);
            }
            C::ExportSrt => {
                if self.project.lyrics.is_empty() { return Some("There are no captions to save yet.".into()); }
                self.export_srt();
            }
            C::Deliver | C::ExportNow => { self.celine_open(ctx, Inspector::Export, "Output"); return Some("Deliver is open. Pick a preset, then Export / Add to queue and choose where to save.".into()); }
            C::Autosaves => self.recoveries.open(ctx),
            C::Medal => { self.open_inspector(Inspector::Media); self.library.open = true; }
            C::Undo => { if !self.history.can_undo() { return Some("There's nothing to undo.".into()); } self.undo(ctx, false); }
            C::Redo => { if !self.history.can_redo() { return Some("There's nothing to redo.".into()); } self.undo(ctx, true); }
            C::Split => { if !loaded { return Some("Add a video first.".into()); } self.split_at_playhead(ctx); }
            C::SelectAllLyrics => { self.lyric_filter = 0; self.select_visible_lyrics(); self.open_inspector(Inspector::Lyrics); }
            C::Preferences => self.prefs_window.open = true,
            C::SearchActions => { self.action_query.clear(); self.action_index = 0; self.show_actions = true; }
            C::ToggleInspector => { self.focus_preview = false; self.show_inspector = !self.show_inspector; }
            C::ToggleMediaPool => { let v = self.edit_media_bin_visible(ctx); self.edit_media_bin = Some(!v); self.open_inspector(Inspector::Edit); }
            C::FocusViewer => self.focus_preview = !self.focus_preview,
            C::Fullscreen => self.set_fullscreen(ctx, !self.fullscreen, false),
            C::LitePreview => { self.lite_mode = !self.lite_mode; self.modified(ctx); }
            C::AmbientMotion => self.ambient_motion = !self.ambient_motion,
            C::ReduceMotion => self.reduce_motion = !self.reduce_motion,
            C::PlayPause => { if !loaded { return Some("Add a video first.".into()); } self.toggle_playback(ctx); }
            C::GoStart => self.seek(ctx, 0.0),
            C::GoEnd => self.seek(ctx, self.project.duration()),
            C::Back1 => self.seek(ctx, self.playhead - 1.0),
            C::Forward1 => self.seek(ctx, self.playhead + 1.0),
            C::PrevFrame => { self.pause(); self.seek(ctx, (self.playhead - 1.0 / self.project.fps.max(1.0)).max(0.0)); }
            C::NextFrame => { self.pause(); self.seek(ctx, self.playhead + 1.0 / self.project.fps.max(1.0)); }
            C::Page(page) => self.open_inspector(page),
            C::FitTimeline => self.timeline_view.fit(),
            C::ToggleSnap => { self.timeline_view.snap = !self.timeline_view.snap; return Some(format!("Snap is {}.", if self.timeline_view.snap { "on" } else { "off" })); }
            C::ToggleFollow => { self.timeline_view.follow = !self.timeline_view.follow; return Some(format!("Follow playhead is {}.", if self.timeline_view.follow { "on" } else { "off" })); }
            C::Tracks => {
                let settings = crate::track_dialog::Settings::current(&self.project, self.video_lane_height);
                self.track_dialog.open(settings, self.import_generation);
            }
            C::JoinClip => {
                let joined = self.project.clip_at(self.playhead).is_some_and(|(i, _)| self.project.join_next_clip(i));
                if !joined { return Some("Place the playhead on the first half of a split pair, then ask again.".into()); }
                self.modified(ctx);
            }
            C::CloseGaps => {
                let gaps = self.project.video_gaps();
                if gaps.is_empty() { return Some("There are no video gaps to close.".into()); }
                self.project.close_gaps(&gaps, false); self.modified(ctx);
            }
            C::AddCinemaBars => self.add_cinema(ctx),
            C::Track(n) => {
                let p = &mut self.project;
                let (name, value) = match n {
                    0 => { p.show_video = !p.show_video; ("Video track", p.show_video) }
                    1 => { p.mute_video = !p.mute_video; ("Video audio muted", p.mute_video) }
                    2 => { p.show_audio = !p.show_audio; ("Audio track", p.show_audio) }
                    3 => { p.mute_audio = !p.mute_audio; ("Music muted", p.mute_audio) }
                    4 => { p.show_lyrics = !p.show_lyrics; ("Lyrics track", p.show_lyrics) }
                    5 => { p.lock_lyrics = !p.lock_lyrics; ("Lyrics locked", p.lock_lyrics) }
                    6 => { p.show_images = !p.show_images; ("Overlays", p.show_images) }
                    _ => { p.show_adjustments = !p.show_adjustments; ("Adjustments", p.show_adjustments) }
                };
                self.modified(ctx);
                return Some(format!("{name}: {}.", if value { "on" } else { "off" }));
            }
            C::Shortcuts => self.show_keys = true,
        }
        None
    }

    /// Opens the page that holds a control and points at it.
    fn celine_open(&mut self, ctx: &egui::Context, page: Inspector, control: &'static str) {
        self.focus_preview = false;
        self.show_inspector = true;
        self.open_inspector(page);
        if page == Inspector::Edit && self.selected_clip.is_none() && !self.project.clips.is_empty() && control != "Timeline Viewer" && control != "Zoom" && control != "Beats" {
            self.selected_clip = Some(0);
        }
        if page == Inspector::VideoFx && control == "Chroma Key" {
            ctx.data_mut(|d| d.insert_temp(egui::Id::new("open_subject_mask"), true));
        }
        workspace_ui::set_spotlight(ctx, control);
    }

    fn celine_jump(&mut self, ctx: &egui::Context, target: &Target) {
        match *target {
            Target::None => {}
            Target::Time(t) | Target::Range(t, _) => { self.pause(); self.seek(ctx, t); }
            Target::Clip(i) if i < self.project.clips.len() => {
                self.selected_clip = Some(i);
                self.open_inspector(Inspector::Edit);
                let start = self.project.clip_starts().nth(i).unwrap_or(0.0);
                self.pause(); self.seek(ctx, start);
            }
            Target::Lyric(i) if i < self.project.lyrics.len() => {
                self.lyric_selection.single(i);
                self.lyric_scroll_to = Some(i);
                self.open_inspector(Inspector::Lyrics);
                let start = self.project.lyrics[i].start;
                self.pause(); self.seek(ctx, start);
            }
            Target::Control(page, control) => self.celine_open(ctx, page, control),
            Target::Prefs(section, row) => { self.prefs_window.open_at(section); workspace_ui::set_spotlight(ctx, row); }
            _ => {}
        }
    }

    fn celine_llm(&mut self, ctx: &egui::Context, text: String) {
        if self.celine.llm.is_some() { self.celine_say("I'm still working on the previous request.", vec![]); return; }
        self.celine.runs += 1;
        let run = self.celine.runs;
        self.celine_log(run, Worker::Celine, format!("Interpreting “{}” with the AI model", text.chars().take(60).collect::<String>()), State::Running, Target::None);
        let project = self.project.clone();
        let playhead = self.playhead;
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx2 = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(crate::assistant::draft_projects(&text, &project, playhead));
            ctx2.request_repaint();
        });
        self.celine.llm = Some((run, rx));
    }

    fn poll_llm(&mut self) {
        let Some((run, rx)) = &self.celine.llm else { return };
        let run = *run;
        let Ok(result) = rx.try_recv() else { return };
        self.celine.llm = None;
        if let Some(entry) = self.celine.entries.iter_mut().rev().find(|e| e.run == run && e.state == State::Running) { entry.state = State::Done; }
        match result {
            Ok((reply, drafts)) if drafts.is_empty() => {
                let reply = if reply.trim().is_empty() { OFF_TOPIC.to_owned() } else { reply };
                self.celine_say(reply, vec![]);
            }
            Ok((reply, drafts)) => {
                if !reply.trim().is_empty() { self.celine_say(reply, vec![]); }
                for draft in drafts {
                    let base = self.project.clone();
                    let id = self.celine_propose(run, Worker::Timeline, &draft.title, &base, &draft.project, vec![], 0.0, Target::None);
                    let lines = draft.lines.join(" · ");
                    match id {
                        Some(id) => { let e = self.celine_log(run, Worker::Timeline, format!("proposed “{}”: {lines}", draft.title), State::Proposed, Target::None); self.link(e, id, Some(self.playhead)); }
                        None => { self.celine_log(run, Worker::Timeline, format!("“{}” would not change anything", draft.title), State::Skipped, Target::None); }
                    }
                }
            }
            Err(error) => {
                let e = self.celine_log(run, Worker::Celine, "The AI model could not plan this edit", State::Failed, Target::None);
                if let Some(entry) = self.entry_mut(e) { entry.detail = error; }
                self.celine_say(format!("I couldn't plan that one. Try naming the tool, a time (00:12.5) or a clip number. {OFF_TOPIC}"), vec![]);
            }
        }
    }

    fn link(&mut self, entry: u64, proposal: usize, preview_at: Option<f64>) {
        if let Some(e) = self.entry_mut(entry) { e.proposal = Some(proposal); e.preview_at = preview_at; }
    }

    /// Records the difference between `before` and `after` as one proposal.
    #[allow(clippy::too_many_arguments)]
    fn celine_propose(&mut self, run: u64, worker: Worker, title: &str, before: &Project, after: &Project,
        deps: Vec<usize>, preview_at: f64, target: Target) -> Option<usize> {
        let changes: Vec<_> = PARTS.iter().filter_map(|&part| {
            let (a, b) = (read_part(before, part), read_part(after, part));
            (a != b).then_some((part, a, b))
        }).collect();
        if changes.is_empty() { return None; }
        let id = self.celine.proposals.len();
        self.celine.proposals.push(Proposal { id, run, worker, title: title.to_owned(), changes, deps, state: State::Proposed, preview_at, target });
        Some(id)
    }

    /// Applies a proposal, its pending dependencies first. Each applied
    /// proposal is one undo step.
    pub(crate) fn celine_approve(&mut self, ctx: &egui::Context, id: usize) {
        let mut chain = Vec::new();
        fn collect(all: &[Proposal], id: usize, chain: &mut Vec<usize>) {
            for &d in &all[id].deps { if all[d].state == State::Proposed { collect(all, d, chain); } }
            if !chain.contains(&id) { chain.push(id); }
        }
        if id >= self.celine.proposals.len() { return; }
        collect(&self.celine.proposals, id, &mut chain);
        for pid in chain {
            let p = &self.celine.proposals[pid];
            if p.state != State::Proposed { continue; }
            let (run, worker, title, target) = (p.run, p.worker, p.title.clone(), p.target.clone());
            let bad = p.deps.iter().copied().find(|&d| matches!(self.celine.proposals[d].state, State::Rejected | State::Stale | State::Failed));
            let stale = p.changes.iter().any(|(part, before, _)| read_part(&self.project, *part) != *before);
            if let Some(bad) = bad {
                let reason = format!("needs “{}”, which was not applied", self.celine.proposals[bad].title);
                self.celine.proposals[pid].state = State::Stale;
                let e = self.celine_log(run, worker, format!("could not apply “{title}”: {reason}"), State::Stale, Target::None);
                self.link(e, pid, None);
                continue;
            }
            if stale {
                self.celine.proposals[pid].state = State::Stale;
                let e = self.celine_log(run, worker, format!("“{title}” is out of date: the project changed since it was proposed. Ask again for a fresh plan."), State::Stale, Target::None);
                self.link(e, pid, None);
                continue;
            }
            let mut next = self.project.clone();
            let mut error = None;
            for (part, _, after) in &self.celine.proposals[pid].changes {
                if let Err(e) = write_part(&mut next, *part, after) { error = Some(e); break; }
            }
            if let Some(error) = error {
                self.celine.proposals[pid].state = State::Failed;
                let e = self.celine_log(run, worker, format!("failed to apply “{title}”"), State::Failed, Target::None);
                if let Some(entry) = self.entry_mut(e) { entry.detail = error; }
                continue;
            }
            self.project = next;
            if self.selected_clip.is_some_and(|i| i >= self.project.clips.len()) { self.selected_clip = None; }
            self.lyric_selection.clear();
            self.playhead = self.playhead.min(self.project.duration());
            self.modified(ctx);
            self.celine.proposals[pid].state = State::Applied;
            self.celine.applied_order.retain(|x| *x != pid);
            self.celine.applied_order.push(pid);
            self.celine_log(run, worker, format!("applied “{title}” (Undo restores it)"), State::Applied, target);
        }
        self.celine.last_check = Some(Instant::now());
    }

    pub(crate) fn celine_reject(&mut self, id: usize) {
        let Some(p) = self.celine.proposals.get_mut(id) else { return };
        if p.state != State::Proposed { return; }
        p.state = State::Rejected;
        let (run, worker, title) = (p.run, p.worker, p.title.clone());
        self.celine_log(run, worker, format!("“{title}” rejected"), State::Rejected, Target::None);
        // Anything that builds on it can no longer apply.
        let dependents: Vec<usize> = self.celine.proposals.iter().filter(|q| q.state == State::Proposed && q.deps.contains(&id)).map(|q| q.id).collect();
        for d in dependents { self.celine_reject_dependent(d, &title); }
    }

    fn celine_reject_dependent(&mut self, id: usize, cause: &str) {
        let p = &mut self.celine.proposals[id];
        p.state = State::Stale;
        let (run, worker, title) = (p.run, p.worker, p.title.clone());
        self.celine_log(run, worker, format!("“{title}” skipped: it builds on “{cause}”"), State::Skipped, Target::None);
        let dependents: Vec<usize> = self.celine.proposals.iter().filter(|q| q.state == State::Proposed && q.deps.contains(&id)).map(|q| q.id).collect();
        for d in dependents { self.celine_reject_dependent(d, &title); }
    }

    /// Renders a preview frame of the project with this proposal (and the
    /// pending ones it needs) applied, without touching the project.
    fn celine_preview(&mut self, ctx: &egui::Context, entry: u64, proposal: Option<usize>, at: f64) {
        let mut project = self.project.clone();
        if let Some(id) = proposal {
            let mut chain = Vec::new();
            fn collect(all: &[Proposal], id: usize, chain: &mut Vec<usize>) {
                for &d in &all[id].deps { if all[d].state == State::Proposed { collect(all, d, chain); } }
                if !chain.contains(&id) { chain.push(id); }
            }
            collect(&self.celine.proposals, id, &mut chain);
            for pid in chain {
                if !matches!(self.celine.proposals[pid].state, State::Proposed) && pid != id { continue; }
                for (part, _, after) in &self.celine.proposals[pid].changes { let _ = write_part(&mut project, *part, after); }
            }
        }
        if project.duration() <= 0.0 { return; }
        let at = at.clamp(0.0, (project.duration() - 0.05).max(0.0));
        let size = if project.export_height > project.export_width { [216, 384] } else { [384, 216] };
        let player = self.celine.player.get_or_insert_with(crate::player::VideoPlayer::new);
        player.request_sized(ctx.clone(), project, at, false, true, Some(size));
        self.celine.preview_entry = Some(entry);
        self.celine.preview = None;
    }

    // ── Execution ──

    /// Advances the active plan one step at a time so each worker's real
    /// operation shows up as it happens.
    pub(crate) fn celine_tick(&mut self, ctx: &egui::Context) {
        // Test hook: submit a scripted request once media is loaded.
        static SCRIPTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !self.project.clips.is_empty() {
            if let Ok(request) = std::env::var("SL_ENVY_CELINE") {
                if !SCRIPTED.swap(true, std::sync::atomic::Ordering::Relaxed) { self.celine_submit(ctx, request); }
            }
        }
        if self.celine.generation != self.import_generation {
            self.celine.generation = self.import_generation;
            if let Some(run) = self.celine.run.take() {
                self.celine_log(run.id, Worker::Celine, "Stopped: a different project was opened", State::Skipped, Target::None);
            }
            for p in &mut self.celine.proposals { if p.state == State::Proposed { p.state = State::Stale; } }
        }
        self.poll_llm();
        if let Some(frame) = self.celine.player.as_ref().and_then(|p| p.latest()) {
            if let Some(entry) = self.celine.preview_entry {
                self.celine.preview = Some((entry, ctx.load_texture("celine-preview", (*frame.image).clone(), egui::TextureOptions::LINEAR)));
            }
        }
        self.celine_check_undo();
        if self.celine.run.is_none() {
            if let Some((summary, steps, seconds)) = self.celine.queue.pop_front() {
                self.celine.runs += 1;
                let id = self.celine.runs;
                self.celine_log(id, Worker::Celine, format!("Plan: {summary} ({} steps)", steps.len()), State::Done, Target::None);
                self.celine.run = Some(Job { id, steps: steps.into(), draft: self.project.clone(), current: None, next_at: Instant::now(),
                    waiting: false, waiting_beats: false, transcript: Vec::new(), quote: None, picks: Vec::new(), segments: Vec::new(), seconds,
                    cut_proposal: None, failed: false });
            } else { return; }
        }
        let mut run = self.celine.run.take().unwrap();
        if run.waiting_beats {
            if self.beat_markers.busy() {
                ctx.request_repaint_after(Duration::from_millis(200));
                self.celine.run = Some(run);
                return;
            }
            run.waiting_beats = false;
            run.draft.detected_beats = self.project.detected_beats.clone();
            let (entry, _) = run.current.take().unwrap();
            let n = crate::beats::timeline_beats(&run.draft).len();
            if n == 0 {
                self.fail(entry, "found no steady beat", "Beat detection found no steady rhythm in this music.");
                run.steps.retain(|s| !matches!(s, Step::BeatCut(_)));
                for s in run.steps.iter_mut() { if let Step::Impact(_, b) = s { *b = false; } }
            } else {
                self.finish(entry, State::Done, format!("found {n} beats in the music"), Target::None);
            }
            run.next_at = Instant::now() + Duration::from_millis(220);
        }
        if run.waiting {
            if let Some(lines) = self.lyrics_tool.take_ready(self.import_generation) {
                run.waiting = false;
                let (entry, _) = run.current.clone().unwrap();
                run.transcript = lines;
                let n = run.transcript.len();
                let span = run.transcript.last().map(|l| l.end).unwrap_or(0.0);
                if let Some(e) = self.entry_mut(entry) {
                    e.state = State::Done;
                    e.text = format!("transcribed the dialogue: {n} lines across {}", tc(span));
                }
                run.current = None;
                run.next_at = Instant::now() + Duration::from_millis(250);
            } else if !self.lyrics_tool.is_generating() {
                let status = self.lyrics_tool.status_text().to_owned();
                let (entry, _) = run.current.clone().unwrap();
                if let Some(e) = self.entry_mut(entry) {
                    e.state = State::Failed;
                    e.text = "could not transcribe the dialogue".into();
                    e.detail = if status.is_empty() { "Whisper stopped without a result.".into() } else { status };
                }
                self.celine_fail_rest(&mut run, "the transcript is missing");
                self.celine_say("I couldn't transcribe the dialogue, so the steps that need it are skipped. Open the failed step to see why.", vec![]);
                return;
            } else {
                ctx.request_repaint_after(Duration::from_millis(200));
                self.celine.run = Some(run);
                return;
            }
        }
        if Instant::now() < run.next_at {
            ctx.request_repaint_after(run.next_at - Instant::now());
            self.celine.run = Some(run);
            return;
        }
        if let Some((entry, step)) = run.current.take() {
            self.celine_execute(ctx, &mut run, entry, step);
            run.next_at = Instant::now() + Duration::from_millis(220);
        } else if let Some(step) = run.steps.pop_front() {
            let (worker, label, target) = self.step_intro(&run, &step);
            let entry = self.celine_log(run.id, worker, label, State::Running, target);
            run.current = Some((entry, step));
            run.next_at = Instant::now() + Duration::from_millis(320);
        } else {
            let pending = self.celine.proposals.iter().filter(|p| p.run == run.id && p.state == State::Proposed).count();
            let failed = self.celine.entries.iter().filter(|e| e.run == run.id && e.state == State::Failed).count();
            let note = match (pending, failed) {
                (0, 0) => "Done. Nothing needed your approval.".to_owned(),
                (n, 0) => format!("Ready: {n} proposed change{} to review. Preview them, then approve one by one or all together.", if n == 1 { "" } else { "s" }),
                (n, f) => format!("Ready with {n} proposed change{} and {f} problem{} to inspect.", if n == 1 { "" } else { "s" }, if f == 1 { "" } else { "s" }),
            };
            self.celine_say(note, vec![]);
            // Test hook: approve everything when a scripted run finishes.
            if std::env::var_os("SL_ENVY_CELINE_APPROVE").is_some() {
                let ids: Vec<usize> = self.celine.proposals.iter().filter(|p| p.run == run.id && p.state == State::Proposed).map(|p| p.id).collect();
                for id in ids { self.celine_approve(ctx, id); }
                self.celine_say("Approved all (test run).", vec![]);
                if std::env::var_os("SL_ENVY_CELINE_UNDO").is_some() { self.undo(ctx, false); self.celine.last_check = None; }
            }
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(60));
        self.celine.run = Some(run);
    }

    fn celine_fail_rest(&mut self, run: &mut Job, why: &str) {
        run.failed = true;
        let rest: Vec<Step> = run.steps.drain(..).collect();
        for step in rest {
            if matches!(step, Step::Reframe { .. } | Step::Format(..) | Step::Grade { .. } | Step::CaptionStyle(_) | Step::MusicVolume(_)) {
                run.steps.push_back(step);
                continue;
            }
            let (worker, label, _) = self.step_intro(run, &step);
            let e = self.celine_log(run.id, worker, format!("{label}: skipped"), State::Skipped, Target::None);
            if let Some(entry) = self.entry_mut(e) { entry.detail = format!("Skipped because {why}."); }
        }
        if !run.steps.is_empty() {
            let id = run.id;
            let steps: Vec<Step> = run.steps.drain(..).collect();
            self.celine.runs = self.celine.runs.max(id);
            self.celine.run = None;
            self.celine.queue.push_front(("the steps that don't need it".into(), steps, run.seconds));
        }
    }

    fn step_intro(&self, run: &Job, step: &Step) -> (Worker, String, Target) {
        match step {
            Step::NeedMedia => (Worker::Footage, "checking the footage on the timeline".into(), Target::None),
            Step::Transcript { why } => (Worker::Footage, format!("transcribing the dialogue {why}"), Target::None),
            Step::FindQuote => (Worker::Footage, format!("ranking {} lines for the strongest quote", run.transcript.len()), Target::None),
            Step::PickMoments => (Worker::Footage, format!("picking supporting moments for {:.0} s", run.seconds), Target::None),
            Step::AssembleCut => (Worker::Timeline, "assembling the cut".into(), Target::None),
            Step::Reframe { w, h } => (Worker::Captions, format!("reframing to {w}×{h}"), Target::Control(Inspector::VideoFx, "Zoom")),
            Step::CaptionsFromTranscript { .. } => (Worker::Captions, "writing captions from the transcript".into(), Target::None),
            Step::DuckUnderDialogue => (Worker::Audio, "mapping dialogue to lower the music".into(), Target::Control(Inspector::Audio, "Music ducking")),
            Step::FitMusic => (Worker::Audio, "fitting the music to the cut".into(), Target::None),
            Step::Review => (Worker::Review, "reviewing the result".into(), Target::None),
            Step::Search(q) => (Worker::Footage, format!("searching the transcript for “{q}”"), Target::None),
            Step::RemoveRange(a, b) => (Worker::Timeline, format!("preparing to cut {}–{}", tc(*a), tc(*b)), Target::Range(*a, *b)),
            Step::Filler => (Worker::Timeline, "looking for filler-only captions".into(), Target::None),
            Step::Split(t) => (Worker::Timeline, format!("splitting at {}", tc(*t)), Target::Time(*t)),
            Step::Speed(..) => (Worker::Timeline, "changing clip speed".into(), Target::None),
            Step::Mute(..) => (Worker::Audio, "changing clip audio".into(), Target::None),
            Step::DeleteClip(i) => (Worker::Timeline, format!("removing clip {}", i + 1), Target::Clip(*i)),
            Step::Fades(..) => (Worker::Timeline, "adding fades".into(), Target::None),
            Step::Format(w, h) => (Worker::Captions, format!("setting {w}×{h}"), Target::None),
            Step::Grade { .. } => (Worker::Captions, "adjusting the color grade".into(), Target::Control(Inspector::VideoFx, "Saturation")),
            Step::CaptionStyle(_) => (Worker::Captions, "restyling captions".into(), Target::Control(Inspector::Style, "Font size")),
            Step::MusicVolume(v) => (Worker::Audio, format!("setting music to {:.0}%", v * 100.0), Target::None),
            Step::CloseGaps => (Worker::Timeline, "closing video gaps".into(), Target::None),
            Step::Seek(t) => (Worker::Timeline, format!("moving the playhead to {}", tc(*t)), Target::Time(*t)),
            Step::NeedBeats => (Worker::Audio, "finding the beats in the music".into(), Target::Control(Inspector::Edit, "Beats")),
            Step::Look(name) => (Worker::Captions, format!("grading with the {name} look"), Target::Control(Inspector::VideoFx, "Looks")),
            Step::NeonEdges { .. } => (Worker::Captions, "tracing neon edges".into(), Target::Control(Inspector::VideoFx, "Neon edges")),
            Step::Isolate(_) => (Worker::Captions, "isolating one color".into(), Target::Control(Inspector::VideoFx, "Looks")),
            Step::Impact(name, beats) => (Worker::Timeline, format!("placing {}{}", name.to_lowercase(), if *beats { " on the beats" } else { "" }), Target::Control(Inspector::VideoFx, "Impacts")),
            Step::VelocityRamp(at) => (Worker::Timeline, format!("ramping speed around {}", tc(*at)), Target::Time(*at)),
            Step::BeatCut(_) => (Worker::Timeline, "lining the cuts up with the beat".into(), Target::None),
            Step::TextFx(name) => (Worker::Captions, format!("adding the {} text effect", name.to_lowercase()), Target::Control(Inspector::Style, "Text effects")),
        }
    }

    fn finish(&mut self, entry: u64, state: State, text: impl Into<String>, target: Target) {
        if let Some(e) = self.entry_mut(entry) { e.state = state; e.text = text.into(); e.target = target; }
    }

    fn fail(&mut self, entry: u64, text: impl Into<String>, detail: impl Into<String>) {
        if let Some(e) = self.entry_mut(entry) { e.state = State::Failed; e.text = text.into(); e.detail = detail.into(); }
    }

    fn deps_on_cut(&self, run: &Job) -> Vec<usize> { run.cut_proposal.into_iter().collect() }

    fn celine_execute(&mut self, ctx: &egui::Context, run: &mut Job, entry: u64, step: Step) {
        match step {
            Step::NeedMedia => {
                if run.draft.clips.is_empty() {
                    self.fail(entry, "there is no footage on the timeline", "Import a video first (File > Import media), then ask again.");
                    self.celine_fail_rest(run, "there is no footage");
                    self.celine_say("Add a video first: File > Import media, or drop it on the editor.", vec![(String::from("Import media"), FEATURES.iter().position(|f| f.name == "Import media").unwrap_or(0))]);
                } else {
                    let n = run.draft.clips.len();
                    self.finish(entry, State::Done, format!("found {n} clip{} on the timeline, {}", if n == 1 { "" } else { "s" }, tc(run.draft.video_duration())), Target::None);
                }
            }
            Step::Transcript { .. } => {
                // Existing captions that cover the dialogue are reused.
                let reuse = !run.draft.lyrics.is_empty() && run.draft.lyrics.iter().map(|l| l.text.split_whitespace().count()).sum::<usize>() >= 6;
                if reuse {
                    run.transcript = run.draft.lyrics.clone();
                    self.finish(entry, State::Done, format!("using the existing transcript: {} lines", run.transcript.len()), Target::None);
                    return;
                }
                let mut source = run.draft.clone();
                source.song = None; source.audio_tracks.clear(); source.mix_game_audio = true; source.lyrics.clear();
                match self.lyrics_tool.start_transcript(ctx, &source, self.import_generation) {
                    Ok(()) => {
                        run.waiting = true;
                        run.current = Some((entry, Step::Transcript { why: "" }));
                        if let Some(e) = self.entry_mut(entry) { e.text = "transcribing the dialogue with Whisper on this PC…".into(); }
                    }
                    Err(error) => {
                        self.fail(entry, "could not start transcription", error);
                        self.celine_fail_rest(run, "the transcript is missing");
                    }
                }
            }
            Step::FindQuote => {
                let best = run.transcript.iter().enumerate()
                    .filter(|(_, l)| l.end - l.start >= 0.8 && l.end - l.start <= run.seconds.max(4.0))
                    .map(|(i, l)| (i, quote_score(l))).max_by(|a, b| a.1.total_cmp(&b.1));
                match best {
                    Some((i, score)) => {
                        run.quote = Some(i);
                        let l = &run.transcript[i];
                        let text = format!("strongest quote: “{}” at {}–{} (score {:.2})", l.text.trim(), tc(l.start), tc(l.end), score);
                        self.finish(entry, State::Done, text, Target::Range(l.start, l.end));
                    }
                    None => {
                        self.fail(entry, "no usable quote in the transcript", "The transcript has no line between 0.8 s and the target length.");
                        self.celine_fail_rest(run, "no quote was found");
                    }
                }
            }
            Step::PickMoments => {
                let quote = run.quote.unwrap_or(0);
                let pad = 0.25;
                let q = &run.transcript[quote];
                let mut used = (q.end - q.start) + pad;
                let mut ranked: Vec<(usize, f64)> = run.transcript.iter().enumerate().filter(|(i, _)| *i != quote)
                    .map(|(i, l)| (i, quote_score(l))).collect();
                ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
                let mut picks = Vec::new();
                for (i, _) in ranked {
                    let l = &run.transcript[i];
                    let len = l.end - l.start + pad;
                    if used + len <= run.seconds + 0.05 { picks.push(i); used += len; }
                }
                picks.sort();
                run.picks = picks;
                self.finish(entry, State::Done, format!("picked {} supporting moment{} ({:.1} s with the quote)", run.picks.len(), if run.picks.len() == 1 { "" } else { "s" }, used.min(run.seconds)), Target::None);
            }
            Step::AssembleCut => {
                let Some(quote) = run.quote else { self.fail(entry, "no quote to open with", ""); return; };
                let line = |l: &Lyric| (l.start - 0.1, l.end + 0.15);
                let mut ranges: Vec<(f64, f64, String)> = Vec::new();
                let (qa, qb) = line(&run.transcript[quote]);
                ranges.push((qa, qb, "opening quote".into()));
                // Merge neighbouring moments into one take.
                for &i in &run.picks {
                    let (a, b) = line(&run.transcript[i]);
                    let multi = ranges.len() > 1;
                    match ranges.last_mut() {
                        Some(last) if multi && a - last.1 < 0.5 => last.1 = b,
                        _ => ranges.push((a, b, "moment".into())),
                    }
                }
                // Keep ranges from overlapping the quote.
                let quote_range = (qa, qb);
                for r in ranges.iter_mut().skip(1) {
                    if r.0 < quote_range.1 && r.1 > quote_range.0 { if r.0 < quote_range.0 { r.1 = quote_range.0; } else { r.0 = quote_range.1; } }
                }
                ranges.retain(|r| r.1 - r.0 > 0.3);
                let before = run.draft.clone();
                let (clips, segs) = assemble(&before, &ranges);
                if clips.is_empty() { self.fail(entry, "the cut came out empty", "The chosen ranges are outside the video."); self.celine_fail_rest(run, "the cut is empty"); return; }
                run.draft.clips = clips;
                run.draft.lyrics = remap_lines(&before.lyrics, &segs);
                run.segments = segs.clone();
                let length = run.draft.video_duration();
                let id = self.celine_propose(run.id, Worker::Timeline, &format!("{:.0}-second cut, opening with the quote", length), &before, &run.draft.clone(), vec![], 0.5, Target::Time(0.0));
                run.cut_proposal = id;
                self.finish(entry, State::Proposed, format!("proposed a {} cut from {} takes, opening with the quote", tc(length), segs.len()), Target::Time(0.0));
                if let Some(id) = id { self.link(entry, id, Some(0.5)); }
                for seg in &segs {
                    let e = self.celine_log(run.id, Worker::Timeline, format!("proposed trimming {}–{} → {} ({})", tc(seg.a), tc(seg.b), tc(seg.at), seg.label), State::Proposed, Target::Range(seg.a, seg.b));
                    if let Some(id) = id { self.link(e, id, Some(seg.at + 0.3)); }
                }
            }
            Step::Reframe { w, h } => {
                let before = run.draft.clone();
                run.draft.export_width = w;
                run.draft.export_height = h;
                let zoom = run.draft.clips.first().map(|c| {
                    let source = c.width.max(1) as f64 / c.height.max(1) as f64;
                    let frame = w as f64 / h as f64;
                    let ratio = if source > frame { source / frame } else { frame / source };
                    (ratio * 100.0).clamp(100.0, 400.0).ceil()
                }).unwrap_or(100.0);
                run.draft.video_effects.zoom = zoom;
                let id = self.celine_propose(run.id, Worker::Captions, &format!("{w}×{h}, reframed to fill ({zoom:.0}% zoom)"), &before, &run.draft.clone(), vec![], 1.0, Target::Control(Inspector::VideoFx, "Zoom"));
                match id {
                    Some(id) => { self.finish(entry, State::Proposed, format!("proposed {w}×{h} with a centered {zoom:.0}% reframe"), Target::Control(Inspector::VideoFx, "Zoom")); self.link(entry, id, Some(1.0)); }
                    None => self.finish(entry, State::Done, format!("already {w}×{h}"), Target::None),
                }
            }
            Step::CaptionsFromTranscript { vertical } => {
                if run.draft.lock_lyrics {
                    self.fail(entry, "captions are locked", "Unlock the Lyrics track in the track header, then ask again.");
                    return;
                }
                let lines = if run.segments.is_empty() { run.transcript.clone() } else { remap_lines(&run.transcript, &run.segments) };
                if lines.is_empty() { self.fail(entry, "no dialogue to caption", "The transcript is empty."); return; }
                let before = run.draft.clone();
                let mut captions = chunk_lines(&lines);
                for c in &mut captions { c.confidence = None; c.reviewed = true; c.look = None; c.color = None; }
                run.draft.lyrics = captions;
                run.draft.show_lyrics = true;
                if vertical || run.draft.export_height > run.draft.export_width {
                    run.draft.style.size = run.draft.style.size.max(64.0);
                    run.draft.style.bold = true;
                    run.draft.style.text_position_pct = Some([50.0, 70.0]);
                }
                let n = run.draft.lyrics.len();
                let deps = self.deps_on_cut(run);
                let at = run.draft.lyrics.first().map(|l| l.start + 0.1).unwrap_or(0.5);
                let id = self.celine_propose(run.id, Worker::Captions, &format!("{n} captions, up to four words each"), &before, &run.draft.clone(), deps, at, Target::Lyric(0));
                match id {
                    Some(id) => { self.finish(entry, State::Proposed, format!("proposed {n} captions timed to the dialogue"), Target::Lyric(0)); self.link(entry, id, Some(at)); }
                    None => self.finish(entry, State::Done, "captions already match", Target::None),
                }
            }
            Step::DuckUnderDialogue => {
                let ranges = if !run.transcript.is_empty() {
                    if run.segments.is_empty() { speech_ranges(&run.transcript) } else { speech_ranges(&remap_lines(&run.transcript, &run.segments)) }
                } else { speech_ranges(&run.draft.lyrics) };
                if ranges.is_empty() { self.fail(entry, "no dialogue ranges to duck under", "There is no transcript or captions to time the dip."); return; }
                let before = run.draft.clone();
                run.draft.ducking.enabled = true;
                run.draft.ducking.level = 0.25;
                run.draft.ducking.ramp = 0.25;
                run.draft.ducking.ranges = ranges;
                run.draft.mix_game_audio = true;
                let dips = run.draft.ducking.merged().len();
                let has_music = run.draft.song.is_some() || !run.draft.audio_tracks.is_empty();
                let deps = self.deps_on_cut(run);
                let id = self.celine_propose(run.id, Worker::Audio, &format!("Lower music to 25% (−12 dB) under dialogue, {dips} dip{}", if dips == 1 { "" } else { "s" }), &before, &run.draft.clone(), deps, 1.0, Target::Control(Inspector::Audio, "Music ducking"));
                let text = if has_music { format!("proposed lowering the music −12 dB under {dips} dialogue ranges, with 0.25 s ramps") }
                    else { format!("proposed ducking under {dips} dialogue ranges. There's no music yet; it applies to music you add") };
                match id {
                    Some(id) => { self.finish(entry, State::Proposed, text, Target::Control(Inspector::Audio, "Music ducking")); self.link(entry, id, Some(1.0)); }
                    None => self.finish(entry, State::Done, "music is already lowered under dialogue", Target::None),
                }
            }
            Step::FitMusic => {
                let length = run.draft.video_duration();
                let before = run.draft.clone();
                if let Some(song) = run.draft.song.take() {
                    let name = song.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Music".into());
                    run.draft.audio_tracks.insert(0, AudioTrack { path: song, name, start: 0.0, source_start: 0.0, length,
                        media_duration: run.draft.song_duration.take(), volume: run.draft.song_volume.min(1.0), fade_out: 1.5, ..AudioTrack::default() });
                }
                for track in &mut run.draft.audio_tracks {
                    if track.start >= length { track.muted = true; continue; }
                    if track.length <= 0.0 || track.start + track.length > length { track.length = length - track.start; track.fade_out = track.fade_out.max(1.5); }
                }
                if run.draft.audio_tracks.is_empty() { self.finish(entry, State::Skipped, "no music to fit", Target::None); return; }
                let deps = self.deps_on_cut(run);
                let id = self.celine_propose(run.id, Worker::Audio, &format!("Trim music to {} and fade it out", tc(length)), &before, &run.draft.clone(), deps, (length - 1.0).max(0.0), Target::Control(Inspector::Audio, "Project audio mix"));
                match id {
                    Some(id) => { self.finish(entry, State::Proposed, format!("proposed trimming the music to {} with a 1.5 s fade out", tc(length)), Target::Time((length - 1.5).max(0.0))); self.link(entry, id, Some((length - 1.0).max(0.0))); }
                    None => self.finish(entry, State::Done, "music already ends with the cut", Target::None),
                }
            }
            Step::Review => self.celine_review(run, entry),
            Step::Search(q) => {
                let terms: Vec<String> = words(&q).into_iter().filter(|w| w.len() > 2 && !["the", "and", "they", "them", "that", "this", "where", "about"].contains(&w.as_str())).collect();
                let mut hits: Vec<(usize, usize)> = run.transcript.iter().enumerate()
                    .map(|(i, l)| (i, terms.iter().filter(|t| l.text.to_lowercase().contains(t.as_str())).count()))
                    .filter(|(_, n)| *n > 0).collect();
                hits.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
                if hits.is_empty() {
                    self.finish(entry, State::Done, format!("no spoken match for “{q}”"), Target::None);
                    self.celine_say(format!("I didn't find “{q}” in what's said. Try other words."), vec![]);
                } else {
                    let first = &run.transcript[hits[0].0];
                    let (fa, fb) = (first.start, first.end);
                    self.finish(entry, State::Done, format!("found {} match{} for “{q}”", hits.len(), if hits.len() == 1 { "" } else { "es" }), Target::Range(fa, fb));
                    for &(i, _) in hits.iter().take(6) {
                        let l = &run.transcript[i];
                        let (a, b, text) = (l.start, l.end, l.text.trim().to_owned());
                        self.celine_log(run.id, Worker::Footage, format!("“{text}” at {}–{}", tc(a), tc(b)), State::Done, Target::Range(a, b));
                    }
                    self.pause();
                    self.seek(ctx, fa);
                    self.celine_say(format!("Found it at {}. Click any match in the activity list to jump there.", tc(fa)), vec![]);
                }
            }
            Step::RemoveRange(a, b) => {
                if run.draft.clips.iter().any(|c| c.timeline_start.is_some()) {
                    self.fail(entry, "can't ripple-cut a layered timeline", "Some clips use a custom timeline position. Cut on the timeline with Split instead.");
                    return;
                }
                let end = run.draft.video_duration();
                let (a, b) = (a.clamp(0.0, end), b.clamp(0.0, end));
                if b - a < 0.05 { self.fail(entry, "that range is outside the video", format!("The video runs {}.", tc(end))); return; }
                let before = run.draft.clone();
                let (clips, segs) = assemble(&before, &[(0.0, a, "before".into()), (b, end, "after".into())]);
                run.draft.clips = clips;
                run.draft.lyrics = remap_lines(&before.lyrics, &segs);
                run.segments = segs;
                let id = self.celine_propose(run.id, Worker::Timeline, &format!("Cut {}–{} and close the gap", tc(a), tc(b)), &before, &run.draft.clone(), vec![], a.max(0.0), Target::Time(a));
                run.cut_proposal = id;
                match id {
                    Some(id) => { self.finish(entry, State::Proposed, format!("proposed trimming {}–{} ({:.1} s); captions after it move up", tc(a), tc(b), b - a), Target::Range(a, b)); self.link(entry, id, Some(a)); }
                    None => self.finish(entry, State::Done, "nothing to cut there", Target::None),
                }
            }
            Step::Filler => {
                let fillers: Vec<(f64, f64)> = run.draft.lyrics.iter().filter(|l| {
                    let w = words(&l.text);
                    !w.is_empty() && w.iter().all(|x| FILLER.contains(&x.as_str()))
                }).map(|l| (l.start, l.end)).collect();
                if fillers.is_empty() {
                    self.finish(entry, State::Done, "no filler-only captions found", Target::None);
                    self.celine_say("I didn't find captions that are only filler (um, uh). For word-level cleanup, generate captions in Word mode first.", vec![]);
                    return;
                }
                let end = run.draft.video_duration();
                let mut keep = Vec::new();
                let mut t = 0.0;
                for &(a, b) in &fillers { if a > t { keep.push((t, a, "keep".to_owned())); } t = t.max(b); }
                if end > t { keep.push((t, end, "keep".into())); }
                let before = run.draft.clone();
                let (clips, segs) = assemble(&before, &keep);
                run.draft.clips = clips;
                run.draft.lyrics = remap_lines(&before.lyrics, &segs);
                let id = self.celine_propose(run.id, Worker::Timeline, &format!("Remove {} filler moments", fillers.len()), &before, &run.draft.clone(), vec![], 0.0, Target::None);
                run.cut_proposal = id;
                self.finish(entry, State::Proposed, format!("proposed removing {} filler moments", fillers.len()), Target::None);
                if let Some(id) = id { self.link(entry, id, Some(0.0)); }
                for (a, b) in fillers.iter().take(12) {
                    let e = self.celine_log(run.id, Worker::Timeline, format!("proposed trimming {}–{} (filler)", tc(*a), tc(*b)), State::Proposed, Target::Range(*a, *b));
                    if let Some(id) = id { self.link(e, id, Some(*a)); }
                }
            }
            Step::Split(at) => {
                let before = run.draft.clone();
                if !run.draft.split_at(at) { self.fail(entry, format!("can't split at {}", tc(at)), "There is no clip there, or the split is too close to a clip edge."); return; }
                let id = self.celine_propose(run.id, Worker::Timeline, &format!("Split at {}", tc(at)), &before, &run.draft.clone(), vec![], at, Target::Time(at));
                self.finish(entry, State::Proposed, format!("proposed a split at {}", tc(at)), Target::Time(at));
                if let Some(id) = id { self.link(entry, id, Some(at)); }
            }
            Step::Speed(target, value) => self.bulk_clips(run, entry, target, &format!("Speed {value}×"), |c| c.speed = value),
            Step::Mute(target, on) => self.bulk_clips(run, entry, target, if on { "Mute clip audio" } else { "Unmute clip audio" }, |c| c.muted = on),
            Step::Fades(target, fin, fout) => self.bulk_clips(run, entry, target, "Fades", |c| {
                let len = c.duration() / 2.0;
                if fin >= 0.0 { c.fade_in = fin.min(len); }
                if fout >= 0.0 { c.fade_out = fout.min(len); }
            }),
            Step::DeleteClip(i) => {
                if i >= run.draft.clips.len() { self.fail(entry, format!("there is no clip {}", i + 1), format!("The timeline has {} clips.", run.draft.clips.len())); return; }
                let before = run.draft.clone();
                let name = run.draft.clips.remove(i).name;
                let id = self.celine_propose(run.id, Worker::Timeline, &format!("Delete clip {} ({name})", i + 1), &before, &run.draft.clone(), vec![], 0.0, Target::None);
                self.finish(entry, State::Proposed, format!("proposed deleting clip {} ({name})", i + 1), Target::Clip(i));
                if let Some(id) = id { self.link(entry, id, None); }
            }
            Step::Format(w, h) => {
                let before = run.draft.clone();
                (run.draft.export_width, run.draft.export_height) = (w, h);
                let id = self.celine_propose(run.id, Worker::Captions, &format!("{w}×{h}"), &before, &run.draft.clone(), vec![], 0.5, Target::None);
                self.finish(entry, if id.is_some() { State::Proposed } else { State::Done }, format!("{w}×{h}"), Target::None);
                if let Some(id) = id { self.link(entry, id, Some(0.5)); }
            }
            Step::Grade { saturation, contrast, brightness } => {
                let before = run.draft.clone();
                let fx = &mut run.draft.video_effects;
                if let Some(v) = saturation { fx.saturation = v.clamp(0.0, 300.0); }
                if let Some(v) = contrast { fx.contrast = v.clamp(50.0, 200.0); }
                if let Some(v) = brightness { fx.brightness = (fx.brightness + v).clamp(-50.0, 50.0); }
                let id = self.celine_propose(run.id, Worker::Captions, "Color grade", &before, &run.draft.clone(), vec![], self.playhead, Target::Control(Inspector::VideoFx, "Saturation"));
                let fx = &run.draft.video_effects;
                self.finish(entry, if id.is_some() { State::Proposed } else { State::Done }, format!("proposed saturation {:.0}%, contrast {:.0}%, brightness {:+.0}", fx.saturation, fx.contrast, fx.brightness), Target::Control(Inspector::VideoFx, "Saturation"));
                if let Some(id) = id { self.link(entry, id, Some(self.playhead)); }
            }
            Step::CaptionStyle(change) => {
                if run.draft.lock_lyrics { self.fail(entry, "captions are locked", "Unlock the Lyrics track in the track header, then ask again."); return; }
                if run.draft.lyrics.is_empty() { self.fail(entry, "there are no captions to restyle", "Ask me to “add captions” first."); return; }
                let before = run.draft.clone();
                let s = &mut run.draft.style;
                let mut parts = Vec::new();
                if let Some(k) = change.scale { s.size = (s.size * k).clamp(12.0, 200.0); parts.push(format!("size {:.0} px", s.size)); }
                if let Some(v) = change.bold { s.bold = v; parts.push(if v { "bold".into() } else { "regular weight".into() }); }
                if let Some(v) = change.italic { s.italic = v; parts.push(if v { "italic".into() } else { "upright".into() }); }
                if let Some(v) = change.uppercase { s.uppercase = v; parts.push(if v { "uppercase".into() } else { "sentence case".into() }); }
                if let Some(c) = &change.color { s.text_color = c.clone(); parts.push(format!("color {c}")); }
                // Bulk: lines with their own color follow the new main color.
                if change.color.is_some() { for l in &mut run.draft.lyrics { l.color = None; } }
                let at = run.draft.lyrics.first().map(|l| l.start + 0.1).unwrap_or(0.0);
                let id = self.celine_propose(run.id, Worker::Captions, &format!("Captions: {}", parts.join(", ")), &before, &run.draft.clone(), vec![], at, Target::Control(Inspector::Style, "Font size"));
                self.finish(entry, if id.is_some() { State::Proposed } else { State::Done }, format!("proposed {} on all {} captions", parts.join(", "), run.draft.lyrics.len()), Target::Control(Inspector::Style, "Font size"));
                if let Some(id) = id { self.link(entry, id, Some(at)); }
            }
            Step::MusicVolume(v) => {
                if run.draft.song.is_none() && run.draft.audio_tracks.is_empty() { self.fail(entry, "there is no music in the project", "Use File > Add audio first."); return; }
                let before = run.draft.clone();
                run.draft.song_volume = v;
                for t in &mut run.draft.audio_tracks { t.volume = v; }
                let id = self.celine_propose(run.id, Worker::Audio, &format!("Music volume {:.0}%", v * 100.0), &before, &run.draft.clone(), vec![], self.playhead, Target::Control(Inspector::Audio, "Music ducking"));
                self.finish(entry, if id.is_some() { State::Proposed } else { State::Done }, format!("proposed music at {:.0}% on {} track{}", v * 100.0, run.draft.audio_tracks.len() + usize::from(run.draft.song.is_some()), if run.draft.audio_tracks.len() + usize::from(run.draft.song.is_some()) == 1 { "" } else { "s" }), Target::None);
                if let Some(id) = id { self.link(entry, id, Some(self.playhead)); }
            }
            Step::CloseGaps => {
                let gaps = run.draft.video_gaps();
                if gaps.is_empty() { self.finish(entry, State::Done, "no video gaps to close", Target::None); return; }
                let before = run.draft.clone();
                run.draft.close_gaps(&gaps, false);
                let id = self.celine_propose(run.id, Worker::Timeline, &format!("Close {} gap{}", gaps.len(), if gaps.len() == 1 { "" } else { "s" }), &before, &run.draft.clone(), vec![], gaps[0].0, Target::Time(gaps[0].0));
                self.finish(entry, State::Proposed, format!("proposed closing {} gap{}", gaps.len(), if gaps.len() == 1 { "" } else { "s" }), Target::Time(gaps[0].0));
                if let Some(id) = id { self.link(entry, id, Some(gaps[0].0)); }
            }
            Step::NeedBeats => {
                if !crate::beats::timeline_beats(&run.draft).is_empty() {
                    let n = crate::beats::timeline_beats(&run.draft).len();
                    self.finish(entry, State::Done, format!("found {n} beats on the timeline"), Target::None);
                    return;
                }
                let path = crate::beats::Source::active(&run.draft, None).map(|s| s.path.to_owned());
                match path {
                    Some(path) => {
                        if !self.beat_markers.busy() { self.beat_markers.start(ctx, &path); }
                        run.waiting_beats = true;
                        run.current = Some((entry, Step::NeedBeats));
                        if let Some(e) = self.entry_mut(entry) { e.text = "detecting beats in the music…".into(); }
                    }
                    None => {
                        self.fail(entry, "there is no music to find beats in", "Add a song or music track first (File > Add audio).");
                        run.steps.retain(|s| !matches!(s, Step::BeatCut(_)));
                        for s in run.steps.iter_mut() { if let Step::Impact(_, b) = s { *b = false; } }
                    }
                }
            }
            Step::Look(name) => {
                let before = run.draft.clone();
                run.draft.video_effects.apply_look(name);
                let id = self.celine_propose(run.id, Worker::Captions, &format!("{name} look"), &before, &run.draft.clone(), vec![], self.playhead, Target::Control(Inspector::VideoFx, "Looks"));
                self.finish(entry, if id.is_some() { State::Proposed } else { State::Done }, format!("proposed the {name} look (grade sliders stay editable)"), Target::Control(Inspector::VideoFx, "Looks"));
                if let Some(id) = id { self.link(entry, id, Some(self.playhead)); }
            }
            Step::Isolate(hex) => {
                let before = run.draft.clone();
                run.draft.video_effects.apply_look("Color pop");
                run.draft.video_effects.isolate_color = hex.into();
                let id = self.celine_propose(run.id, Worker::Captions, "Color pop", &before, &run.draft.clone(), vec![], self.playhead, Target::Control(Inspector::VideoFx, "Looks"));
                self.finish(entry, if id.is_some() { State::Proposed } else { State::Done }, "proposed keeping one color and graying the rest", Target::Control(Inspector::VideoFx, "Looks"));
                if let Some(id) = id { self.link(entry, id, Some(self.playhead)); }
            }
            Step::NeonEdges { color, rainbow, pulse } => {
                let before = run.draft.clone();
                let fx = &mut run.draft.video_effects;
                fx.edge_outline = true;
                if let Some(hex) = color { fx.neon_color = hex.into(); }
                if rainbow { fx.neon_rainbow = true; }
                if pulse && !crate::beats::timeline_beats(&run.draft).is_empty() { run.draft.video_effects.neon_pulse = run.draft.video_effects.neon_pulse.max(60.0); }
                let id = self.celine_propose(run.id, Worker::Captions, "Neon edges", &before, &run.draft.clone(), vec![], self.playhead, Target::Control(Inspector::VideoFx, "Neon edges"));
                self.finish(entry, if id.is_some() { State::Proposed } else { State::Done }, "proposed neon edges: wide, medium and core glow", Target::Control(Inspector::VideoFx, "Neon edges"));
                if let Some(id) = id { self.link(entry, id, Some(self.playhead)); }
            }
            Step::Impact(name, on_beats) => {
                let before = run.draft.clone();
                let beats = crate::beats::timeline_beats(&run.draft);
                let n = crate::effects::add_impacts(&mut run.draft, name, self.playhead, on_beats, &beats);
                if n == 0 { self.fail(entry, "nothing to place the impact on", "Move the playhead onto the video."); return; }
                let id = self.celine_propose(run.id, Worker::Timeline, &format!("{name} ×{n}"), &before, &run.draft.clone(), vec![], self.playhead, Target::Time(self.playhead));
                self.finish(entry, State::Proposed, format!("proposed {n} {} from {}", name.to_lowercase(), tc(self.playhead)), Target::Time(self.playhead));
                if let Some(id) = id { self.link(entry, id, Some(self.playhead + 0.05)); }
            }
            Step::VelocityRamp(at) => {
                let before = run.draft.clone();
                if !crate::slow::velocity_ramp(&mut run.draft, at) { self.fail(entry, "cannot ramp here", "There is no video at that time."); return; }
                let id = self.celine_propose(run.id, Worker::Timeline, &format!("Velocity ramp at {}", tc(at)), &before, &run.draft.clone(), vec![], at, Target::Time(at));
                self.finish(entry, State::Proposed, format!("proposed fast in, slow motion at {}, fast out", tc(at)), Target::Range((at - 0.5).max(0.0), at + 1.0));
                if let Some(id) = id { self.link(entry, id, Some(at)); }
            }
            Step::BeatCut(kind) => {
                let before = run.draft.clone();
                let n = match kind { 3 => crate::beats::snap_cuts_to_beats(&mut run.draft), k => crate::beats::cut_on_beats(&mut run.draft, k as usize, 0.0) };
                if n == 0 { self.finish(entry, State::Done, "the cuts already sit on the beat", Target::None); return; }
                let id = self.celine_propose(run.id, Worker::Timeline, &format!("{n} beat-synced cuts"), &before, &run.draft.clone(), vec![], 0.0, Target::Time(0.0));
                self.finish(entry, State::Proposed, format!("proposed {n} cut{} on the beat", if n == 1 { "" } else { "s" }), Target::Time(0.0));
                if let Some(id) = id { self.link(entry, id, Some(0.5)); }
            }
            Step::TextFx(name) => {
                if run.draft.lyrics.is_empty() && name != "Clear effects" { self.fail(entry, "there are no captions to style", "Ask me to add captions first."); return; }
                let before = run.draft.clone();
                run.draft.style.apply_text_fx(name);
                let at = run.draft.lyrics.first().map(|l| l.start + 0.6).unwrap_or(0.0);
                let id = self.celine_propose(run.id, Worker::Captions, &format!("{name} text"), &before, &run.draft.clone(), vec![], at, Target::Control(Inspector::Style, "Text effects"));
                self.finish(entry, if id.is_some() { State::Proposed } else { State::Done }, format!("proposed the {} effect on all captions", name.to_lowercase()), Target::Control(Inspector::Style, "Text effects"));
                if let Some(id) = id { self.link(entry, id, Some(at)); }
            }
            Step::Seek(t) => {
                self.pause();
                self.seek(ctx, t);
                self.finish(entry, State::Done, format!("moved the playhead to {}", tc(t)), Target::Time(t));
            }
        }
    }

    /// One command, many scenes: each clip gets its own line in the activity.
    fn bulk_clips(&mut self, run: &mut Job, entry: u64, target: Option<usize>, title: &str, change: impl Fn(&mut Clip)) {
        let n = run.draft.clips.len();
        if n == 0 { self.fail(entry, "there are no clips", "Import a video first."); return; }
        if let Some(i) = target.filter(|i| *i >= n) { self.fail(entry, format!("there is no clip {}", i + 1), format!("The timeline has {n} clips.")); return; }
        let before = run.draft.clone();
        let indices: Vec<usize> = match target { Some(i) => vec![i], None => (0..n).collect() };
        for &i in &indices { change(&mut run.draft.clips[i]); }
        let scope = if indices.len() == 1 { format!("clip {}", indices[0] + 1) } else { format!("all {} clips", indices.len()) };
        let starts: Vec<f64> = run.draft.clip_starts().collect();
        let at = starts.get(indices[0]).copied().unwrap_or(0.0);
        let id = self.celine_propose(run.id, Worker::Timeline, &format!("{title} on {scope}"), &before, &run.draft.clone(), vec![], at, Target::Clip(indices[0]));
        self.finish(entry, if id.is_some() { State::Proposed } else { State::Done }, format!("proposed {} on {scope}", title.to_lowercase()), Target::Clip(indices[0]));
        if let Some(id) = id {
            self.link(entry, id, Some(at));
            if indices.len() > 1 {
                for &i in indices.iter().take(12) {
                    let e = self.celine_log(run.id, Worker::Timeline, format!("clip {} · {} at {}", i + 1, run.draft.clips[i].name, tc(starts[i])), State::Proposed, Target::Clip(i));
                    self.link(e, id, Some(starts[i]));
                }
            }
        }
    }

    fn celine_review(&mut self, run: &mut Job, entry: u64) {
        let p = &run.draft;
        let mut checks: Vec<(bool, String, Target)> = Vec::new();
        if run.seconds > 0.0 {
            let len = p.video_duration();
            checks.push(((len - run.seconds).abs() <= 2.5 || len < run.seconds, format!("cut runs {} (target {:.0} s)", tc(len), run.seconds), Target::Time(0.0)));
        }
        if let (Some(q), Some(first)) = (run.quote, run.segments.first()) {
            let l = &run.transcript[q];
            checks.push((first.a <= l.start + 0.2 && first.b >= l.end - 0.2, format!("opens with “{}”", l.text.trim().chars().take(48).collect::<String>()), Target::Time(0.2)));
        }
        if run.steps_had_vertical(p) {
            checks.push((p.export_height > p.export_width && p.export_width == 1080, format!("output {}×{}", p.export_width, p.export_height), Target::Control(Inspector::Export, "Output")));
        }
        if !p.lyrics.is_empty() && !run.transcript.is_empty() {
            let speech = if run.segments.is_empty() { run.transcript.clone() } else { remap_lines(&run.transcript, &run.segments) };
            let covered = speech.iter().filter(|s| p.lyrics.iter().any(|c| c.start < s.end && c.end > s.start)).count();
            checks.push((covered == speech.len(), format!("captions cover {covered} of {} spoken lines", speech.len()), Target::Lyric(0)));
            let late = p.lyrics.iter().filter(|c| c.end > p.video_duration() + 0.05).count();
            checks.push((late == 0, if late == 0 { "no caption runs past the end".into() } else { format!("{late} captions run past the end") }, Target::None));
        }
        if p.ducking.enabled {
            let audible = p.song.is_some() || p.audio_tracks.iter().any(|a| !a.muted);
            checks.push((true, { let n = p.ducking.merged().len(); format!("music dips under {n} dialogue range{}", if n == 1 { "" } else { "s" }) }, Target::Control(Inspector::Audio, "Music ducking")));
            checks.push((audible && p.source_audio_enabled(), if audible { "dialogue plays with the music".into() } else { "no music yet: the dip applies when you add some".into() }, Target::Control(Inspector::Audio, "Project audio mix")));
        }
        let short = p.clips.iter().filter(|c| c.duration() < 0.3).count();
        checks.push((short == 0, if short == 0 { "no flash frames".into() } else { format!("{short} very short clips") }, Target::None));
        let passed = checks.iter().filter(|c| c.0).count();
        let total = checks.len();
        self.finish(entry, if passed == total { State::Done } else { State::Failed }, format!("checked the draft: {passed} of {total} checks pass"), Target::Time(0.0));
        if passed < total { if let Some(e) = self.entry_mut(entry) { e.detail = "See the failed checks below. Approve or reject the proposals as needed.".into(); } }
        for (ok, text, target) in checks {
            self.celine_log(run.id, Worker::Review, text, if ok { State::Done } else { State::Failed }, target);
        }
        if p.duration() > 0.0 {
            let e = self.celine_log(run.id, Worker::Review, "rendered the opening frame of the draft — Preview", State::Done, Target::Time(0.2));
            let last = self.celine.proposals.iter().filter(|q| q.run == run.id && q.state == State::Proposed).map(|q| q.id).last();
            if let Some(entry) = self.entry_mut(e) { entry.preview_at = Some(0.4); entry.proposal = last; }
        }
    }

    /// Marks applied proposals Undone after Ctrl+Z, and Applied again after redo.
    fn celine_check_undo(&mut self) {
        if self.celine.last_check.is_some_and(|t| t.elapsed() < Duration::from_millis(400)) { return; }
        self.celine.last_check = Some(Instant::now());
        // Newest first: a later approval that rewrote the same part stands in
        // for the earlier one, so only a real undo marks a proposal Undone.
        let mut changes = Vec::new();
        let mut covered = std::collections::HashSet::new();
        for &id in self.celine.applied_order.iter().rev() {
            let p = &self.celine.proposals[id];
            if !matches!(p.state, State::Applied | State::Undone) { continue; }
            let live = p.changes.iter().all(|(part, before, after)| covered.contains(part)
                || still_applied(before, after, &read_part(&self.project, *part)).is_ok());
            if p.state == State::Applied && !live { changes.push((p.id, State::Undone)); }
            if p.state == State::Undone && live { changes.push((p.id, State::Applied)); }
            if live { covered.extend(p.changes.iter().map(|(part, ..)| *part)); }
        }
        for (id, state) in changes {
            self.celine.proposals[id].state = state;
            let (run, worker, title) = (self.celine.proposals[id].run, self.celine.proposals[id].worker, self.celine.proposals[id].title.clone());
            self.celine_log(run, worker, format!("“{title}” {}", if state == State::Undone { "undone" } else { "reapplied (redo)" }), state, Target::None);
        }
    }

    // ── UI ──

    /// The command bar in the title bar.
    pub(crate) fn celine_command_bar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let width = ui.available_width().clamp(160.0, 340.0);
        let id = egui::Id::new("celine_command_bar");
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Space)) || std::mem::take(&mut self.celine.focus_bar) {
            ctx.memory_mut(|m| m.request_focus(id));
        }
        let busy = self.celine.run.is_some() || self.celine.llm.is_some() || !self.celine.queue.is_empty();
        let frame = egui::Frame::new().fill(crate::BG).stroke((1.0, if busy { accent_ink() } else { BORDER })).corner_radius(4)
            .inner_margin(egui::Margin { left: 8, right: 4, top: 1, bottom: 1 });
        frame.show(ui, |ui| {
            ui.horizontal(|ui| {
                let (dot, _) = ui.allocate_exact_size(egui::vec2(8.0, 16.0), egui::Sense::hover());
                let pulse = if busy { 0.6 + 0.4 * (ui.input(|i| i.time) as f32 * 4.0).sin() } else { 1.0 };
                ui.painter().circle_filled(dot.center(), 3.5, workspace_ui::fade(accent_ink(), pulse));
                if busy { ctx.request_repaint_after(Duration::from_millis(50)); }
                let edit = ui.add(egui::TextEdit::singleline(&mut self.celine.input).id(id).frame(false)
                    .hint_text(format!("Ask {NAME}… edit, find, explain   Ctrl Space")).desired_width(width - 24.0).char_limit(600));
                if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    let text = std::mem::take(&mut self.celine.input);
                    self.celine_submit(ctx, text);
                }
                edit.on_hover_text(format!("Tell {NAME} what to do, or ask how a tool works"));
            });
        });
    }

    /// The live activity panel.
    pub(crate) fn celine_panel(&mut self, ctx: &egui::Context) {
        if !self.celine.open { return; }
        let width = ctx.content_rect().width();
        egui::SidePanel::right("celine_panel").resizable(true)
            .default_width((width * 0.24).clamp(300.0, 400.0)).width_range(280.0..=520.0)
            .frame(egui::Frame::new().fill(PANEL).inner_margin(egui::Margin::symmetric(0, 0)).stroke((1.0, SEAM)))
            .show(ctx, |ui| self.celine_panel_ui(ui, ctx));
    }

    fn celine_panel_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        // Header
        egui::Frame::new().fill(HEADER).inner_margin(egui::Margin::symmetric(12, 7)).show(ui, |ui| {
            ui.horizontal(|ui| {
                let (dot, _) = ui.allocate_exact_size(egui::vec2(14.0, 18.0), egui::Sense::hover());
                ui.painter().circle_filled(dot.center(), 6.0, accent());
                ui.label(RichText::new(NAME).size(14.0).strong().color(TEXT));
                let working = self.celine.run.is_some() || self.celine.llm.is_some();
                ui.label(RichText::new(if working { "working" } else { "editing assistant" }).size(11.0).color(TEXT_DIM));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if workspace_ui::small_button(ui, "Hide").clicked() { self.celine.open = false; }
                    if workspace_ui::small_button(ui, "Clear").on_hover_text("Clear the activity list").clicked() {
                        self.celine.entries.retain(|e| e.proposal.is_some_and(|p| self.celine.proposals[p].state == State::Proposed));
                        self.celine.messages.clear();
                    }
                });
            });
        });
        let pending: Vec<usize> = self.celine.proposals.iter().filter(|p| p.state == State::Proposed).map(|p| p.id).collect();
        // Footer with bulk actions
        egui::TopBottomPanel::bottom("celine_footer").frame(egui::Frame::new().fill(HEADER).inner_margin(egui::Margin::symmetric(10, 7)))
            .show_inside(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(format!("{} proposed", pending.len())).size(11.5).color(TEXT_DIM));
                    if ui.add_enabled(!pending.is_empty(), workspace_ui::primary("Approve all")).on_hover_text("Applies every proposed change in order. Each one is its own undo step.").clicked() {
                        for id in pending.clone() { self.celine_approve(ctx, id); }
                    }
                    if ui.add_enabled(!pending.is_empty(), workspace_ui::action("Reject all")).clicked() {
                        for id in pending.clone() { self.celine_reject(id); }
                    }
                    if ui.add_enabled(self.history.can_undo(), workspace_ui::action("Undo")).on_hover_text("The editor's normal undo (Ctrl+Z)").clicked() { self.undo(ctx, false); }
                });
            });
        egui::CentralPanel::default().frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(10, 8))).show_inside(ui, |ui| {
            // Conversation (latest few)
            let start = self.celine.messages.len().saturating_sub(4);
            let mut run_action = None;
            if self.celine.messages.is_empty() {
                ui.label(RichText::new("Tell me an edit or ask how something works.").color(TEXT_DIM).size(12.0));
                ui.add_space(4.0);
                for example in ["Make a 30-second vertical promo from this interview. Open with the strongest quote, add captions, and lower the music under dialogue.",
                    "Find where they talk about the launch", "Make the captions bigger and yellow", "How do I use the chroma key?"] {
                    if ui.add(egui::Button::new(RichText::new(example).size(11.5)).wrap()).clicked() {
                        self.celine_submit(ctx, example.to_owned());
                    }
                }
            }
            for msg in &self.celine.messages[start..] {
                let fill = if msg.mine { Color32::from_gray(38) } else { Color32::from_rgb(34, 30, 34) };
                egui::Frame::new().fill(fill).corner_radius(6).inner_margin(egui::Margin::symmetric(9, 6)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(if msg.mine { "You" } else { NAME }).size(11.0).strong().color(if msg.mine { TEXT_DIM } else { accent_ink() }));
                    ui.label(RichText::new(&msg.text).size(12.5).color(TEXT));
                    for (label, index) in &msg.actions {
                        if workspace_ui::small_button(ui, label).clicked() { run_action = Some(*index); }
                    }
                });
                ui.add_space(4.0);
            }
            if let Some(index) = run_action { self.celine_feature(ctx, index, false); }
            ui.add_space(4.0);
            // Live Swarm Activity
            ui.horizontal(|ui| {
                ui.label(RichText::new("LIVE SWARM ACTIVITY").size(10.5).strong().color(TEXT_DIM));
            });
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let all = self.celine.filter.is_none();
                if ui.add(workspace_ui::option_button(all, "All")).clicked() { self.celine.filter = None; }
                for worker in Worker::ALL {
                    let running = self.celine.entries.iter().any(|e| e.worker == worker && e.state == State::Running);
                    let n = self.celine.entries.iter().filter(|e| e.worker == worker).count();
                    let label = format!("{}{}", if running { "● " } else { "" }, worker.short());
                    let chip = ui.add(workspace_ui::option_button(self.celine.filter == Some(worker), label))
                        .on_hover_text(format!("{} · {n} operations", worker.name()));
                    if chip.clicked() { self.celine.filter = if self.celine.filter == Some(worker) { None } else { Some(worker) }; }
                }
            });
            ui.add_space(2.0);
            egui::ScrollArea::vertical().id_salt("celine_activity").stick_to_bottom(true).auto_shrink([false, false]).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let mut jump = None;
                let mut approve = None;
                let mut reject = None;
                let mut preview = None;
                let mut retry = false;
                let ids: Vec<u64> = self.celine.entries.iter().filter(|e| self.celine.filter.is_none_or(|w| w == e.worker || e.worker == Worker::Celine)).map(|e| e.id).collect();
                if ids.is_empty() { ui.label(RichText::new("Worker operations appear here as they happen.").size(11.5).color(TEXT_DIM)); }
                for id in ids {
                    let e = self.celine.entries.iter().find(|e| e.id == id).unwrap();
                    let proposal_state = e.proposal.map(|p| self.celine.proposals[p].state);
                    // A proposal's lines follow the proposal's own state.
                    let state = match (e.state, proposal_state) {
                        (State::Proposed, Some(s)) => s,
                        (s, _) => s,
                    };
                    let row = ui.scope(|ui| {
                        ui.horizontal_top(|ui| {
                            let (dot, _) = ui.allocate_exact_size(egui::vec2(10.0, 16.0), egui::Sense::hover());
                            let alpha = if state == State::Running { 0.5 + 0.5 * (ui.input(|i| i.time) as f32 * 6.0).sin().abs() } else { 1.0 };
                            ui.painter().circle_filled(dot.center(), 3.5, workspace_ui::fade(state.color(), alpha));
                            ui.vertical(|ui| {
                                let mut job = egui::text::LayoutJob::default();
                                job.append(e.worker.name(), 0.0, egui::TextFormat { font_id: egui::FontId::proportional(12.0), color: e.worker.color(), ..Default::default() });
                                job.append(&format!(" {}", e.text), 0.0, egui::TextFormat { font_id: egui::FontId::proportional(12.0), color: TEXT, ..Default::default() });
                                job.wrap.max_width = ui.available_width();
                                ui.label(job);
                                let elapsed = e.started.elapsed().as_secs();
                                let when = if elapsed < 60 { format!("{elapsed}s ago") } else { format!("{}m ago", elapsed / 60) };
                                let target = match &e.target {
                                    Target::Time(t) => format!(" · {}", tc(*t)), Target::Range(a, b) => format!(" · {}–{}", tc(*a), tc(*b)),
                                    Target::Clip(i) => format!(" · clip {}", i + 1), Target::Lyric(i) => format!(" · caption {}", i + 1),
                                    Target::Control(_, c) | Target::Prefs(_, c) => format!(" · {c}"), Target::None => String::new(),
                                };
                                ui.label(RichText::new(format!("{}{target} · {when}", state.label())).size(10.5).color(state.color()));
                                if let (Some(pid), Some(at)) = (e.proposal, e.preview_at) {
                                    ui.horizontal(|ui| {
                                        if workspace_ui::small_button(ui, "Preview").clicked() { preview = Some((id, Some(pid), at)); }
                                        if proposal_state == Some(State::Proposed) {
                                            if workspace_ui::small_button(ui, "Approve").clicked() { approve = Some(pid); }
                                            if workspace_ui::small_button(ui, "Reject").clicked() { reject = Some(pid); }
                                        }
                                    });
                                } else if let (None, Some(at)) = (e.proposal, e.preview_at) {
                                    if workspace_ui::small_button(ui, "Preview").clicked() { preview = Some((id, None, at)); }
                                }
                                if e.state == State::Failed {
                                    let open = self.celine.inspect == Some(id);
                                    if workspace_ui::small_button(ui, if open { "Hide details" } else { "Inspect" }).clicked() {
                                        self.celine.inspect = if open { None } else { Some(id) };
                                    }
                                    if open {
                                        egui::Frame::new().fill(crate::BG).corner_radius(4).inner_margin(6).show(ui, |ui| {
                                            ui.label(RichText::new(format!("What happened: {}", if e.detail.is_empty() { "no details" } else { &e.detail })).size(11.0).color(TEXT));
                                            ui.label(RichText::new(format!("Request: {}", self.celine.last_request)).size(11.0).color(TEXT_DIM));
                                            if workspace_ui::small_button(ui, "Retry the request").clicked() { retry = true; }
                                        });
                                    }
                                }
                                if let Some((pid, texture)) = &self.celine.preview {
                                    if *pid == id {
                                        let size = texture.size_vec2();
                                        let scale = (ui.available_width() / size.x).min(1.0);
                                        ui.add(egui::Image::new(texture).fit_to_exact_size(size * scale).corner_radius(3));
                                    }
                                }
                            });
                        });
                    }).response;
                    let click = ui.interact(row.rect, egui::Id::new(("celine_entry", id)), egui::Sense::click());
                    if click.hovered() { ui.painter().rect_filled(row.rect.expand(2.0), 3, Color32::from_white_alpha(6)); }
                    if click.clicked() { jump = Some(e.target.clone()); }
                    click.on_hover_text("Jump to the affected area");
                    ui.add_space(5.0);
                }
                if let Some(t) = jump { self.celine_jump(ctx, &t); }
                if let Some(id) = approve { self.celine_approve(ctx, id); }
                if let Some(id) = reject { self.celine_reject(id); }
                if let Some((entry, proposal, at)) = preview {
                    self.celine_preview(ctx, entry, proposal, at);
                    self.pause();
                    let t = at.min(self.project.duration());
                    if proposal.is_none() { self.seek(ctx, t); }
                }
                if retry { let text = self.celine.last_request.clone(); self.celine_submit(ctx, text); }
            });
        });
    }
}

impl Job {
    fn steps_had_vertical(&self, p: &Project) -> bool { p.export_height > p.export_width }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(seconds: f64) -> Clip {
        Clip { path: "interview.mp4".into(), name: "interview.mp4".into(), source_start: 0.0, source_end: seconds,
            media_duration: Some(seconds), chroma_key: None, fps: 30.0, width: 1920, height: 1080, has_audio: true,
            timeline_start: None, track: 0, uid: 1, timeline_color: None, fade_in: 0.0, fade_out: 0.0, speed: 1.0, muted: false }
    }

    fn line(start: f64, end: f64, text: &str) -> Lyric {
        Lyric { start, end, text: text.into(), confidence: None, reviewed: false, color: None, keyframes: vec![], look: None, look_overrides: Default::default() }
    }

    #[test]
    fn display_name_is_exact() { assert_eq!(NAME, "Céline"); }

    #[test]
    fn off_topic_gets_the_brief_reply() {
        let p = Project::default();
        for text in ["what's the weather in Paris", "write me a poem about cats", "who won the game last night"] {
            assert_eq!(understand(text, &p, 0.0), Intent::OffTopic, "{text}");
        }
    }

    #[test]
    fn promo_request_plans_every_worker() {
        let mut p = Project::default();
        p.clips.push(clip(120.0));
        let Intent::Plan(steps, seconds, _) = understand("Make a 30-second vertical promo from this interview. Open with the strongest quote, add captions, and lower the music under dialogue.", &p, 0.0) else { panic!() };
        assert_eq!(seconds, 30.0);
        for step in [Step::FindQuote, Step::PickMoments, Step::AssembleCut, Step::Reframe { w: 1080, h: 1920 },
            Step::CaptionsFromTranscript { vertical: true }, Step::DuckUnderDialogue, Step::FitMusic, Step::Review] {
            assert!(steps.contains(&step), "{step:?}");
        }
    }

    #[test]
    fn questions_about_tools_and_project_are_answered() {
        let mut p = Project::default();
        p.clips.push(clip(10.0));
        assert!(matches!(understand("how do I use the chroma key?", &p, 0.0), Intent::Feature(i, true) if FEATURES[i].name == "Chroma key"));
        assert!(matches!(understand("how long is my video?", &p, 0.0), Intent::Project(_)));
        assert!(matches!(understand("open preferences", &p, 0.0), Intent::Feature(i, false) if FEATURES[i].name == "Preferences"));
        assert!(answer_project("how long", &p, 0.0, None).contains("00:10.0"));
    }

    #[test]
    fn edit_commands_parse_times_and_bulk() {
        let mut p = Project::default();
        p.clips.extend([clip(10.0), clip(10.0)]);
        let Intent::Plan(steps, ..) = understand("cut 00:08.2–00:11.4", &p, 0.0) else { panic!() };
        assert!(steps.contains(&Step::RemoveRange(8.2, 11.4)));
        let Intent::Plan(steps, ..) = understand("fade in all clips 0.5s", &p, 0.0) else { panic!() };
        assert!(steps.iter().any(|s| matches!(s, Step::Fades(None, a, _) if (*a - 0.5).abs() < 1e-9)));
        let Intent::Plan(steps, ..) = understand("speed up clip 2 to 1.5x", &p, 0.0) else { panic!() };
        assert!(steps.contains(&Step::Speed(Some(1), 1.5)));
        assert_eq!(times("make a 30-second promo"), vec![30.0]);
    }

    #[test]
    fn cut_opens_with_quote_and_captions_follow() {
        let mut p = Project::default();
        p.clips.push(clip(60.0));
        let ranges = vec![(40.0, 44.0, "quote".to_owned()), (5.0, 9.0, "moment".to_owned())];
        let (clips, segs) = assemble(&p, &ranges);
        assert_eq!(clips.len(), 2);
        assert!((clips[0].source_start - 40.0).abs() < 1e-6);
        assert!((segs[1].at - 4.0).abs() < 1e-6);
        let lines = remap_lines(&[line(41.0, 43.0, "this changed everything"), line(6.0, 8.0, "we built it")], &segs);
        assert!((lines[0].start - 1.0).abs() < 1e-6 && (lines[1].start - 5.0).abs() < 1e-6);
        assert_eq!(map_time(&segs, 6.0), Some(5.0));
    }

    #[test]
    fn research_effects_are_planned() {
        let mut p = Project::default();
        p.clips.push(clip(10.0));
        for (text, expected) in [("give it a teal and orange look", Step::Look("Teal & orange")), ("add neon edges", Step::NeonEdges { color: None, rainbow: false, pulse: false }),
            ("blue neon edges that pulse on the beat", Step::NeonEdges { color: Some("#1e6bff"), rainbow: false, pulse: true }),
            ("rainbow neon edges", Step::NeonEdges { color: None, rainbow: true, pulse: false }),
            ("keep only the red, everything else gray", Step::Isolate("#e0102a")), ("remove the grade", Step::Look("Clean")),
            ("add a zoom punch on the beat", Step::Impact("Zoom punch", true)), ("cut to the beat", Step::BeatCut(1)),
            ("make the captions karaoke", Step::TextFx("Karaoke")), ("glitch the text", Step::TextFx("Glitch"))] {
            let Intent::Plan(steps, ..) = understand(text, &p, 2.0) else { panic!("{text}") };
            assert!(steps.contains(&expected), "{text}: {steps:?}");
        }
        let Intent::Plan(steps, ..) = understand("velocity ramp at 0:05", &p, 0.0) else { panic!() };
        assert!(steps.contains(&Step::VelocityRamp(5.0)));
    }

    #[test]
    fn strongest_quote_beats_small_talk() {
        let small = line(0.0, 3.0, "hi thanks for having me");
        let strong = line(10.0, 15.0, "We never believed anyone would care, but this changed everything for us");
        assert!(quote_score(&strong) > quote_score(&small));
    }

    #[test]
    fn captions_are_chunked_for_short_form() {
        let chunks = chunk_lines(&[line(0.0, 4.0, "one two three four five six seven eight")]);
        assert_eq!(chunks.len(), 2);
        assert!((chunks[1].end - 4.0).abs() < 1e-6);
    }

    #[test]
    fn ducking_expression_dips_inside_ranges() {
        let mut d = crate::model::Ducking { enabled: true, ..Default::default() };
        d.ranges = vec![[1.0, 2.0], [2.2, 3.0], [10.0, 11.0]];
        assert_eq!(d.merged().len(), 2);
        let e = d.expression(0.0).unwrap();
        assert!(e.starts_with("volume='1-0.7500*") && e.ends_with(":eval=frame"));
    }

    #[test]
    fn parts_round_trip_for_approval() {
        let mut a = Project::default();
        a.clips.push(clip(5.0));
        let mut b = a.clone();
        b.export_width = 1080; b.export_height = 1920; b.ducking.enabled = true;
        b.song = Some("music.wav".into());
        for part in PARTS {
            let bytes = read_part(&b, part);
            let mut c = a.clone();
            write_part(&mut c, part, &bytes).unwrap();
            assert_eq!(read_part(&c, part), bytes);
        }
    }

    /// Coverage: every menu command, palette action and inspector section
    /// in the source is reachable through Céline's inventory.
    #[test]
    fn inventory_covers_the_editor() {
        let names: Vec<String> = FEATURES.iter().map(|f| f.name.to_lowercase()).collect();
        let required = [
            // menus
            "New project", "Open project", "Import original .lyricsproj", "Save project", "Save as", "Import media", "Autosaves",
            "Undo", "Redo", "Split at playhead", "Select all lyrics", "Preferences", "Search actions", "Inspector", "Media pool",
            "Focus viewer", "Fullscreen", "Lite preview", "Ambient animation", "Reduce interface motion", "Play / pause",
            "Go to start", "Go to end", "Back 1 second", "Forward 1 second", "Keyboard shortcuts",
            // pages
            "Media page", "Edit page", "Audio page", "Lyrics page", "Look page", "Deliver page",
            // palette
            "Add audio", "Medal clips", "Fit timeline",
            // timeline toolbar
            "Snap", "Follow playhead", "Tracks", "Join next clip", "Close video gaps", "Cinematic bars", "Beats", "Track size", "Zoom",
            // inspector sections
            "Clip position", "Clip speed", "Clip fades", "Source range", "Timed speed", "Local slow motion", "Music ducking",
            "Project audio mix", "Generate captions", "Correct lyric timing", "Shading & foreground", "Caption style presets",
            "Timed lyrics", "Customize this line", "Lyric motion", "Timed adjustments", "Motion blur", "Chroma key", "Image overlays",
            "Cinematic bars settings", "Export video", "Render queue", "Save lyrics (.srt)", "Import lyrics (.srt)",
            // preferences
            "Interface scale", "Accent colour", "Open on page", "Preview audio", "Arrow-key step", "Default Whisper model",
            "Caption language", "Caption length", "Autosave interval", "Hardware encoder", "AI model for Céline",
            // research effects
            "Grade looks", "Neon edges", "Impacts", "Velocity ramp", "Beat-synced cuts", "Text effects",
        ];
        let missing: Vec<&str> = required.iter().copied().filter(|r| !names.contains(&r.to_lowercase())).collect();
        assert!(missing.is_empty(), "not reachable through Céline: {missing:?}");
        // Every control Céline opens exists in the editor's source.
        let source = [include_str!("main.rs"), include_str!("style_panel.rs"), include_str!("lyric_panel.rs"),
            include_str!("effects.rs"), include_str!("slow.rs"), include_str!("prefs.rs"), include_str!("program_monitor.rs"),
            include_str!("viewport.rs"), include_str!("beats.rs")].concat();
        for feature in FEATURES {
            let label = match feature.how { Open(_, c) => c, Prefs(_, c) => c, _ => continue };
            assert!(source.contains(&format!("\"{label}\"")), "{} points at a missing control: {label}", feature.name);
        }
        // Every direct command is used by some feature.
        let used: Vec<String> = FEATURES.iter().filter_map(|f| if let Run(c) = f.how { Some(format!("{c:?}")) } else { None }).collect();
        for cmd in ["NewProject", "OpenProject", "ImportLegacy", "Save", "SaveAs", "ImportMedia", "ImportAudio", "AddSong", "ImportImages",
            "ImportLyrics", "ExportSrt", "Autosaves", "Medal", "Undo", "Redo", "Split", "SelectAllLyrics", "Preferences", "SearchActions",
            "ToggleInspector", "ToggleMediaPool", "FocusViewer", "Fullscreen", "LitePreview", "AmbientMotion", "ReduceMotion", "PlayPause",
            "GoStart", "GoEnd", "Back1", "Forward1", "PrevFrame", "NextFrame", "FitTimeline", "ToggleSnap", "ToggleFollow", "Tracks",
            "JoinClip", "AddCinemaBars", "Shortcuts"] {
            assert!(used.contains(&cmd.to_owned()), "{cmd} is not reachable");
        }
    }
}
