use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Serialize, Deserialize)]
pub struct Clip {
    pub path: PathBuf,
    pub name: String,
    pub source_start: f64,
    pub source_end: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_duration: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chroma_key: Option<ChromaKey>,
    pub fps: f64,
    pub width: u32,
    pub height: u32,
    pub has_audio: bool,
    /// None follows the end of the edit assembled so far (v0.6 ripple behavior).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeline_start: Option<f64>,
    #[serde(default)]
    pub track: u32,
    #[serde(default)]
    pub uid: u64,
    #[serde(default)]
    pub timeline_color: Option<[u8; 3]>,
    #[serde(default)]
    pub fade_in: f64,
    #[serde(default)]
    pub fade_out: f64,
    #[serde(default = "default_clip_speed")]
    pub speed: f64,
    #[serde(default)]
    pub muted: bool,
}

pub fn default_clip_speed() -> f64 { 1.0 }

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ChromaKey {
    pub color: [u8; 3],
    pub tolerance: f64,
    pub softness: f64,
    pub spill: f64,
    pub use_color: bool,
    pub lyric_depth_only: bool,
    pub mask: Option<ForegroundMask>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ai: Option<GameplayMatte>,
    pub(crate) matte_preview: bool,
    /// 0 = RGB distance (original), 1 = chroma (YUV, ignores brightness), 2 = hue (HSV).
    #[serde(default)]
    pub algorithm: u8,
    /// Shrinks the matte inward by this many pixels to remove fringes.
    #[serde(default)]
    pub choke: f64,
    /// Blurs the matte edge (pixels) for a softer composite.
    #[serde(default)]
    pub feather: f64,
}

impl Default for ChromaKey {
    fn default() -> Self {
        Self { color: [0, 255, 0], tolerance: 0.18, softness: 0.08, spill: 0.0,
            use_color: true, lyric_depth_only: false, mask: None, ai: None, matte_preview: false,
            algorithm: 1, choke: 0.0, feather: 0.0 }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct GameplayMatte {
    /// Stored alongside the source so moving its media folder preserves the mask.
    pub file_name: String,
    pub source_start: f64,
    pub source_end: f64,
    pub fps: f64,
}

impl GameplayMatte {
    pub fn path(&self, clip: &Clip) -> Option<PathBuf> {
        let name = std::path::Path::new(&self.file_name);
        (name.file_name()? == name.as_os_str()).then(|| clip.path.with_file_name("Sl-Envy Masks").join(name))
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ForegroundMask {
    // Left, top, right, bottom as fractions of the output frame.
    pub start: [f64; 4],
    pub end: Option<[f64; 4]>,
    pub feather: f64,
    /// Vertices in the local bounds. An empty outline uses all four corners.
    pub outline: Vec<[f64; 2]>,
}

impl Default for ForegroundMask {
    fn default() -> Self {
        Self { start: [0.15, 0.15, 0.85, 0.85], end: None, feather: 0.02, outline: Vec::new() }
    }
}

impl Clip {
    pub fn source_duration(&self) -> f64 { (self.source_end - self.source_start).max(0.0) }
    pub fn effective_speed(&self) -> f64 {
        if self.speed.is_finite() { self.speed.clamp(0.25, 2.0) } else { 1.0 }
    }
    /// Timeline length changes with the clip's playback speed. Both sound and
    /// picture paths use this value so seeking and export remain aligned.
    pub fn duration(&self) -> f64 { self.source_duration() / self.effective_speed() }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LyricKeyframe {
    pub time: f64,           // seconds relative to the beginning of the line
    pub x_pct: f32,         // absolute position in the final video frame
    pub y_pct: f32,
    pub scale_pct: f32,
    pub opacity_pct: f32,
    pub rotation_deg: f32,
    pub easing: String,     // linear, in, out, inout, hold
}

impl Default for LyricKeyframe {
    fn default() -> Self {
        Self { time: 0.0, x_pct: 50.0, y_pct: 50.0, scale_pct: 100.0,
            opacity_pct: 100.0, rotation_deg: 0.0, easing: "linear".into() }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Lyric {
    pub start: f64,
    pub end: f64,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<u8>,
    #[serde(default)]
    pub reviewed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default)]
    pub keyframes: Vec<LyricKeyframe>,
    /// Index in the project's reusable text looks. None uses the main style.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look: Option<usize>,
    #[serde(default, skip_serializing_if = "StyleOverrides::is_empty")]
    pub look_overrides: StyleOverrides,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HorizontalPosition {
    Left,
    #[default]
    Center,
    Right,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerticalPosition {
    Top,
    Middle,
    Bottom,
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub enum LyricFill {
    #[default]
    Solid,
    Gradient([u8;3], [u8;3]),
    Video(PathBuf),
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Style {
    pub fill: LyricFill,
    pub behind_subject: bool,
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
    pub uppercase: bool,
    pub outline_enabled: bool,
    pub outline: f32,
    pub outline_color: String,
    pub margin: f32,
    /// Fallback for projects saved before the vertical position control.
    pub center: bool,
    pub horizontal: HorizontalPosition,
    pub vertical: Option<VerticalPosition>,
    pub text_position_pct: Option<[f32; 2]>,
    pub white_text: bool,
    /// Empty inherits the white/black switch in older projects.
    pub text_color: String,
    pub panel_color: String,
    pub glow: bool,
    pub glow_color: String,
    /// Family name from the 2.1.1 editor's list. Arial is drawn with bundled Liberation Sans.
    pub font: String,
    /// Opacity percentages for the letter fill, the outline, the shadow and the glow.
    pub text_opacity: f32,
    pub outline_opacity: f32,
    /// Shadow distance and glow reach in the reference's 1080-pixel units; the renderer scales both.
    pub shadow: f32,
    pub shadow_opacity: f32,
    pub glow_size: f32,
    pub glow_opacity: f32,
    /// Edge softening of the letters in the reference's 1080-pixel units (0 to 6).
    pub text_blur: f32,
    /// The reference's "Letter fill %": below 100 the letters let the video show through.
    pub letter_fill: f32,
    pub white_panel: bool,
    pub caption_card: bool,
    pub card_padding_pct: f32,
    pub panel_width_pct: f32,
    pub panel_height_pct: f32,
    pub panel_opacity: f32,
    pub layout: String,
    pub animation: String,
    pub animation_seconds: f32,
    pub fade_ms: u32,
    /// The reference's "Animate each" setting: "none", "word" or "letter".
    pub reveal: String,
    /// "seq" (left to right) or "random" (a fixed scramble the preview and export share).
    pub reveal_order: String,
    /// Share of the line over which the reveal is spread, in percent.
    pub reveal_span: f32,
    /// Fade time of each word or letter, in milliseconds.
    pub reveal_fade_ms: f32,
    pub reveal_out: bool,
    /// Stackable text effects on top of the look above.
    pub fx: TextFx,
}

/// Text and lyric effects. Every one is off at its default, and any mix
/// can be stacked. All are drawn by the shared subtitle pass, so the preview
/// and the export match.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TextFx {
    /// "none", "blur_in", "scale_pop", "word_pop".
    pub entrance: String,
    /// Glow flicker like a failing neon tube, 0 to 100.
    pub flicker: f32,
    /// Glow and size pulse on each beat of the music, 0 to 100.
    pub beat_pulse: f32,
    /// Karaoke sweep: words fill with this color as they are sung.
    pub karaoke: bool,
    pub karaoke_color: String,
    /// Glitch: RGB split distance, jitter, scanlines, wave (0 to 100 each).
    pub rgb_split: f32,
    pub jitter: f32,
    pub scanlines: f32,
    pub wave: f32,
    /// "solid", "gradient" or "chrome".
    pub fill: String,
    pub gradient_top: String,
    pub gradient_bottom: String,
    /// Slow 3D turn across the line, 0 to 100.
    pub drift_3d: f32,
}

impl Default for TextFx {
    fn default() -> Self {
        Self { entrance: "none".into(), flicker: 0.0, beat_pulse: 0.0, karaoke: false, karaoke_color: "#ff4fd8".into(),
            rgb_split: 0.0, jitter: 0.0, scanlines: 0.0, wave: 0.0, fill: "solid".into(),
            gradient_top: "#ffd36e".into(), gradient_bottom: "#ff3c8e".into(), drift_3d: 0.0 }
    }
}

/// Text effect presets: (name, what it sets).
pub const TEXT_FX_PRESETS: [&str; 12] = ["Neon sign", "Karaoke", "Glitch", "Chrome", "Gradient", "Video in text",
    "Blur in", "Scale pop", "Typewriter", "Word pop", "3D drift", "Clear effects"];

impl Style {
    /// Stacks a preset onto the current style; "Clear effects" removes all.
    pub fn apply_text_fx(&mut self, name: &str) {
        let fx = &mut self.fx;
        match name {
            "Neon sign" => { self.glow = true; self.glow_size = self.glow_size.max(6.0); self.glow_opacity = 90.0; self.outline_enabled = true; self.outline = self.outline.max(2.0); fx.flicker = 35.0; }
            "Karaoke" => { fx.karaoke = true; }
            "Glitch" => { fx.rgb_split = 45.0; fx.jitter = 40.0; fx.scanlines = 35.0; }
            "Chrome" => { fx.fill = "chrome".into(); self.outline_enabled = true; self.outline = self.outline.max(2.5); self.outline_color = "#1b1d22".into(); self.shadow = self.shadow.max(2.0); }
            "Gradient" => { fx.fill = "gradient".into(); }
            "Video in text" => { self.letter_fill = 0.0; self.outline_enabled = true; self.outline = self.outline.max(4.0); self.bold = true; self.size = self.size.max(72.0); }
            "Blur in" => { fx.entrance = "blur_in".into(); }
            "Scale pop" => { fx.entrance = "scale_pop".into(); }
            "Typewriter" => { self.reveal = "letter".into(); self.reveal_order = "seq".into(); self.reveal_fade_ms = 1.0; self.reveal_span = 70.0; }
            "Word pop" => { fx.entrance = "word_pop".into(); self.reveal = "word".into(); self.reveal_order = "seq".into(); self.reveal_fade_ms = 120.0; self.reveal_span = 60.0; }
            "3D drift" => { fx.drift_3d = 50.0; }
            _ => {
                let word_pop = fx.entrance == "word_pop";
                *fx = TextFx::default();
                self.letter_fill = 100.0;
                if self.reveal == "letter" || word_pop { self.reveal = "none".into(); }
            }
        }
    }
}

impl Default for Style {
    fn default() -> Self {
        Self { fill: Default::default(), behind_subject: false, size: 52.0, bold: true, italic: false, uppercase: false, outline_enabled: true,
            outline: 2.0, outline_color: "#000000".into(), margin: 7.0, center: true,
            horizontal: HorizontalPosition::Center, vertical: None, text_position_pct: None,
            white_text: true, text_color: String::new(), panel_color: "#ffffff".into(), glow: false,
            glow_color: "#a58afe".into(), font: "Arial".into(), text_opacity: 100.0,
            outline_opacity: 100.0, shadow: 0.0, shadow_opacity: 60.0, glow_size: 4.0, glow_opacity: 75.0, text_blur: 0.0, letter_fill: 100.0,
            white_panel: false, caption_card: false, card_padding_pct: 1.2,
            panel_width_pct: 76.0, panel_height_pct: 40.0, panel_opacity: 95.0,
            layout: "normal".into(), animation: "none".into(), animation_seconds: 0.45, fade_ms: 0,
            reveal: "none".into(), reveal_order: "seq".into(), reveal_span: 60.0,
            reveal_fade_ms: 250.0, reveal_out: false, fx: TextFx::default() }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextAnchor {
    Alignment,
    Custom([f32; 2]),
}

/// The settings shared by the reference editor's reusable looks and cue
/// overrides. Omitted settings inherit the current main style.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StyleOverrides {
    pub fill: Option<LyricFill>,
    pub behind_subject: Option<bool>,
    pub outline_enabled: Option<bool>,
    pub glow: Option<bool>,
    pub glow_size: Option<f32>,
    pub font: Option<String>,
    pub size: Option<f32>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub uppercase: Option<bool>,
    pub text_color: Option<String>,
    pub outline: Option<f32>,
    pub outline_color: Option<String>,
    pub glow_color: Option<String>,
    pub margin: Option<f32>,
    pub horizontal: Option<HorizontalPosition>,
    pub vertical: Option<VerticalPosition>,
    pub anchor: Option<TextAnchor>,
    pub layout: Option<String>,
    pub animation: Option<String>,
    pub animation_seconds: Option<f32>,
    pub fade_ms: Option<u32>,
    pub reveal: Option<String>,
    pub reveal_order: Option<String>,
    pub reveal_span: Option<f32>,
    pub reveal_fade_ms: Option<f32>,
    pub reveal_out: Option<bool>,
}

impl StyleOverrides {
    pub fn is_empty(&self) -> bool { *self == Self::default() }

    fn from_style(style: &Style) -> Self {
        Self {
            fill: Some(style.fill.clone()), behind_subject: Some(style.behind_subject), outline_enabled: Some(style.outline_enabled), glow: Some(style.glow), glow_size: Some(style.glow_size),
            font: Some(style.font.clone()),
            size: Some(style.size), bold: Some(style.bold), italic: Some(style.italic),
            uppercase: Some(style.uppercase), text_color: Some(Self::resolved_color(style)),
            outline: Some(style.outline), outline_color: Some(style.outline_color.clone()),
            glow_color: Some(style.glow_color.clone()), margin: Some(style.margin),
            horizontal: Some(style.horizontal), vertical: Some(style.vertical_position()),
            anchor: None, layout: Some(style.layout.clone()), animation: Some(style.animation.clone()),
            animation_seconds: Some(style.animation_seconds), fade_ms: Some(style.fade_ms),
            reveal: Some(style.reveal.clone()), reveal_order: Some(style.reveal_order.clone()),
            reveal_span: Some(style.reveal_span), reveal_fade_ms: Some(style.reveal_fade_ms),
            reveal_out: Some(style.reveal_out),
        }
    }

    pub fn apply_to(&self, style: &mut Style) {
        macro_rules! apply_fields {
            ($($field:ident),+ $(,)?) => {
                $(if let Some(value) = &self.$field { style.$field = value.clone(); })+
            };
        }
        apply_fields!(
            fill, behind_subject, outline_enabled, glow, glow_size, font, size, bold, italic, uppercase, text_color, outline, outline_color,
            glow_color, margin, horizontal, layout, animation, animation_seconds, fade_ms,
            reveal, reveal_order, reveal_span, reveal_fade_ms, reveal_out,
        );
        if let Some(vertical) = self.vertical {
            style.vertical = Some(vertical);
            style.center = vertical == VerticalPosition::Middle;
        }
        if let Some(anchor) = &self.anchor {
            style.text_position_pct = match anchor {
                TextAnchor::Alignment => None,
                TextAnchor::Custom(point) => Some(*point),
            };
        }
    }

    /// Save edits to the effective appearance while retaining the inheritance
    /// of every untouched setting in a sparsely specified look.
    pub fn update_from_edit(&mut self, before: &Style, after: &Style) {
        macro_rules! update_fields {
            ($($field:ident),+ $(,)?) => {
                $(if before.$field != after.$field { self.$field = Some(after.$field.clone()); })+
            };
        }
        update_fields!(
            fill, behind_subject, outline_enabled, glow, glow_size, font, size, bold, italic, uppercase, outline, outline_color, glow_color,
            margin, horizontal, layout, animation, animation_seconds, fade_ms,
            reveal, reveal_order, reveal_span, reveal_fade_ms, reveal_out,
        );
        if before.text_color != after.text_color || before.white_text != after.white_text {
            self.text_color = Some(Self::resolved_color(after));
        }
        if before.vertical_position() != after.vertical_position() {
            self.vertical = Some(after.vertical_position());
        }
        if before.text_position_pct != after.text_position_pct {
            self.anchor = Some(after.text_position_pct.map_or(TextAnchor::Alignment, TextAnchor::Custom));
        }
    }

    fn resolved_color(style: &Style) -> String {
        if style.text_color.is_empty() {
            if style.white_text { "#ffffff".into() } else { "#000000".into() }
        } else {
            style.text_color.clone()
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct TextLook {
    pub name: String,
    pub settings: StyleOverrides,
}

impl Style {
    pub fn vertical_position(&self) -> VerticalPosition {
        self.vertical.unwrap_or(if self.center { VerticalPosition::Middle } else { VerticalPosition::Bottom })
    }

    /// The text alignment determines which part of the caption sits on this point.
    pub fn anchor_pct(&self) -> [f32; 2] {
        self.text_position_pct.unwrap_or_else(|| {
            let x = match self.horizontal {
                HorizontalPosition::Left => 5.0,
                HorizontalPosition::Center => 50.0,
                HorizontalPosition::Right => 95.0,
            };
            let y = match self.vertical_position() {
                VerticalPosition::Top => self.margin,
                VerticalPosition::Middle => 50.0,
                VerticalPosition::Bottom => 100.0 - self.margin,
            };
            [x, y]
        })
    }
}

/// A still image displayed on the image lane. Start/end are timeline seconds.
/// A music or sound-effect clip positioned anywhere on the audio lane.
/// Zero `length` means through the end of the timeline. Media paths are not
/// copied into native JSON project files, so keep the sources available.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioTrack {
    pub timeline_color: Option<[u8; 3]>,
    pub path: PathBuf,
    pub name: String,
    pub start: f64,
    pub source_start: f64,
    pub length: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media_duration: Option<f64>,
    pub volume: f32,
    pub speed: f64,
    pub muted: bool,
    pub fade_in: f64,
    pub fade_out: f64,
}

impl Default for AudioTrack {
    fn default() -> Self {
        Self { timeline_color: None, path: PathBuf::new(), name: "Audio".into(), start: 0.0,
            source_start: 0.0, length: 0.0, media_duration: None, volume: 0.85, speed: 1.0, muted: false,
            fade_in: 0.0, fade_out: 0.0 }
    }
}

impl AudioTrack {
    pub fn effective_speed(&self) -> f64 {
        if self.speed.is_finite() { self.speed.clamp(0.25, 2.0) } else { 1.0 }
    }

    pub fn range(&self, duration: f64) -> Option<(f64, f64)> {
        if !self.start.is_finite() || !self.length.is_finite() ||
           !self.source_start.is_finite() || self.start >= duration { return None; }
        let start = self.start.max(0.0);
        let len = if self.length > 0.0 { self.length } else { duration - start };
        let end = (start + len).min(duration);
        (end - start >= 0.01).then_some((start, end))
    }
}

/// Image motion keys are relative to the overlay start. No preview-only shader:
/// they become time expressions in the shared FFmpeg graph.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ImageKeyframe {
    pub time: f64,
    pub x_pct: f32,
    pub y_pct: f32,
    pub width_pct: f32,
    pub opacity_pct: f32,
    pub rotation_offset: f64,
    pub easing: String,
}

impl Default for ImageKeyframe {
    fn default() -> Self {
        Self { time: 0.0, x_pct: 50.0, y_pct: 50.0,
            width_pct: 24.0, opacity_pct: 100.0, rotation_offset: 0.0, easing: "linear".into() }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ImageOverlay {
    pub path: PathBuf,
    pub name: String,
    pub start: f64,
    pub end: f64,
    pub x_pct: f32,
    pub y_pct: f32,
    pub width_pct: f32,
    pub opacity: f32,
    pub rotation: f64,
    pub fade_ms: f64,
    pub blur: f64,
    pub keyframes: Vec<ImageKeyframe>,
}

impl Default for ImageOverlay {
    fn default() -> Self {
        Self { path: PathBuf::new(), name: "Image".into(), start: 0.0, end: 3.0,
            x_pct: 50.0, y_pct: 50.0, width_pct: 24.0, opacity: 100.0, rotation: 0.0, fade_ms: 0.0, blur: 0.0,
            keyframes: Vec::new() }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct CinematicBars {
    pub height_pct: f32,
    pub mode: String,       // static | enter | exit | enter_exit | close | open
    pub start: f64,
    pub end: f64,
    pub enter_seconds: f32,
    pub exit_seconds: f32,
}

impl CinematicBars {
    pub fn closes_to_center(&self) -> bool {
        matches!(self.mode.as_str(), "close" | "open")
    }

    pub fn range(&self, duration: f64) -> Option<(f64, f64)> {
        if self.height_pct <= 0.0 && !self.closes_to_center() { return None; }
        let start = self.start.max(0.0);
        let end = if self.end > start + 0.01 { self.end.min(duration) } else { duration };
        (end - start >= 0.01).then_some((start, end))
    }
}

impl Default for CinematicBars {
    fn default() -> Self {
        Self { height_pct: 0.0, mode: "static".into(), start: 0.0, end: 0.0,
            enter_seconds: 1.2, exit_seconds: 1.2 }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Project {
    pub name: String,
    pub clips: Vec<Clip>,
    pub song: Option<PathBuf>,
    pub song_duration: Option<f64>,
    pub end_at_audio: bool,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub detected_beats: std::collections::BTreeMap<PathBuf, Vec<f64>>,
    pub song_color: Option<[u8; 3]>,
    pub next_media_color: u32,
    pub song_volume: f32,
    pub audio_tracks: Vec<AudioTrack>,
    /// Mix source-gameplay sound underneath music tracks. Defaults off when
    /// music exists, preserving v0.4's replace-audio behavior.
    pub mix_game_audio: bool,
    pub show_video: bool,
    pub show_audio: bool,
    pub show_lyrics: bool,
    pub lock_lyrics: bool,
    pub show_images: bool,
    pub mute_video: bool,
    pub mute_audio: bool,
    pub lyrics: Vec<Lyric>,
    pub style: Style,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub text_looks: Vec<TextLook>,
    pub motion_blur: bool,
    pub motion_samples: u32,
    pub shutter_angle: Option<f64>,
    pub smooth_shutter: bool,
    pub bars: CinematicBars,
    pub cinematic_bars: Vec<CinematicBars>,
    pub video_effects: crate::effects::VideoEffects,
    pub slows: Vec<crate::slow::Range>,
    pub slow_mode: String,
    pub adjustments: Vec<crate::effects::Adjustment>,
    pub show_adjustments: bool,
    pub images: Vec<ImageOverlay>,
    pub fps: f64,
    pub export_width: u32,
    pub export_height: u32,
    /// Music ducking: music and sound tracks dip under dialogue ranges.
    pub ducking: Ducking,
}

/// Lowers music and sound tracks during the given timeline ranges (usually
/// dialogue). Stored as plain ranges so it stays editable after Céline adds it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ducking {
    pub enabled: bool,
    /// Music gain inside a range, 0..1 (0.25 is about -12 dB).
    pub level: f32,
    /// Ramp in and out, seconds.
    pub ramp: f64,
    pub ranges: Vec<[f64; 2]>,
}

impl Default for Ducking {
    fn default() -> Self { Self { enabled: false, level: 0.25, ramp: 0.25, ranges: Vec::new() } }
}

impl Ducking {
    /// Merged, sorted ranges: close neighbours become one dip.
    pub fn merged(&self) -> Vec<[f64; 2]> {
        let mut ranges: Vec<[f64; 2]> = self.ranges.iter().copied()
            .filter(|[a, b]| a.is_finite() && b.is_finite() && b > a).collect();
        ranges.sort_by(|x, y| x[0].total_cmp(&y[0]));
        let gap = self.ramp.max(0.0) * 2.0 + 0.3;
        let mut out: Vec<[f64; 2]> = Vec::new();
        for r in ranges {
            match out.last_mut() { Some(last) if r[0] - last[1] <= gap => last[1] = last[1].max(r[1]), _ => out.push(r) }
        }
        out
    }

    /// FFmpeg volume expression for a chain whose t = timeline - offset.
    pub fn expression(&self, offset: f64) -> Option<String> {
        if !self.enabled { return None; }
        let ranges = self.merged();
        if ranges.is_empty() { return None; }
        let ramp = self.ramp.clamp(0.02, 2.0);
        let depth = 1.0 - f64::from(self.level.clamp(0.0, 1.0));
        let mut dip = String::from("0");
        for [a, b] in ranges.into_iter().take(160) {
            let (a, b) = (a - offset, b - offset);
            dip = format!("max({dip},clip(min((t-{:.4})/{ramp:.4},({:.4}-t)/{ramp:.4}),0,1))", a - ramp, b + ramp);
        }
        Some(format!("volume='1-{depth:.4}*{dip}':eval=frame"))
    }
}

impl Default for Project {
    fn default() -> Self {
        Self {
            name: "Untitled Edit".into(), clips: vec![], song: None, song_duration: None, end_at_audio: true, detected_beats: Default::default(), song_color: None, next_media_color: 0,
            song_volume: 1.0, audio_tracks: vec![], mix_game_audio: false,
            show_video: true, show_audio: true, show_lyrics: true, lock_lyrics: false, show_images: true,
            mute_video: false, mute_audio: false,
            lyrics: vec![], style: Style::default(), text_looks: Vec::new(),
            motion_blur: false, motion_samples: 3, shutter_angle: None, smooth_shutter: false,
            slows: Vec::new(), slow_mode: "flow".into(), video_effects: Default::default(), adjustments: Vec::new(), show_adjustments: true,
            bars: CinematicBars::default(), cinematic_bars: Vec::new(), images: vec![], fps: 60.0, export_width: 1920, export_height: 1080, ducking: Ducking::default(),
        }
    }
}

impl Project {
    pub fn add_text_look(&mut self) -> usize {
        let index = self.text_looks.len();
        let next = (1..).find(|n| !self.text_looks.iter().any(|look| look.name == format!("Look {n}"))).unwrap();
        self.text_looks.push(TextLook {
            name: format!("Look {next}"),
            settings: StyleOverrides::from_style(&self.style),
        });
        // A manually edited or newer project can reference a missing look.
        // Creating a new look should leave these cues on the main style.
        for lyric in &mut self.lyrics {
            if lyric.look.is_some_and(|look| look >= index) { lyric.look = None; }
        }
        index
    }

    pub fn remove_text_look(&mut self, index: usize) -> bool {
        if index >= self.text_looks.len() { return false; }
        self.text_looks.remove(index);
        for lyric in &mut self.lyrics {
            lyric.look = match lyric.look {
                Some(look) if look == index => None,
                Some(look) if look > index => Some(look - 1),
                other => other,
            };
        }
        true
    }

    pub fn text_look_style(&self, index: usize) -> Option<Style> {
        let look = self.text_looks.get(index)?;
        let mut style = self.style.clone();
        look.settings.apply_to(&mut style);
        Some(style)
    }

    pub fn lyric_style(&self, lyric: &Lyric) -> Style {
        let mut style = lyric.look.and_then(|index| self.text_look_style(index))
            .unwrap_or_else(|| self.style.clone());
        lyric.look_overrides.apply_to(&mut style);
        style
    }

    pub fn reset_text_positions(&mut self) -> bool {
        let mut changed = self.style.text_position_pct.take().is_some();
        for look in &mut self.text_looks {
            changed |= look.settings.anchor.take().is_some();
        }
        for lyric in &mut self.lyrics {
            changed |= lyric.look_overrides.anchor.take().is_some();
        }
        changed
    }

    pub fn music_enabled(&self) -> bool { self.show_audio && !self.mute_audio }
    pub fn source_audio_enabled(&self) -> bool {
        self.show_video && !self.mute_video && (self.mix_game_audio ||
            (self.song.is_none() && self.audio_tracks.iter().all(|track| track.muted)))
    }
    pub fn clip_starts(&self) -> impl Iterator<Item = f64> + '_ {
        self.clips.iter().scan(0.0_f64, |tail, clip| {
            let start = clip.timeline_start.filter(|s| s.is_finite()).unwrap_or(*tail).max(0.0);
            *tail = (*tail).max(start + clip.duration());
            Some(start)
        })
    }

    pub fn assign_media_colors(&mut self) {
        let colors = self.clips.iter_mut().map(|clip| &mut clip.timeline_color)
            .chain(self.audio_tracks.iter_mut().map(|track| &mut track.timeline_color))
            .chain(self.song.is_some().then_some(&mut self.song_color));
        let mut used = std::collections::HashSet::new();
        let mut unassigned = Vec::new();
        for color in colors {
            if !color.is_some_and(|rgb| used.insert(rgb)) {
                unassigned.push(color);
            }
        }
        for color in unassigned {
            loop {
                let ordinal = self.next_media_color;
                self.next_media_color = ordinal.wrapping_add(1);
                let hue = (0.73 + ordinal as f64 * 0.618_033_988_75).fract() as f32;
                let brightness = 0.92 - (ordinal / 12 % 4) as f32 * 0.09;
                let rgba = eframe::egui::Color32::from(eframe::egui::ecolor::Hsva::new(hue, 0.54, brightness, 1.0));
                let rgb = [rgba.r(), rgba.g(), rgba.b()];
                if used.insert(rgb) {
                    *color = Some(rgb);
                    break;
                }
            }
        }
    }

    pub fn video_duration(&self) -> f64 {
        self.clips.iter().zip(self.clip_starts()).map(|(clip, start)| start + clip.duration())
            .filter(|end| end.is_finite()).fold(0.0, f64::max)
    }

    /// Editing keeps the original media ranges even when output ends earlier.
    pub fn full_duration(&self) -> f64 {
        let video = self.video_duration();
        self.lyrics.iter().map(|line| line.end)
            .chain(self.images.iter().map(|image| image.end))
            .chain(self.audio_tracks.iter().filter(|track| track.length > 0.0)
                .map(|track| track.start + track.length))
            .chain(self.song_duration.filter(|_| self.song.is_some()))
            .filter(|end| end.is_finite()).fold(video, f64::max)
    }

    pub fn media_end(&self) -> f64 {
        let song = self.song_duration.filter(|seconds| self.song.is_some()
            && seconds.is_finite() && *seconds > 0.0);
        self.audio_tracks.iter().filter(|track| track.length > 0.0)
            .filter_map(|track| track.range(f64::MAX).map(|(_, end)| end))
            .chain(song)
            .fold(self.video_duration(), f64::max)
    }

    /// Preview, sound, and export stop at the last placed video or audio item.
    pub fn duration(&self) -> f64 {
        if self.end_at_audio {
            let end = self.media_end();
            if end > 0.0 { return end; }
        }
        self.full_duration()
    }

    /// Restrict overlay times to the available timeline, avoiding invalid FFmpeg expressions.
    pub fn image_range(&self, image: &ImageOverlay) -> Option<(f64, f64)> {
        let start = image.start.max(0.0);
        let end = image.end.min(self.duration());
        (end - start >= 0.01).then_some((start, end))
    }

    pub fn cinema_layers(&self) -> impl Iterator<Item = &CinematicBars> {
        std::iter::once(&self.bars).chain(&self.cinematic_bars)
    }

    pub fn cinema_mut(&mut self, index: usize) -> Option<&mut CinematicBars> {
        if index == 0 { Some(&mut self.bars) } else { self.cinematic_bars.get_mut(index - 1) }
    }

    pub fn bar_range(&self) -> Option<(f64, f64)> {
        self.bars.range(self.duration())
    }

    pub fn clip_at(&self, at: f64) -> Option<(usize, f64)> {
        self.paint_order().into_iter().rev().find_map(|(i, start)| {
            let clip = &self.clips[i];
            (at >= start && at < start + clip.duration()).then_some(
                (i, clip.source_start + (at - start) * clip.effective_speed()))
        })
    }

    /// Python 2.1.1 gives track zero priority, then the latest start and greatest UID.
    pub fn paint_order(&self) -> Vec<(usize, f64)> {
        let mut order: Vec<_> = self.clip_starts().enumerate().collect();
        order.sort_by(|&(a, sa), &(b, sb)| self.clips[b].track.cmp(&self.clips[a].track)
            .then_with(|| sa.total_cmp(&sb))
            .then_with(|| self.clips[a].uid.cmp(&self.clips[b].uid))
            .then_with(|| b.cmp(&a)));
        order
    }

    /// Disjoint audible intervals for each clip in its own timeline seconds.
    pub fn audible_intervals(&self) -> Vec<Vec<(f64, f64)>> {
        let order = self.paint_order();
        let mut boundaries: Vec<f64> = order.iter().flat_map(|&(i, at)| [at, at + self.clips[i].duration()]).collect();
        boundaries.sort_by(f64::total_cmp);
        boundaries.dedup();
        let mut spans = vec![Vec::<(f64, f64)>::new(); self.clips.len()];
        for pair in boundaries.windows(2) {
            let (from, to) = (pair[0], pair[1]);
            if let Some(&(i, at)) = order.iter().rev().find(|&&(i, at)| at <= from && at + self.clips[i].duration() >= to) {
                let clips = &mut spans[i];
                if let Some(last) = clips.last_mut().filter(|last| last.1 == from - at) {
                    last.1 = to - at;
                } else { clips.push((from - at, to - at)); }
            }
        }
        spans
    }

    pub fn lyric_at(&self, at: f64) -> Option<&Lyric> {
        self.lyrics.iter().find(|line| line.start <= at && line.end > at)
    }

    pub fn split_at(&mut self, at: f64) -> bool {
        self.clip_at(at).is_some_and(|(index, _)| self.split_clip_at(index, at))
    }

    pub fn split_clip_at(&mut self, index: usize, at: f64) -> bool {
        let start = self.clip_starts().nth(index);
        if let Some(start) = start {
            let i = index;
            let source_at = self.clips[i].source_start + (at - start) * self.clips[i].effective_speed();
            let clip = &self.clips[i];
            if source_at - clip.source_start < 0.08 || clip.source_end - source_at < 0.08 {
                return false;
            }
            let mut right = self.clips[i].clone();
            if right.timeline_start.is_some() {
                right.timeline_start = Some(at);
            }
            right.source_start = source_at;
            right.timeline_color = None;
            right.fade_in=0.0;
            self.clips[i].fade_out=0.0;
            self.clips[i].source_end = source_at;
            self.clips.insert(i+1, right);
            true
        } else { false }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repeated_media_imports_get_stable_distinct_colors() {
        let mut project: Project = serde_json::from_str(r#"{
            "audio_tracks":[{"path":"song.wav","length":5.0},{"path":"song.wav","length":5.0}],
            "song":"song.wav"
        }"#).unwrap();
        project.assign_media_colors();
        let first = project.audio_tracks[0].timeline_color.unwrap();
        let second = project.audio_tracks[1].timeline_color.unwrap();
        let song = project.song_color.unwrap();
        assert_ne!(first, second);
        assert_ne!(first, song);
        assert_ne!(second, song);
        let mut reopened: Project = serde_json::from_str(&serde_json::to_string(&project).unwrap()).unwrap();
        reopened.audio_tracks.remove(1);
        reopened.audio_tracks.push(AudioTrack { path: "song.wav".into(), ..Default::default() });
        reopened.assign_media_colors();
        assert_eq!(reopened.audio_tracks[0].timeline_color, Some(first));
        assert!(![first, second, song].contains(&reopened.audio_tracks[1].timeline_color.unwrap()));
    }
    #[test]
    fn legacy_projects_keep_defaults() {
        let old = r#"{"name":"Older","clips":[],"motion_blur":false,"fps":60.0,"export_width":1920,"export_height":1080}"#;
        let project: Project = serde_json::from_str(old).unwrap();
        assert_eq!(project.images.len(), 0);
        assert_eq!(project.style.animation, "none");
        assert_eq!(project.motion_samples, 3);
        assert!(project.audio_tracks.is_empty());
        assert_eq!(project.song_volume, 1.0);
        assert!(!project.mix_game_audio);
    }
    #[test]
    fn reusable_text_looks_round_trip_and_follow_deletions() {
        let mut project: Project = serde_json::from_str(r#"{
            "lyrics":[{"start":0,"end":1,"text":"first"},{"start":1,"end":2,"text":"second"}]
        }"#).unwrap();
        assert!(project.lyrics.iter().all(|line| line.look.is_none() && line.look_overrides.is_empty()));
        project.style.text_position_pct = Some([25.0, 70.0]);
        let first = project.add_text_look();
        project.lyrics[0].look = Some(first);
        assert_eq!(project.lyric_style(&project.lyrics[0]).anchor_pct(), [25.0, 70.0]);
        let second = project.add_text_look();
        project.lyrics[1].look = Some(second);
        project.text_looks[second].settings.size = Some(80.0);
        let before = project.text_look_style(second).unwrap();
        let mut after = before.clone();
        after.text_position_pct = None;
        project.text_looks[second].settings.update_from_edit(&before, &after);
        project.lyrics[1].look_overrides.anchor = Some(TextAnchor::Custom([98.0, 11.0]));
        assert_eq!(project.text_look_style(second).unwrap().text_position_pct, None);

        let mut restored: Project = serde_json::from_slice(&serde_json::to_vec(&project).unwrap()).unwrap();
        assert_eq!(restored.lyric_style(&restored.lyrics[1]).anchor_pct(), [98.0, 11.0]);
        assert!(restored.remove_text_look(first));
        assert_eq!(restored.lyrics[0].look, None);
        assert_eq!(restored.lyrics[1].look, Some(0));
        assert_eq!(restored.lyric_style(&restored.lyrics[1]).size, 80.0);
        assert!(restored.reset_text_positions());
        assert_eq!(restored.lyric_style(&restored.lyrics[1]).anchor_pct(), [50.0, 50.0]);
        assert!(!restored.reset_text_positions());
    }
    #[test]
    fn old_clips_default_to_normal_speed_and_sound() {
        let json = r#"{"path":"example.mp4","name":"Example","source_start":0.0,"source_end":4.0,"fps":30.0,"width":640,"height":360,"has_audio":true}"#;
        let clip: Clip = serde_json::from_str(json).unwrap();
        assert_eq!(clip.speed, 1.0);
        assert!(!clip.muted);
        assert!((clip.duration() - 4.0).abs() < 1e-6);
    }
    #[test]
    fn slowed_clip_timeline_and_split_are_exact() {
        let mut project = Project::default();
        project.clips.push(Clip { path:"slow.mp4".into(), name:"Slow".into(),
            source_start:1.0,media_duration: None, chroma_key: None, source_end:3.0,fps:60.0,width:640,height:360,
            timeline_start: None, track: 0, uid: 0, timeline_color: None, fade_in: 0.0, fade_out: 0.0, has_audio:true,speed:0.5,muted:false });
        assert!((project.duration() - 4.0).abs() < 1e-6);
        assert!(project.split_at(2.0));
        assert!((project.clips[0].source_end - 2.0).abs() < 1e-6);
        assert!((project.clips[1].source_start - 2.0).abs() < 1e-6);
        assert!((project.duration() - 4.0).abs() < 1e-6);
    }
    #[test]
    fn audio_track_clips_to_timeline() {
        let a = AudioTrack { start: 1.0, length: 4.0, ..Default::default() };
        assert_eq!(a.range(3.0), Some((1.0,3.0)));
        assert_eq!(AudioTrack { start: 4.0, ..Default::default() }.range(3.0),None);
        assert_eq!(AudioTrack { start: 1.0, ..Default::default() }.range(3.0),Some((1.0,3.0)));
    }
    #[test]
    fn split_keeps_duration() {
        let mut p = Project::default();
        p.clips.push(Clip {path:"example.mp4".into(), name:"Example".into(), source_start:2.0, source_end:7.0, media_duration:None, chroma_key: None, fps:140.0, width:1920,height:1080,timeline_start: None, track: 0, uid: 0, timeline_color: None, fade_in: 0.0, fade_out: 0.0, has_audio:true,speed:1.0,muted:false});
        assert!(p.split_at(1.5));
        assert_eq!(p.clips.len(),2);
        assert!((p.duration()-5.0).abs()<0.00001);
        assert!((p.clips[1].source_start-3.5).abs()<0.00001);
    }
}

#[cfg(test)]
mod timeline_update_tests {
    use super::*;

    fn fixture() -> Project {
        serde_json::from_value(serde_json::json!({
            "clips": [
                {"path":"a.mp4","name":"a","source_start":0,"source_end":10,"fps":30,"width":64,"height":64,"has_audio":true,"timeline_start":0,"track":1},
                {"path":"b.mp4","name":"b","source_start":1,"source_end":3,"fps":30,"width":64,"height":64,"has_audio":false,"timeline_start":2,"track":0}
            ],
            "audio_tracks": [{"path":"song.wav","start":1,"length":4}]
        })).unwrap()
    }

    #[test]
    fn output_ends_at_last_placed_media_and_preserves_edit_ranges() {
        let mut p = fixture();
        assert_eq!(p.duration(),10.0);
        p.audio_tracks.push(AudioTrack { start:4.0,length:8.0,muted:true,..Default::default() });
        assert_eq!(p.duration(),12.0);
        p.mute_audio = true;
        assert_eq!(p.duration(),12.0);
        p.clips[0].timeline_start = Some(15.0);
        assert_eq!(p.duration(),25.0);
        p.audio_tracks.clear();
        p.clips.clear();
        p.song = Some("main.wav".into());
        p.song_duration = Some(7.0);
        p.lyrics.push(serde_json::from_value(serde_json::json!({
            "start":7.0,"end":20.0,"text":"Trailing cue"
        })).unwrap());
        assert_eq!(p.duration(),7.0);
        let reopened: Project = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(reopened.duration(),7.0);
        p.end_at_audio = false;
        assert_eq!(p.duration(),20.0);
    }

    #[test]
    fn split_targets_selected_overlapping_clip_and_preserves_other_layers() {
        let mut p = fixture();
        assert_eq!(p.clip_at(3.0).map(|(i,_)|i),Some(1));
        assert!(p.split_clip_at(0,3.0));
        assert_eq!(p.clips.len(),3);
        assert_eq!(p.clips[0].source_end,3.0);
        assert_eq!(p.clips[1].timeline_start,Some(3.0));
        assert_eq!(p.clips[2].source_start,1.0);
        assert_eq!(p.clips[2].timeline_start,Some(2.0));
    }
}

