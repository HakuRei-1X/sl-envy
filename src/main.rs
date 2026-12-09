#![cfg_attr(windows, windows_subsystem = "windows")]
//! Sl-Envy native Windows editor foundation. No HTML, WebView, or local server.
use sl_envy_engine::{clip_edit, export, fonts, keyframe, legacy, media, model, render, srt, storage};
#[cfg(windows)]
use sl_envy_engine::process_job;
use audio::AudioUi;
use beats::MarksUi;
use effects::VideoEffectsUi;
use encoding::SettingsUi;
mod audio;
mod assistant;
mod beats;
mod encoding;
mod library;
mod lesbia_bust;
mod medal_preview;
mod track_dialog;
mod effects;
mod player;
mod preview_proxy;
#[cfg(windows)]
mod source_preview;
mod program_monitor;
#[cfg(windows)]
mod startup;
mod prefs;
mod blobs;
mod recovery;
mod slow;
mod transcribe;
mod viewport;
mod timeline_wave;
mod palette;
mod lyric_panel;
mod lyric_selection;
mod style_panel;
mod caption_canvas;
mod chroma_editor;
mod gameplay_ai;
mod workspace_ui;
mod bar_edit;
mod timeline_edit;
mod filmstrip;
mod waveform;
mod celine;

use eframe::egui::{self, Color32, ColorImage, RichText, TextureHandle, TextureOptions};
use workspace_ui::asset_icon;
use model::{Clip, Project};
use std::{collections::VecDeque, fs, path::PathBuf,
    sync::mpsc::{self, Receiver, Sender}, time::{Duration, Instant}};

// Studio palette: graded cool grays so docks, headers and the viewer read as
// separate layers, plus one signature "envy jade" accent() for focus and selection.
const BG: Color32 = Color32::from_rgb(17, 18, 21);
const PANEL: Color32 = Color32::from_rgb(30, 31, 36);
const HEADER: Color32 = Color32::from_rgb(38, 40, 46);
const SEAM: Color32 = Color32::from_rgb(9, 9, 11);
const BORDER: Color32 = Color32::from_rgb(58, 61, 69);
/// Accent colour, switchable in Preferences.
static ACCENT_RGB: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x6E263D);
/// The accent lifted to a readable lightness, for text, thin lines and
/// markers on the dark panels (a deep accent such as wine stays exact in fills).
fn accent_ink() -> Color32 {
    let a = accent();
    let lum = 0.2126 * a.r() as f32 + 0.7152 * a.g() as f32 + 0.0722 * a.b() as f32;
    if lum >= 150.0 { a } else { a.lerp_to_gamma(Color32::WHITE, ((150.0 - lum) / (255.0 - lum)).clamp(0.0, 0.85)) }
}
fn accent() -> Color32 { let v = ACCENT_RGB.load(std::sync::atomic::Ordering::Relaxed); Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8) }
fn set_accent(color: Color32) { ACCENT_RGB.store(u32::from(color.r()) << 16 | u32::from(color.g()) << 8 | u32::from(color.b()), std::sync::atomic::Ordering::Relaxed); }
const TEXT: Color32 = Color32::from_rgb(224, 226, 232);
const TEXT_DIM: Color32 = Color32::from_rgb(140, 145, 156);
/// One short ease for hovers, presses and selection changes. Snappy, never bouncy.
const INTERFACE_ANIMATION_SECONDS: f32 = 0.13;

#[derive(PartialEq, Eq, Clone, Copy, Hash, Debug)]
enum Inspector { Media, Edit, Audio, Lyrics, Style, Animate, VideoFx, Image, Export }

const STEPS: [(Inspector, &str); 6] = [
    (Inspector::Media, "Project & Media"),
    (Inspector::Edit, "Edit"),
    (Inspector::Audio, "Audio"),
    (Inspector::Lyrics, "Lyrics"),
    (Inspector::Style, "Look & Motion"),
    (Inspector::Export, "Export"),
];

/// Short page names for the bottom page switcher and the Workspace menu.
const PAGES: [(Inspector, &str); 6] = [
    (Inspector::Media, "Media"),
    (Inspector::Edit, "Edit"),
    (Inspector::Audio, "Audio"),
    (Inspector::Lyrics, "Lyrics"),
    (Inspector::Style, "Look"),
    (Inspector::Export, "Deliver"),
];

const LOOK_SECTIONS: [(Inspector, &str); 4] = [
    (Inspector::Style, "Lyric style"),
    (Inspector::Animate, "Lyric motion"),
    (Inspector::VideoFx, "Video"),
    (Inspector::Image, "Overlays"),
];

impl Inspector {
    fn step(self) -> Inspector {
        match self {
            Self::Animate | Self::VideoFx | Self::Image => Self::Style,
            other => other,
        }
    }

    fn has_timeline(self) -> bool {
        !matches!(self, Self::Media | Self::Export)
    }
}

struct ExportHistory {
    path: PathBuf,
    outcome: String,
    retry: Option<export::ExportRequest>,
}

struct SongProbe {
    generation: u64,
    path: PathBuf,
    receiver: Receiver<Result<f64, String>>,
}

struct NativeEditor {
    celine: celine::Celine,
    chat: assistant::Chat,
    project: Project,
    lyrics_tool: transcribe::LyricsTool,
    logo: TextureHandle,
    media_search: String,
    media_filter: usize,
    preview_scale: f32,
    frame_times: VecDeque<Instant>,
    history: storage::History,
    recoveries: recovery::Manager,
    show_inspector: bool,
    edit_media_bin: Option<bool>,
    show_actions: bool,
    action_query: String,
    action_index: usize,
    show_keys: bool,
    recovered_from: Option<PathBuf>,
    player: player::VideoPlayer,
    audio: audio::AudioPreview,
    pending_play: bool,
    awaiting_first_frame: bool,
    awaiting_still: bool,
    scrubbing: bool,
    scrub_resume: bool,
    seek_pending: Option<(Instant,bool)>,
    quick_lyric: Option<caption_canvas::QuickLyric>,
    frame: Option<TextureHandle>,
    key_view: Option<(usize, chroma_editor::KeyView)>,
    mask_points: Vec<[f64; 2]>,
    gameplay_job: Option<gameplay_ai::Job>,
    ai_full_rate: bool,
    key_pixels: Option<std::sync::Arc<ColorImage>>,
    frame_at: f64,
    frame_source: Option<player::FrameSource>,
    preview_panel: Option<[usize; 2]>,
    still_target: Option<(usize, usize)>,
    idle_refine_at: Option<Instant>,
    library: library::Library,
    timeline_view: viewport::TimelineView,
    timeline_wave: timeline_wave::TimelineWave,
    preview_bust: lesbia_bust::LesbiaBust,
    beat_markers: beats::BeatMarkers,
    filmstrips:filmstrip::Filmstrips,
    waves:waveform::Waveforms,
    video_lane_height:f32,
    audio_lane_height: f32,
    selected_cinema: usize,
    copied_clip: Option<Clip>,
    song_probe: Option<SongProbe>,
    track_dialog: track_dialog::Dialog,
    focus_preview: bool,
    playhead: f64,
    playing: bool,
    played_from: f64,
    played_at: Instant,
    lite_mode: bool,
    #[cfg(windows)]
    startup: startup::Splash,
    reduce_motion: bool,
    ambient_motion: bool,
    inspector: Inspector,
    selected_clip: Option<usize>,
    lyric_selection: lyric_selection::Selection,
    lyric_filter: usize,
    lyric_scroll_to: Option<usize>,
    lyric_review_end: Option<f64>,
    editing_look: Option<usize>,
    selected_image: Option<usize>,
    selected_audio: Option<usize>,
    export_progress: Option<f32>,
    export_events: Option<Receiver<export::ExportEvent>>,
    export_queue: VecDeque<export::ExportRequest>,
    export_running: Option<export::ExportRequest>,
    export_cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    export_finished: VecDeque<ExportHistory>,
    import_tx: Sender<(u64, Result<Clip, String>)>,
    import_rx: Receiver<(u64, Result<Clip, String>)>,
    import_generation: u64,
    status: String,
    fullscreen: bool,
    fullscreen_preview: bool,
    input_project: Option<PathBuf>,
    hardware_export: bool,
    export_settings: encoding::Settings,
    deferred_preview: Option<Instant>,
    /// True for Design edits: wait for the mouse release. Scrubs stay live.
    defer_until_release: bool,
    dropped_videos: Vec<PathBuf>,
    legacy_tx: Sender<(u64, Result<legacy::ImportReport, String>)>,
    legacy_rx: Receiver<(u64, Result<legacy::ImportReport, String>)>,
    legacy_notices: Vec<String>,
    show_legacy_notices: bool,
    prefs: prefs::Prefs,
    prefs_window: prefs::PrefsWindow,
    idle_blobs: blobs::Blobs,
}

fn edit_color(ui: &mut egui::Ui, label: &str, color: &mut String, fallback: [u8; 3]) -> bool {
    let mut rgb = egui::Color32::from_hex(color).map(|c| [c.r(), c.g(), c.b()]).unwrap_or(fallback);
    let changed = ui.horizontal(|ui| {
        ui.label(label);
        ui.color_edit_button_srgb(&mut rgb).changed()
    }).inner;
    if changed {
        *color = format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2]);
    }
    changed
}

impl NativeEditor {
    fn new(ctx: &egui::Context) -> Self {
        ctx.set_theme(egui::ThemePreference::Dark);
        ctx.set_visuals(egui::Visuals::dark());
        #[cfg(windows)]
        if let Some(directory) = std::env::var_os("WINDIR") {
            let directory = PathBuf::from(directory).join("Fonts");
            let mut definitions = egui::FontDefinitions::default();
            for (file, name, family) in [
                ("segoeui.ttf", "Segoe UI", egui::FontFamily::Proportional),
                ("SegUIVar.ttf", "Segoe UI Variable", egui::FontFamily::Proportional),
                ("CascadiaMono.ttf", "Cascadia Mono", egui::FontFamily::Monospace),
            ] {
                if let Ok(bytes) = fs::read(directory.join(file)) {
                    definitions.font_data.insert(name.into(), egui::FontData::from_owned(bytes).into());
                    definitions.families.entry(family).or_default().insert(0, name.into());
                }
            }
            ctx.set_fonts(definitions);
        }
        let mut style = (*ctx.style()).clone();
        for (text_style, size) in [(egui::TextStyle::Heading, 15.0), (egui::TextStyle::Body, 13.0),
            (egui::TextStyle::Button, 13.0), (egui::TextStyle::Small, 11.0)] {
            style.text_styles.insert(text_style, egui::FontId::proportional(size));
        }
        // Dense, desktop-editor metrics: more of the edit fits on screen.
        style.spacing.interact_size = egui::vec2(40.0, 26.0);
        style.spacing.combo_height = 300.0;
        style.spacing.slider_width = 96.0;
        style.spacing.slider_rail_height = 3.0;
        style.visuals.handle_shape = egui::style::HandleShape::Circle;
        style.visuals.window_fill = PANEL;
        style.visuals.window_stroke = egui::Stroke::new(1.0_f32, BORDER);
        style.visuals.window_corner_radius = egui::CornerRadius::same(6);
        style.visuals.menu_corner_radius = egui::CornerRadius::same(4);
        style.visuals.window_shadow = egui::Shadow { offset: [0, 6], blur: 18, spread: 0, color: Color32::from_black_alpha(150) };
        style.visuals.popup_shadow = egui::Shadow { offset: [0, 4], blur: 12, spread: 0, color: Color32::from_black_alpha(140) };
        style.visuals.panel_fill = PANEL;
        style.visuals.extreme_bg_color = BG;
        style.visuals.code_bg_color = BG;
        style.visuals.override_text_color = Some(TEXT);
        style.visuals.weak_text_color = Some(TEXT_DIM);
        style.visuals.faint_bg_color = HEADER;
        style.visuals.collapsing_header_frame = true;
        style.visuals.slider_trailing_fill = true;
        style.visuals.hyperlink_color = accent_ink();
        style.visuals.striped = true;
        style.spacing.item_spacing = egui::vec2(6.0, 5.0);
        style.spacing.button_padding = egui::vec2(9.0, 4.0);
        style.spacing.menu_margin = egui::Margin::same(5);
        style.spacing.window_margin = egui::Margin::same(10);
        style.interaction.show_tooltips_only_when_still = true;
        style.interaction.tooltip_delay = 0.45;
        style.interaction.tooltip_grace_time = 0.0;
        style.visuals.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0_f32, SEAM);
        style.visuals.widgets.noninteractive.bg_fill = PANEL;
        style.visuals.widgets.noninteractive.weak_bg_fill = HEADER;
        style.visuals.widgets.inactive.bg_fill = Color32::from_rgb(44, 46, 53);
        style.visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(40, 42, 48);
        style.visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1.0_f32, Color32::from_rgb(54, 57, 65));
        style.visuals.selection.bg_fill = Color32::from_rgb(34, 96, 72);
        style.visuals.selection.stroke = egui::Stroke::new(1.0_f32, accent());
        for state in [&mut style.visuals.widgets.noninteractive, &mut style.visuals.widgets.inactive,
            &mut style.visuals.widgets.active, &mut style.visuals.widgets.hovered, &mut style.visuals.widgets.open] {
            state.corner_radius = egui::CornerRadius::same(3);
            state.expansion = 0.0;
        }
        style.visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(52, 55, 63);
        style.visuals.widgets.hovered.bg_fill = Color32::from_rgb(52, 55, 63);
        style.visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.0_f32, Color32::from_rgb(92, 97, 110));
        style.visuals.widgets.active.weak_bg_fill = Color32::from_rgb(60, 64, 73);
        style.visuals.widgets.active.bg_fill = Color32::from_rgb(60, 64, 73);
        style.visuals.widgets.active.bg_stroke.color = accent();
        style.visuals.widgets.open.weak_bg_fill = Color32::from_rgb(48, 51, 59);
        style.interaction.resize_grab_radius_side = 8.0;
        style.animation_time = INTERFACE_ANIMATION_SECONDS;
        ctx.set_style(style);
        let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/sl-envy.png")).expect("bundled Sl-Envy icon");
        let logo = ctx.load_texture("Sl-Envy logo",ColorImage::from_rgba_unmultiplied(
            [icon.width as usize,icon.height as usize], &icon.rgba),TextureOptions::LINEAR);
        let (import_tx, import_rx) = mpsc::channel();
        let (legacy_tx, legacy_rx) = mpsc::channel();
        let mut editor = Self {
            celine: Default::default(),
            chat: Default::default(),
            logo, preview_scale:1.0,frame_times:VecDeque::new(),history: storage::History::new(&Project::default()), recoveries:Default::default(), show_inspector: true, edit_media_bin: None,
            media_search: String::new(), media_filter: 0,
            show_actions: false, action_query: String::new(), action_index:0,show_keys:false, recovered_from: None,
            project: Project::default(), lyrics_tool: Default::default(), player: player::VideoPlayer::new(),
            audio: audio::AudioPreview::new(), pending_play: false,
            awaiting_first_frame: false,
            awaiting_still: false,
            scrubbing: false, scrub_resume: false, seek_pending:None,
            quick_lyric: None,
            track_dialog: Default::default(),
            frame: None, key_view: None, mask_points: Vec::new(), key_pixels: None, frame_at: 0.0, frame_source: None, preview_panel: None, still_target: None, idle_refine_at: None, library: Default::default(), timeline_view: Default::default(), timeline_wave: Default::default(), preview_bust: Default::default(), filmstrips:Default::default(),waves:Default::default(),video_lane_height:176.0, audio_lane_height:48.0, selected_cinema:0, copied_clip:None, song_probe:None, focus_preview: false, playhead: 0.0, playing: false,
            beat_markers: Default::default(),
            played_from: 0.0, played_at: Instant::now(), lite_mode: false,
            #[cfg(windows)]
            startup: startup::Splash::default(),
            reduce_motion: false, ambient_motion: true,
            inspector: Inspector::Edit, selected_clip: None, lyric_selection: Default::default(), lyric_filter:0, lyric_scroll_to: None, lyric_review_end: None,
            editing_look: None,
            selected_image: None, selected_audio: None,
            export_progress: None, export_events: None,
            export_queue: VecDeque::new(), export_running: None, export_cancel: None, export_finished: VecDeque::new(),
            import_tx, import_rx, import_generation: 0, gameplay_job: None, ai_full_rate: false,
            status: "Ready. Add a video to begin.".into(),
            fullscreen: false, fullscreen_preview: false, input_project: None, hardware_export: true, export_settings: Default::default(),
            deferred_preview: None, defer_until_release: false, dropped_videos: Vec::new(),
            legacy_tx, legacy_rx, legacy_notices: Vec::new(), show_legacy_notices: false,
            prefs: prefs::Prefs::load(), prefs_window: Default::default(), idle_blobs: Default::default(),
        };
        editor.apply_prefs(ctx, true);
        // Handy for support screenshots and testing: open Preferences on launch.
        editor.prefs_window.open = std::env::var_os("SL_ENVY_OPEN_PREFERENCES").is_some();
        editor
    }

    /// Pushes preferences into the live editor. startup also applies the
    /// once-per-launch choices (start page, preview mute).
    fn apply_prefs(&mut self, ctx: &egui::Context, startup: bool) {
        let p = self.prefs.clone();
        set_accent(p.accent_color());
        ctx.set_zoom_factor(p.ui_scale.clamp(0.8, 1.5));
        ctx.style_mut(|style| {
            let accent = p.accent_color();
            style.visuals.hyperlink_color = accent;
            style.visuals.selection.stroke = egui::Stroke::new(1.0_f32, accent);
            style.visuals.selection.bg_fill = PANEL.lerp_to_gamma(accent, 0.45);
            style.visuals.widgets.active.bg_stroke.color = accent;
        });
        self.reduce_motion = p.reduce_motion;
        self.ambient_motion = p.ambient_motion;
        if self.lite_mode != p.lite_preview { self.lite_mode = p.lite_preview; if !startup { self.modified(ctx); } }
        self.video_lane_height = p.video_lane_height;
        self.audio_lane_height = p.audio_lane_height;
        self.hardware_export = p.hardware_export;
        storage::set_autosave_seconds(p.autosave_seconds);
        assistant::set_backend(p.ai_backend());
        let _ = self.lyrics_tool.configure(&p.speech_options());
        if startup {
            self.inspector = PAGES.get(p.start_page).map_or(Inspector::Edit, |(page, _)| *page);
            self.edit_media_bin = (!p.show_media_pool).then_some(false);
            if p.start_muted { self.audio.set_muted(true); }
        }
        ctx.request_repaint();
    }

    /// Keeps preferences in step with the same settings changed elsewhere
    /// (View menu, track size sliders) and saves them.
    fn sync_prefs(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.pointer.any_down()) { return; }
        let mut p = self.prefs.clone();
        p.lite_preview = self.lite_mode;
        p.reduce_motion = self.reduce_motion;
        p.ambient_motion = self.ambient_motion;
        p.video_lane_height = self.video_lane_height;
        p.audio_lane_height = self.audio_lane_height;
        p.hardware_export = self.hardware_export;
        if p != self.prefs { self.prefs = p; let _ = self.prefs.save(); }
    }

    fn update_playhead(&mut self) {
        if self.playing {
            // Sound drives the timeline clock when it is playing. A separate
            // wall clock is used only for footage with no sound or no device.
            let position = self.audio.position().unwrap_or_else(||
                self.played_from + self.played_at.elapsed().as_secs_f64());
            self.playhead = position.min(self.project.duration());
            self.player.sync_clock(self.playhead);
            if self.playhead >= self.project.duration() {
                self.playing = false;
                self.awaiting_still = false;
                self.awaiting_first_frame = false;
                self.player.stop();
                self.still_target = None;
                if self.preview_panel.is_some() && self.needs_preview_refine() {
                    self.idle_refine_at = Some(Instant::now());
                }
                self.audio.stop();
            }
        }
    }

    fn request_frame(&mut self, ctx: &egui::Context) {
        self.awaiting_still = self.project.duration() > 0.0;
        self.still_target = self.awaiting_still.then(|| self.preview_target());
        if !self.awaiting_still { self.player.clear(); self.frame = None; return; }
        self.idle_refine_at = None;
        let preview = self.key_preview_project().unwrap_or_else(|| self.project.clone());
        self.player.request_sized(ctx.clone(), preview, self.preview_time(), false,
            self.lite_mode, self.preview_panel);
    }

    fn preview_target(&self) -> (usize, usize) {
        player::still_dimensions(&self.project, self.lite_mode, self.preview_panel)
    }

    fn needs_preview_refine(&self) -> bool {
        if self.project.duration() <= 0.0 { return false; }
        let (width, height) = self.preview_target();
        self.frame_source != Some(player::FrameSource::Raw)
            || self.frame.as_ref().is_none_or(|texture| texture.size()[0] < width || texture.size()[1] < height)
            || (self.preview_time() - self.frame_at).abs() > 0.000001
    }

    fn set_preview_panel(&mut self, ctx: &egui::Context, rect: egui::Rect) {
        if rect.width() <= 1.0 || rect.height() <= 1.0 || self.project.duration() <= 0.0 { return; }
        let pixels = ctx.pixels_per_point();
        let even = |points: f32| ((points * pixels / 2.0).round() as usize * 2).max(64);
        let size = [even(rect.width()), even(rect.height())];
        if self.preview_panel == Some(size) { return; }
        self.preview_panel = Some(size);
        let settle = Duration::from_millis(100);
        self.idle_refine_at = Some(Instant::now() + settle);
        ctx.request_repaint_after(settle);
    }

    fn preview_time(&self) -> f64 {
        self.playhead.min((self.project.duration() - 1.0 / self.project.fps.max(1.0)).max(0.0))
    }

    fn request_frame_playing(&self, ctx: &egui::Context) {
        if self.project.duration() <= 0.0 { return; }
        if self.player.resume(self.playhead, &self.project, self.lite_mode, self.preview_panel) { return; }
        self.player.request_sized(ctx.clone(), self.project.clone(), self.preview_time(), true,
            self.lite_mode, self.preview_panel);
    }

    fn wants_playback(&self) -> bool {
        self.playing || self.pending_play || self.awaiting_first_frame
            || self.scrub_resume || self.seek_pending.is_some_and(|(_, resume)| resume)
    }

    fn pause(&mut self) {
        self.update_playhead();
        self.lyric_review_end = None;
        self.frame_times.clear();
        self.deferred_preview = None;
        self.playing = false;
        self.pending_play = false;
        self.awaiting_first_frame = false;
        self.awaiting_still = false;
        self.scrubbing = false;
        self.scrub_resume = false;
        self.seek_pending = None;
        self.idle_refine_at = None;
        self.still_target = None;
        self.player.pause();
        self.audio.pause();
    }

    fn toggle_playback(&mut self, ctx: &egui::Context) {
        if !self.wants_playback() {
            self.start_playback(ctx);
            return;
        }
        let was_playing = self.playing;
        let needs_frame = self.frame.is_none() || self.awaiting_first_frame
            || self.awaiting_still || self.deferred_preview.is_some();
        self.pause();
        if was_playing && self.frame.is_some() {
            // Keep the playhead on the picture already visible when Pause was pressed.
            self.playhead = self.frame_at.clamp(0.0, self.project.duration());
        }
        if needs_frame || (self.preview_panel.is_some() && self.needs_preview_refine()) {
            self.request_frame(ctx);
        }
    }

    fn start_playback(&mut self, ctx: &egui::Context) {
        self.key_view = None;
        self.key_pixels = None;
        self.quick_lyric = None;
        if self.project.duration() <= 0.0 { return; }
        self.deferred_preview = None;
        self.seek_pending = None;
        if self.playhead >= self.project.duration() { self.playhead = 0.0; }
        self.audio.refresh(&self.project, ctx);
        if !self.audio.ready() {
            self.pending_play = true;
            return;
        }
        self.pending_play = false;
        // Start the OS sound device only after the first video frame is ready.
        // Otherwise FFmpeg startup and effect initialization make audio run
        // ahead of the picture, especially on older Windows machines.
        self.playing = false;
        self.awaiting_first_frame = true;
        self.request_frame_playing(ctx);
    }

    fn seek(&mut self, ctx: &egui::Context, t: f64) {
        self.quick_lyric = None;
        let resume = self.wants_playback();
        self.pause();
        self.playhead = t.clamp(0.0, self.project.duration().max(0.0));
        if self.project.duration() <= 0.0 { self.request_frame(ctx); return; }
        self.queue_seek(ctx, resume);
    }

    fn queue_seek(&mut self, ctx: &egui::Context, resume: bool) {
        self.key_view = None;
        self.mask_points.clear();
        self.key_pixels = None;
        self.player.request_draft(ctx, &self.project, self.preview_time(), self.lite_mode, self.scrubbing);
        self.awaiting_still = true;
        if self.scrubbing {
            ctx.request_repaint();
            return;
        }
        let delay = Duration::from_millis(32);
        self.seek_pending = Some((Instant::now() + delay, resume));
        ctx.request_repaint_after(delay);
    }

    fn modified(&mut self, ctx: &egui::Context) {
        self.project.assign_media_colors();
        self.history.changed(&self.project,false);
        self.refresh_preview(ctx);
    }

    fn refresh_preview(&mut self, ctx: &egui::Context) {
        let resume = self.wants_playback();
        self.pause();
        self.playhead = self.playhead.min(self.project.duration());
        if resume && self.playhead < self.project.duration() {
            self.start_playback(ctx);
        } else {
            self.audio.refresh(&self.project, ctx);
            self.request_frame(ctx);
        }
    }

    /// Slider changes should not restart the entire FFmpeg composition on
    /// every mouse motion. Render a new preview when editing settles.
    fn queue_preview_refresh(&mut self, ctx: &egui::Context) {
        self.history.changed(&self.project,true);
        if !self.wants_playback() && !self.scrubbing {
            self.awaiting_still = self.player.request_adjustment_edit(ctx, &self.project, self.preview_time(), self.preview_target());
        }
        // Exact refinement can wait while the control is being edited.
        self.deferred_preview = Some(Instant::now() + Duration::from_millis(170));
        self.defer_until_release = true;
        ctx.request_repaint_after(Duration::from_millis(180));
    }

    fn scrub(&mut self, ctx: &egui::Context, position: f64) {
        let position = position.clamp(0.0, self.project.duration());
        if self.scrubbing && (position-self.playhead).abs() < 0.000001 { return; }
        self.quick_lyric = None;
        if !self.scrubbing {
            let resume = self.wants_playback();
            self.pause();
            self.scrubbing = true;
            self.scrub_resume = resume;
        }
        self.playhead = position;
        self.queue_seek(ctx, false);
        self.receive_video_frame(ctx);
    }

    fn flush_preview_refresh(&mut self, ctx: &egui::Context) {
        if self.scrubbing && !ctx.input(|input| input.pointer.primary_down()) {
            self.scrubbing = false;
            self.seek_pending = Some((Instant::now(), std::mem::take(&mut self.scrub_resume)));
        }
        if let Some((deadline, resume)) = self.seek_pending {
            if Instant::now() >= deadline {
                self.seek_pending = None;
                if resume && self.playhead < self.project.duration() { self.start_playback(ctx); }
                else { self.request_frame(ctx); }
            } else { ctx.request_repaint_after(deadline.saturating_duration_since(Instant::now())); }
        }
        if let Some(deadline) = self.idle_refine_at {
            if Instant::now() < deadline {
                ctx.request_repaint_after(deadline.saturating_duration_since(Instant::now()));
            } else if !self.wants_playback() && !self.scrubbing && self.seek_pending.is_none()
                && self.deferred_preview.is_none()
            {
                self.idle_refine_at = None;
                if self.still_target != Some(self.preview_target()) && self.needs_preview_refine() {
                    self.request_frame(ctx);
                }
            }
        }
        if let Some(deadline) = self.deferred_preview {
            // Never restart FFmpeg while a slider or handle is still held. A
            // pause in mouse motion used to trigger a restart mid-drag, which
            // showed up as a hitch or flash on every pause.
            let held = self.defer_until_release && ctx.input(|i| i.pointer.any_down());
            if held {
                ctx.request_repaint_after(Duration::from_millis(60));
            } else if Instant::now() >= deadline {
                if self.wants_playback() || self.scrubbing {
                    self.refresh_preview(ctx);
                } else {
                    // The matching edit draft can finish while the exact render starts.
                    self.deferred_preview = None;
                    self.playhead = self.playhead.min(self.project.duration());
                    self.audio.refresh(&self.project, ctx);
                    self.request_frame(ctx);
                }
            } else {
                ctx.request_repaint_after(deadline.saturating_duration_since(Instant::now()));
            }
        }
    }

    fn import_video_paths(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>) {
        if paths.is_empty() { return; }
        // Import a batch in selection order, not in arbitrary thread order.
        let tx = self.import_tx.clone();
        let generation = self.import_generation;
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            for path in paths {
                // A late result from a previous project must not populate the
                // current project's timeline.
                let _ = tx.send((generation, media::probe(&path)));
                ctx.request_repaint();
            }
        });
        self.status = "Importing video metadata...".into();
    }

    fn import_video(&mut self, ctx: &egui::Context) {
        if let Some(paths) = rfd::FileDialog::new()
            .add_filter("Video", &["mp4", "mov", "mkv", "avi", "webm"])
            .pick_files() {
            self.import_video_paths(ctx, paths);
        }
    }

    fn new_project_from_video(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>) {
        let name = paths.first().and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().to_string())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "New video project".into());
        self.pause();
        self.import_generation = self.import_generation.wrapping_add(1);
        self.project = Project { name, ..Project::default() };
        self.reset_history();
        self.audio.refresh(&self.project, ctx);
        self.input_project = None;
        self.selected_clip = None;
        self.lyric_selection.clear();
        self.selected_image = None;
        self.selected_audio = None;
        self.playhead = 0.0;
        self.frame = None;
        self.import_video_paths(ctx, paths);
    }

    fn song_metadata(&mut self, ctx: &egui::Context) {
        let Some(path) = self.project.song.clone().filter(|_| self.project.song_duration.is_none()) else { return; };
        let current = self.song_probe.as_ref().is_some_and(|probe|
            probe.generation == self.import_generation && probe.path == path);
        if !current {
            let (tx, receiver) = mpsc::channel();
            let source = path.clone();
            let context = ctx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(media::probe_audio_duration(&source));
                context.request_repaint();
            });
            self.song_probe = Some(SongProbe { generation:self.import_generation, path, receiver });
        }
        let result = self.song_probe.as_ref().and_then(|probe| probe.receiver.try_recv().ok());
        match result {
            Some(Ok(seconds)) => {
                self.project.song_duration = Some(seconds);
                self.history.changed(&self.project, true);
                self.refresh_preview(ctx);
            }
            Some(Err(error)) => self.status = format!("Could not read main song length: {error}"),
            None => {}
        }
    }

    fn import_song(&mut self, ctx: &egui::Context) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Music", &["mp3", "wav", "m4a", "flac", "ogg"])
            .pick_file() {
            self.project.song = Some(path);
            self.project.song_duration = None;
            self.project.song_color = None;
            self.status = "Song added".into();
            self.modified(ctx);
        }
    }

    fn import_audio_tracks(&mut self, ctx: &egui::Context) {
        if let Some(paths) = rfd::FileDialog::new()
            .add_filter("Audio", &["mp3", "wav", "m4a", "flac", "ogg", "aac"])
            .pick_files() {
            let at = self.playhead;
            let mut errors = Vec::new();
            let before = self.project.audio_tracks.len();
            for path in paths {
                let length = match media::probe_audio_duration(&path) {
                    Ok(seconds) => seconds,
                    Err(err) => { errors.push(format!("{}: {err}", path.display())); continue; }
                };
                let name = path.file_name().map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| "Sound track".into());
                self.project.audio_tracks.push(model::AudioTrack {
                    path, name, start: at, length, media_duration: Some(length), ..Default::default()
                });
            }
            self.selected_audio = self.project.audio_tracks.len().checked_sub(1);
            self.inspector = Inspector::Audio;
            self.status = if errors.is_empty() { "Audio tracks added to the timeline".into() }
                else { format!("Could not add audio: {}", errors.join(" | ")) };
            if self.project.audio_tracks.len() > before { self.modified(ctx); }
        }
    }

    fn import_lyrics(&mut self, ctx: &egui::Context) {
        if self.project.lock_lyrics {return;}
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("SubRip subtitles", &["srt"]).pick_file() {
            match fs::read_to_string(path) {
                Ok(text) => {
                    self.project.lyrics = srt::parse_srt(&text);
                    self.lyric_selection.clear();
                    self.status = format!("Imported {} lyric lines", self.project.lyrics.len());
                    self.modified(ctx);
                }
                Err(e) => self.status = format!("Could not open SRT: {e}"),
            }
        }
    }

    fn import_images(&mut self, ctx: &egui::Context) {
        if let Some(paths) = rfd::FileDialog::new()
            .add_filter("Image overlays", &["png", "jpg", "jpeg", "webp", "bmp", "gif"])
            .pick_files() {
            for path in paths {
                let name = path.file_name().map(|x| x.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "Image".into());
                let start = self.playhead;
                let end = if self.project.duration() > start + 0.1 {
                    (start + 3.0).min(self.project.duration())
                } else { start + 3.0 };
                self.project.images.push(model::ImageOverlay {
                    path, name, start, end, ..Default::default()
                });
            }
            self.selected_image = self.project.images.len().checked_sub(1);
            self.inspector = Inspector::Image;
            self.status = format!("{} image overlay(s) in project", self.project.images.len());
            self.modified(ctx);
        }
    }

    fn export_srt(&mut self) {
        if self.project.lyrics.is_empty() { return; }
        let Some(path) = rfd::FileDialog::new().add_filter("SubRip lyrics", &["srt"])
            .set_file_name(format!("{}.srt", self.project.name)).save_file() else { return };
        match fs::write(&path, srt::to_srt(&self.project.lyrics)) {
            Ok(()) => self.status = format!("Lyrics saved to {}", path.display()),
            Err(e) => self.status = format!("Could not save SRT: {e}"),
        }
    }

    fn save_project(&mut self) {
        let path = self.input_project.clone().or_else(|| rfd::FileDialog::new()
            .add_filter("Sl-Envy native project", &["json"])
            .set_file_name("Sl-Envy Project.json").save_file());
        if let Some(path) = path {
            match serde_json::to_string_pretty(&self.project)
                .map_err(|e| e.to_string())
                .and_then(|data| storage::write_atomic(&path, data.as_bytes())) {
                Ok(()) => {
                    self.history.changed(&self.project,false);
                    self.history.saved();
                    if let Some(recovered) = self.recovered_from.take() { let _ = fs::remove_file(recovered); }
                    self.input_project = Some(path);
                    self.status = "Project saved".into();
                }
                Err(e) => self.status = format!("Save failed: {e}"),
            }
        }
    }

    fn save_project_as(&mut self) {
        // Saving under a fresh name keeps the previous project file intact.
        let old = self.input_project.take();
        self.save_project();
        if self.input_project.is_none() { self.input_project = old; }
    }

    fn open_project(&mut self, ctx: &egui::Context) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("Sl-Envy native project", &["json"]).pick_file() else { return };
        self.load_native(ctx,path,false);
    }

    fn reset_history(&mut self) {
        self.project.assign_media_colors();
        self.quick_lyric = None;
        self.lyric_filter=0;
        self.lyric_scroll_to = None;
        self.editing_look = None;
        self.timeline_view = Default::default();
        self.media_search.clear();
        self.media_filter = 0;
        self.song_probe = None;
        self.selected_cinema = 0;
        self.beat_markers.reset();
        self.history = storage::History::new(&self.project);
        self.recovered_from = None;
    }

    fn load_native(&mut self, ctx: &egui::Context, path: PathBuf, recovery: bool) {
        match fs::read_to_string(&path).map_err(|e| e.to_string())
            .and_then(|data| serde_json::from_str::<Project>(&data).map_err(|e| e.to_string())) {
            Ok(project) => {
                self.pause();
                self.import_generation = self.import_generation.wrapping_add(1);
                self.project = project;
                self.frame = None;
                self.reset_history();
                self.audio.refresh(&self.project, ctx);
                self.selected_clip = None;
                self.lyric_selection.clear();
                self.selected_image = None;
                self.selected_audio = None;
                if recovery {
                    self.history.recovered(&self.project);
                    self.recovered_from = Some(path);
                    self.input_project = None;
                } else { self.input_project = Some(path); }
                self.playhead = 0.0;
                self.open_inspector(Inspector::Edit);
                self.status = "Project opened".into();
                self.request_frame(ctx);
            }
            Err(e) => self.status = format!("Open failed: {e}"),
        }
    }

    /// Read the Python Sl-Envy archive on a worker thread. The original file
    /// is kept intact. Only a successful conversion replaces the active edit.
    fn import_legacy_project(&mut self, ctx: &egui::Context) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("Original Sl-Envy project", &["lyricsproj"])
            .pick_file() else { return };
        self.import_generation = self.import_generation.wrapping_add(1);
        let generation = self.import_generation;
        let tx = self.legacy_tx.clone();
        let ctx = ctx.clone();
        self.status = "Reading legacy .lyricsproj and extracting embedded media...".into();
        std::thread::spawn(move || {
            let result = legacy::import(&path);
            let _ = tx.send((generation,result));
            ctx.request_repaint();
        });
    }

    /// Freeze the full project into a queued export. Editing may continue
    /// without changing a queued job; all exports use the shared graph.
    fn export(&mut self) {
        if self.project.end_at_audio && self.project.song.is_some() && self.project.song_duration.is_none() {
            self.status = "Reading main song length before export. Check that its source file is available.".into();
            return;
        }
        if self.project.duration() <= 0.0 { return; }
        if !self.project.show_video && !self.project.clips.is_empty() {
            self.status = "Show the Video track before exporting the picture.".into(); return;
        }
        let Some(path) = rfd::FileDialog::new().add_filter("MP4", &["mp4"])
            .set_file_name(format!("{}.mp4", self.project.name)).save_file() else { return };
        let mut project=self.project.clone();
        self.export_settings.apply_dimensions(&mut project);
        self.export_queue.push_back(export::ExportRequest { project, path, hardware: self.hardware_export, settings:self.export_settings });
        self.status = format!("{} export job(s) queued",self.export_queue.len());
        self.start_next_export();
    }

    fn start_next_export(&mut self) {
        if self.export_events.is_some() { return; }
        let Some(request) = self.export_queue.pop_front() else { return };
        let (sender,receiver) = mpsc::channel();
        self.export_cancel = Some(export::start_export(request.clone(),sender));
        self.export_events = Some(receiver);
        self.export_running = Some(request);
        self.export_progress = Some(0.0);
        self.status = "Exporting queued MP4 with the shared renderer...".into();
    }

    fn events(&mut self, ctx: &egui::Context) {
        while let Ok((generation,result)) = self.legacy_rx.try_recv() {
            if generation != self.import_generation { continue; }
            match result {
                Ok(report) => {
                    self.pause();
                    self.project = report.project;
                    self.reset_history();
                    self.history.recovered(&self.project);
                    self.input_project = None;  // Never save over the original .lyricsproj
                    self.selected_clip = None;
                    self.lyric_selection.clear();
                    self.selected_image = None;
                    self.selected_audio = None;
                    self.playhead = 0.0;
                    self.frame = None;
                    self.legacy_notices = report.notices;
                    if let Some(folder) = report.media_directory {
                        self.legacy_notices.push(format!(
                            "Extracted media stays at {}. Keep this folder with your native JSON project.",
                            folder.display()));
                    }
                    self.show_legacy_notices = true;
                    self.status = format!("Imported legacy project: {} clips, {} captions. Save As native JSON.",
                        self.project.clips.len(),self.project.lyrics.len());
                    self.modified(ctx);
                }
                Err(e) => self.status = format!("Legacy import failed: {e}"),
            }
        }
        if let Some(error) = self.audio.poll() {
            self.status = format!("Preview audio failed: {error}");
        }
        if self.pending_play && self.audio.ready() {
            self.start_playback(ctx);
        }
        let mut imported = false;
        while let Ok((generation, result)) = self.import_rx.try_recv() {
            if generation != self.import_generation { continue; }
            match result {
                Ok(clip) => {
                    if self.project.clips.is_empty() { self.project.fps = clip.fps.clamp(24.0, 240.0); }
                    self.status = format!("Imported {}", clip.name);
                    self.project.clips.push(clip);
                    self.selected_clip = Some(self.project.clips.len() - 1);
                    imported = true;
                }
                Err(error) => self.status = format!("Import failed: {error}"),
            }
        }
        // One sound rebuild and one picture restart per imported batch.
        if imported { self.modified(ctx); }
        let mut outcome = None;
        if let Some(receiver) = &self.export_events {
            while let Ok(event) = receiver.try_recv() {
                match event {
                    export::ExportEvent::Progress(p) => self.export_progress = Some(p),
                    export::ExportEvent::Done(path) => {
                        self.status = format!("Export saved to {}", path.display());
                        outcome = Some(("Done".to_owned(), false));
                        self.export_progress = Some(1.0);

                    }
                    export::ExportEvent::Error(error) => {
                        self.status = format!("Export failed: {error}");
                        outcome = Some((format!("Failed ({error})"), true));
                        self.export_progress = None;
                    }
                    export::ExportEvent::Cancelled => {
                        self.status = "Export cancelled".into();
                        outcome = Some(("Cancelled".to_owned(), true));
                        self.export_progress = None;
                    }
                }
            }
        }
        if let Some((outcome, retry)) = outcome {
            if let Some(request) = self.export_running.take() {
                self.export_finished.push_front(ExportHistory {
                    path: request.path.clone(), outcome, retry: retry.then_some(request),
                });
                self.export_finished.truncate(5);
            }
            self.export_cancel = None;
            self.export_events = None;
            self.start_next_export();
        }
        if let Some(error)=self.player.error(){
            self.pause();
            self.player.stop();
            self.status=format!("Preview failed: {error}");
            return;
        }
        self.receive_video_frame(ctx);
    }

    fn receive_video_frame(&mut self, ctx: &egui::Context) {
        if let Some(frame) = self.player.latest() {
            self.awaiting_still = false;
            if frame.complete { self.still_target = None; }
            self.frame_at = frame.timeline_time;
            self.frame_source = Some(frame.source);
            if self.awaiting_first_frame {
                self.awaiting_first_frame = false;
                self.playhead = frame.timeline_time;
                if let Err(err) = self.audio.play(self.playhead) {
                    self.status = format!("Audio unavailable ({err}); video playing silently.");
                }
                self.played_from = self.playhead;
                self.played_at = Instant::now();
                self.playing = true;
            }
            let now=Instant::now();
            if self.playing {
                self.frame_times.push_back(now);
                while self.frame_times.front().is_some_and(|t| now.duration_since(*t)>Duration::from_secs(1)) {self.frame_times.pop_front();}
            }
            let image = frame.image;
            if self.key_view.is_some() && frame.complete { self.key_pixels = Some(image.clone()); }
            match self.frame.as_mut() {
                // Update pixels in place when the texture size is unchanged.
                Some(texture) if texture.size() == image.size => {
                    texture.set_partial([0, 0], image, TextureOptions::LINEAR);
                }
                Some(texture) => texture.set(image, TextureOptions::LINEAR),
                None => self.frame = Some(ctx.load_texture(
                    "sl-envy-preview", image, TextureOptions::LINEAR)),
            }
        }
    }

    fn undo(&mut self, ctx: &egui::Context, redo: bool) {
        if let Some(p) = self.history.undo(redo) {
            self.project = p;
            self.quick_lyric = None;
            self.editing_look = None;
            self.selected_clip = None; self.lyric_selection.clear();
            self.selected_audio = None; self.selected_image = None;
            self.playhead = self.playhead.min(self.project.duration());
            self.modified(ctx);
        }
    }

    fn new_project(&mut self, ctx: &egui::Context) {
        self.pause();
        self.import_generation = self.import_generation.wrapping_add(1);
        self.project = Project::default(); self.reset_history(); self.frame = None;
        self.audio.refresh(&self.project, ctx);
        self.input_project = None; self.selected_clip = None;
        self.selected_audio = None;
        self.lyric_selection.clear(); self.selected_image = None; self.playhead = 0.0;
        self.open_inspector(Inspector::Media);
    }

    fn project_menu(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
                if crate::workspace_ui::button(ui, "New project").clicked() {
                    self.new_project(ctx);
                    ui.close();
                }
                // Keep project operations together instead of overflowing the
                // toolbar as new native/legacy project formats are supported.

                    if crate::workspace_ui::button(ui, "Open native JSON...").clicked() {
                        self.open_project(ctx); ui.close();
                    }
                    if crate::workspace_ui::button(ui, "Import original .lyricsproj...").clicked() {
                        self.import_legacy_project(ctx); ui.close();
                    }
                    ui.separator();
                    if crate::workspace_ui::button(ui, "Save").clicked() { self.save_project(); ui.close(); }
                    if crate::workspace_ui::button(ui, "Save as native JSON...").clicked() { self.save_project_as(); ui.close(); }
                    if !self.legacy_notices.is_empty() && crate::workspace_ui::button(ui, "View import report").clicked() {
                        self.show_legacy_notices = true; ui.close();
                    }

        if crate::workspace_ui::button(ui,"Autosaves…").clicked() {
            self.recoveries.open(ctx);
            ui.close();
        }
    }

    fn top_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("topbar").resizable(false).exact_height(34.0)
            .frame(egui::Frame::new().fill(HEADER).inner_margin(egui::Margin { left: 8, right: 0, top: 0, bottom: 0 }))
            .show(ctx, |ui| {
                let bar = ui.max_rect();
                let titlebar = ui.interact(bar, ui.id().with("titlebar"), egui::Sense::click_and_drag());
                if titlebar.drag_started_by(egui::PointerButton::Primary) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
                if titlebar.double_clicked() {
                    let maximized = ctx.input(|input| input.viewport().maximized.unwrap_or(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                }
                ui.painter().hline(bar.x_range(), bar.bottom() - 0.5, (1.0, SEAM));
                // The project title sits centered in the title bar, like a desktop suite.
                let title = if self.project.name.trim().is_empty() { "Untitled Edit" } else { self.project.name.as_str() };
                let dirty = self.history.save_status(self.input_project.is_some());
                if bar.width() >= 1180.0 {
                    ui.painter().text(bar.center(), egui::Align2::CENTER_CENTER,
                        title, egui::FontId::proportional(12.5), TEXT);
                }
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    workspace_ui::brand_mark(ui, self.logo.id());
                    ui.add_space(6.0);
                    self.menu_bar(ui, ctx);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        window_controls(ctx, ui);
                        ui.add_space(6.0);
                        let pending = self.celine.proposals.iter().filter(|p| p.state == celine::State::Proposed).count();
                        let label = if pending > 0 { format!("{} · {pending}", celine::NAME) } else { celine::NAME.to_owned() };
                        if ui.add(workspace_ui::capsule(&label, self.celine.open)).on_hover_text("Show or hide Céline's activity panel").clicked() {
                            self.celine.open = !self.celine.open;
                        }
                        self.celine_command_bar(ui, ctx);
                        ui.add_space(6.0);
                        ui.label(RichText::new(dirty).size(11.0).color(TEXT_DIM));
                    });
                });
            });
    }

    /// Classic desktop menu bar: every command is reachable from here, so the
    /// docks can stay focused on their own tools.
    fn menu_bar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let menu = |ui: &mut egui::Ui, label: &str, add: &mut dyn FnMut(&mut egui::Ui)| {
            let button = egui::Button::new(RichText::new(label).size(12.5)).frame(false).min_size(egui::vec2(0.0, 24.0));
            ui.add_space(2.0);
            egui::containers::menu::MenuButton::from_button(button).ui(ui, |ui| {
                ui.set_min_width(220.0);
                add(ui);
            });
        };
        menu(ui, "File", &mut |ui| {
            ui.label(RichText::new("Project name").size(11.0).color(TEXT_DIM));
            if ui.text_edit_singleline(&mut self.project.name).changed() {
                self.history.changed(&self.project, true);
            }
            ui.separator();
            self.project_menu(ui, ctx);
            ui.separator();
            if workspace_ui::menu_item(ui, "Import media…", "").clicked() { self.open_primary_video(ctx); ui.close(); }
            if workspace_ui::menu_item(ui, "Deliver / Export…", "").clicked() { self.open_inspector(Inspector::Export); ui.close(); }
            ui.separator();
            if workspace_ui::menu_item(ui, "Quit", "Alt F4").clicked() { ctx.send_viewport_cmd(egui::ViewportCommand::Close); }
        });
        menu(ui, "Edit", &mut |ui| {
            if ui.add_enabled(self.history.can_undo(), workspace_ui::menu_entry("Undo", "Ctrl Z")).clicked() { self.undo(ctx, false); ui.close(); }
            if ui.add_enabled(self.history.can_redo(), workspace_ui::menu_entry("Redo", "Ctrl Y")).clicked() { self.undo(ctx, true); ui.close(); }
            ui.separator();
            if ui.add_enabled(self.project.full_duration() > 0.0, workspace_ui::menu_entry("Split at playhead", "S")).clicked() {
                self.split_at_playhead(ctx); ui.close();
            }
            if ui.add_enabled(!self.project.lyrics.is_empty(), workspace_ui::menu_entry("Select all lyrics", "Ctrl A")).clicked() {
                self.lyric_filter = 0;
                self.select_visible_lyrics();
                self.open_inspector(Inspector::Lyrics);
                ui.close();
            }
            ui.separator();
            if workspace_ui::menu_item(ui, "Preferences…", "Ctrl ,").clicked() { self.prefs_window.open = true; ui.close(); }
            if workspace_ui::menu_item(ui, "Search actions…", "Ctrl K").clicked() {
                self.action_query.clear(); self.action_index = 0; self.show_actions = true; ui.close();
            }
        });
        menu(ui, "View", &mut |ui| {
            if ui.checkbox(&mut self.show_inspector, "Inspector").changed() { self.focus_preview = false; }
            if self.inspector == Inspector::Edit {
                let mut visible = self.edit_media_bin_visible(ctx);
                if ui.checkbox(&mut visible, "Media pool").changed() { self.edit_media_bin = Some(visible); }
            }
            if workspace_ui::menu_item(ui, if self.focus_preview { "Exit viewer focus" } else { "Focus viewer" }, "Alt P").clicked() {
                self.focus_preview = !self.focus_preview; ui.close();
            }
            if workspace_ui::menu_item(ui, if self.fullscreen { "Exit fullscreen" } else { "Fullscreen" }, "F11").clicked() {
                self.set_fullscreen(ctx, !self.fullscreen, false); ui.close();
            }
            ui.separator();
            if ui.checkbox(&mut self.lite_mode, "Lite preview").changed() { self.modified(ctx); }
            ui.checkbox(&mut self.ambient_motion, "Ambient animation");
            ui.checkbox(&mut self.reduce_motion, "Reduce interface motion");
        });
        menu(ui, "Playback", &mut |ui| {
            let loaded = self.project.full_duration() > 0.0;
            let label = if self.playing { "Pause" } else { "Play" };
            if ui.add_enabled(loaded, workspace_ui::menu_entry(label, "Space")).clicked() { self.toggle_playback(ctx); ui.close(); }
            if ui.add_enabled(loaded, workspace_ui::menu_entry("Go to start", "Home")).clicked() { self.seek(ctx, 0.0); ui.close(); }
            if ui.add_enabled(loaded, workspace_ui::menu_entry("Go to end", "End")).clicked() {
                self.seek(ctx, self.project.duration()); ui.close();
            }
            if ui.add_enabled(loaded, workspace_ui::menu_entry("Back 1 second", "Shift ←")).clicked() { self.seek(ctx, self.playhead - 1.0); ui.close(); }
            if ui.add_enabled(loaded, workspace_ui::menu_entry("Forward 1 second", "Shift →")).clicked() { self.seek(ctx, self.playhead + 1.0); ui.close(); }
        });
        menu(ui, "Workspace", &mut |ui| {
            for (step, label) in PAGES {
                let current = self.inspector.step() == step;
                if ui.add(egui::Button::selectable(current, label)).clicked() { self.open_inspector(step); ui.close(); }
            }
        });
        menu(ui, "Help", &mut |ui| {
            if workspace_ui::menu_item(ui, "Keyboard shortcuts", "?").clicked() { self.show_keys = true; ui.close(); }
            if workspace_ui::menu_item(ui, "Autosaves…", "").clicked() { self.recoveries.open(ctx); ui.close(); }
            ui.separator();
            ui.label(RichText::new("Sl-Envy Studio 0.9.0").size(11.0).color(TEXT_DIM));
        });
    }

    /// Page switcher docked along the bottom edge. Each page reshapes the
    /// workspace around one stage of the edit.
    fn page_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("page_bar").resizable(false).exact_height(44.0)
            .frame(egui::Frame::new().fill(HEADER))
            .show(ctx, |ui| {
                let bar = ui.max_rect();
                ui.painter().hline(bar.x_range(), bar.top() + 0.5, (1.0, SEAM));
                let tab_width = 78.0;
                let total = tab_width * PAGES.len() as f32;
                let mut x = bar.center().x - total / 2.0;
                for (step, label) in PAGES {
                    let rect = egui::Rect::from_min_size(egui::pos2(x, bar.top() + 1.0), egui::vec2(tab_width, bar.height() - 1.0));
                    let selected = self.inspector.step() == step;
                    if workspace_ui::page_tab(ui, rect, label, selected).clicked() && !selected {
                        self.open_inspector(step);
                    }
                    x += tab_width;
                }
                let left = egui::Rect::from_min_max(bar.min + egui::vec2(10.0, 0.0),
                    egui::pos2(bar.center().x - total / 2.0 - 10.0, bar.bottom()));
                if left.width() > 120.0 {
                    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(left)
                        .layout(egui::Layout::left_to_right(egui::Align::Center)));
                    if self.inspector == Inspector::Edit {
                        let visible = self.edit_media_bin_visible(ctx);
                        if ui.add(workspace_ui::capsule("Media Pool", visible)).clicked() {
                            self.edit_media_bin = Some(!visible);
                        }
                    }
                    if ui.add(workspace_ui::capsule("Inspector", self.show_inspector)).clicked() {
                        self.show_inspector = !self.show_inspector;
                        self.focus_preview = false;
                    }
                }
                let right = egui::Rect::from_min_max(egui::pos2(bar.center().x + total / 2.0 + 10.0, bar.top()),
                    bar.max - egui::vec2(12.0, 0.0));
                if right.width() > 140.0 {
                    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(right)
                        .layout(egui::Layout::right_to_left(egui::Align::Center)));
                    let summary = if self.project.full_duration() > 0.0 {
                        format!("{}×{}  ·  {:.2} fps  ·  {}", self.project.export_width, self.project.export_height,
                            self.project.fps, srt::short_timecode(self.project.duration()))
                    } else { "No media".into() };
                    ui.label(RichText::new(summary).size(11.0).color(TEXT_DIM));
                }
            });
    }

    fn open_inspector(&mut self, tab: Inspector) {
        self.focus_preview = false;
        self.inspector = tab;
        self.show_inspector = true;
    }

    fn reset_divider(ctx: &egui::Context, id: egui::Id) {
        if ctx.input(|input| input.pointer.button_double_clicked(egui::PointerButton::Primary))
            && ctx.read_response(id.with("__resize")).is_some_and(|response| response.contains_pointer())
        {
            ctx.data_mut(|data| data.remove::<egui::containers::panel::PanelState>(id));
            ctx.request_repaint();
        }
    }

    fn edit_media_bin_visible(&self, ctx: &egui::Context) -> bool {
        self.edit_media_bin.unwrap_or_else(|| ctx.content_rect().width() >= 960.0)
    }

    fn workspace_rail(&mut self, ctx: &egui::Context) {
        let viewport = ctx.content_rect().width();
        let width = (viewport * 0.245).clamp(180.0, 356.0);
        let rail_id = egui::Id::new("workspace_rail");
        egui::SidePanel::left(rail_id).default_width(width)
            .width_range(172.0..=(viewport * 0.28).clamp(196.0, 392.0)).resizable(true)
            .frame(workspace_ui::dock_frame(egui::Margin::symmetric(10, 10)))
            .show(ctx, |ui| self.media_pool(ui, ctx, viewport < 960.0));
        Self::reset_divider(ctx, rail_id);
    }

    fn media_pool(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, compact: bool) {
        if compact {
            ui.spacing_mut().interact_size.y = 24.0;
            ui.spacing_mut().item_spacing.y = 2.0;
        }
        workspace_ui::panel_header(ui, "Media Pool", |_| {});
        ui.horizontal_wrapped(|ui| {
            if ui.add(workspace_ui::primary("Open video").min_size(egui::vec2(82.0, 28.0))).clicked() { self.open_primary_video(ctx); }
            crate::workspace_ui::menu_button(ui, "Add", |ui| {
                if crate::workspace_ui::button(ui, "Add video").clicked() { self.import_video(ctx); ui.close(); }
                if crate::workspace_ui::button(ui, "Add audio").clicked() { self.import_audio_tracks(ctx); ui.close(); }
                if crate::workspace_ui::button(ui, "Add image").clicked() { self.import_images(ctx); ui.close(); }
                if crate::workspace_ui::button(ui, "Medal clips").clicked() { self.library.open = true; ui.close(); }
            });
        });
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.media_search)
                .desired_width((ui.available_width() - 80.0).max(48.0)).hint_text("Search media"));
            let filters = ["All", "Video", "Audio", "Images"];
            egui::ComboBox::from_id_salt("media_pool_filter").width(62.0)
                .icon(workspace_ui::chevron).selected_text(filters[self.media_filter]).show_ui(ui, |ui| {
                    for (index, label) in filters.into_iter().enumerate() {
                        workspace_ui::choice(ui, &mut self.media_filter, index, label);
                    }
                });
        });
        ui.separator();
        let query = self.media_search.trim().to_lowercase();
        let matches = |name: &str| query.is_empty() || name.to_lowercase().contains(&query);
        let mut shown = 0;
        let mut tab = None;
        let selection = match self.inspector {
            Inspector::Media | Inspector::Edit | Inspector::VideoFx => self.selected_clip.map(|index| (0, index)),
            Inspector::Audio => self.selected_audio.map(|index| (1, index))
                .or_else(|| self.project.song.as_ref().map(|_| (2, 0))),
            Inspector::Image => self.selected_image.map(|index| (3, index)),
            _ => None,
        };
        let reveal_id = ui.id().with("visible_asset");
        let reveal = ui.data_mut(|data| {
            let next = (selection, self.media_filter, query.clone());
            let changed = data.get_temp::<(Option<(u8, usize)>, usize, String)>(reveal_id).as_ref() != Some(&next);
            data.insert_temp(reveal_id, next);
            changed
        });
        let follow_selection = |mut response: egui::Response, key| {
            if reveal && selection == Some(key) {
                response.rect.max.y = response.rect.top() + 26.0;
                response.scroll_to_me_animation(Some(egui::Align::Min), egui::style::ScrollAnimation::none());
            }
            response.clicked()
        };
        egui::ScrollArea::vertical().id_salt("media_pool_dock_scroll")
            .auto_shrink([false, false]).show_viewport(ui, |ui, viewport| {
                // Thumbnail grid: tiles flow left to right and wrap, like a bin view.
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 10.0);
                let _ = ui.horizontal_wrapped(|ui| {
                if matches!(self.media_filter, 0 | 1) {
                    for (index, clip) in self.project.clips.iter().enumerate().filter(|(_, clip)| matches(&clip.name)) {
                        let summary = format!("{}×{} · {:.0} fps", clip.width, clip.height, clip.fps);
                        if follow_selection(workspace_ui::asset_tile(ui, &clip.name, &summary, self.selected_clip == Some(index),
                            |painter, bounds| self.filmstrips.paint(painter, clip, bounds, 185)), (0, index)) {
                            self.selected_clip = Some(index);
                            tab = Some(Inspector::Edit);
                        }
                        shown += 1;
                    }
                }
                if matches!(self.media_filter, 0 | 2) {
                    if let Some(path) = &self.project.song {
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        if matches(&name) {
                            if follow_selection(workspace_ui::asset_tile(ui, &name, "Main song",
                                self.inspector == Inspector::Audio && self.selected_audio.is_none(),
                                |p, rect| asset_icon(p, rect, "A")), (2, 0)) {
                                self.selected_audio = None;
                                tab = Some(Inspector::Audio);
                            }
                            shown += 1;
                        }
                    }
                    for (index, track) in self.project.audio_tracks.iter().enumerate().filter(|(_, track)| matches(&track.name)) {
                        let summary = format!("Starts at {}{}", srt::short_timecode(track.start),
                            if track.muted { " · Muted" } else { "" });
                        if follow_selection(workspace_ui::asset_tile(ui, &track.name, &summary, self.selected_audio == Some(index),
                            |p, rect| asset_icon(p, rect, "A")), (1, index)) {
                            self.selected_audio = Some(index);
                            tab = Some(Inspector::Audio);
                        }
                        shown += 1;
                    }
                }
                if matches!(self.media_filter, 0 | 3) {
                    for (index, image) in self.project.images.iter().enumerate().filter(|(_, image)| matches(&image.name)) {
                        let summary = format!("Overlay · {:.1}s", image.start);
                        if follow_selection(workspace_ui::asset_tile(ui, &image.name, &summary, self.selected_image == Some(index),
                            |p, rect| asset_icon(p, rect, "IMG")), (3, index)) {
                            self.selected_image = Some(index);
                            tab = Some(Inspector::Image);
                        }
                        shown += 1;
                    }
                }
                }).response.rect.height();
                if shown == 0 {
                    let message = if query.is_empty() { "No media in this view." } else { "No media matches your search." };
                    ui.label(RichText::new(message).small().color(TEXT));
                } else if compact {
                    // Leave room to bring the final card's title into a short viewport.
                    ui.add_space((58.0 - viewport.height()).max(0.0));
                }
            });
        if let Some(tab) = tab { self.open_inspector(tab); }
    }

    fn open_primary_video(&mut self, ctx: &egui::Context) {
        if let Some(path) = rfd::FileDialog::new().add_filter("Video", &["mp4", "mov", "mkv", "avi", "webm"]).pick_file() {
            if self.project.duration() > 0.0 { self.dropped_videos = vec![path]; }
            else { self.import_video_paths(ctx, vec![path]); }
        }
    }

    fn lyric_generation_controls(&mut self,ui: &mut egui::Ui,ctx: &egui::Context) {
            let lines=ui.add_enabled_ui(!self.project.lock_lyrics, |ui| {
                self.lyrics_tool.panel(ui, &self.project, self.import_generation, self.selected_audio)
            }).inner;
            if let Some(lines)=lines {
                if self.project.lock_lyrics {self.status="Lyrics are locked. Transcription did not replace the lines.".into();}
                else {self.project.lyrics=lines; self.lyric_selection.clear(); self.modified(ctx);}
            }
    }
    fn inspector_panel(&mut self, ctx: &egui::Context) {
        let width = ctx.content_rect().width();
        let inspector_id = egui::Id::new("inspector");
        egui::SidePanel::right(inspector_id).resizable(true)
            .default_width((width * 0.26).clamp(260.0, 374.0)).width_range(250.0..=(width * 0.29).clamp(270.0, 410.0))
            .frame(workspace_ui::dock_frame(egui::Margin::symmetric(12, 9))).show(ctx, |ui| {
            self.chat.work_regions[1] = Some(ui.max_rect());
            let title = STEPS.iter().find(|(step, _)| *step == self.inspector.step())
                .map(|(_, name)| *name).expect("workflow step title");
            let title = format!("Inspector  ·  {title}");
            workspace_ui::panel_header(ui, &title, |ui| {
                if self.inspector == Inspector::Lyrics && self.lyric_selection.active.is_some() {
                    if workspace_ui::small_button(ui, "Animate").clicked() {
                        self.open_inspector(Inspector::Animate);
                        ctx.request_repaint();
                    }
                    if workspace_ui::small_button(ui, "Style").clicked() {
                        self.open_inspector(Inspector::Style);
                        ctx.request_repaint();
                    }
                }
            });
            if self.inspector.step() == Inspector::Style {
                ui.horizontal_wrapped(|ui| {
                    for (section, label) in LOOK_SECTIONS {
                        if ui.add(workspace_ui::option_button(section == self.inspector, label)).clicked() {
                            self.open_inspector(section);
                        }
                    }
                });
            }
            let lyric_scope = || self.lyric_selection.active
                .and_then(|i| self.project.lyrics.get(i).map(|_| format!("Selected lyric · Line {}", i + 1)));
            let scope = match self.inspector {
                Inspector::Lyrics | Inspector::Animate => lyric_scope().unwrap_or_else(|| "Entire project · Lyrics".into()),
                Inspector::Style => self.editing_look.and_then(|i| self.project.text_looks.get(i))
                    .map_or_else(|| "Entire project · Main style".into(), |look| format!("Text look · {}", look.name)),
                Inspector::Audio => self.selected_audio.and_then(|i| self.project.audio_tracks.get(i))
                    .map(|track| format!("Audio track · {}", track.name))
                    .or_else(|| self.project.song.as_deref().and_then(|path| path.file_name())
                        .map(|name| format!("Main song · {}", name.to_string_lossy())))
                    .unwrap_or_else(|| "Entire project · Audio mix".into()),
                Inspector::Media => "Entire project".into(),
                Inspector::Edit => self.selected_clip.and_then(|i| self.project.clips.get(i))
                    .map_or_else(|| "Entire project · Media".into(), |clip| format!("Video clip · {}", clip.name)),
                Inspector::Image => self.selected_image.and_then(|i| self.project.images.get(i))
                    .map_or_else(|| "Entire project · Overlays".into(), |image| format!("Image overlay · {}", image.name)),
                Inspector::VideoFx | Inspector::Export => "Entire project".into(),
            };
            // Scope line: what the controls below apply to.
            ui.horizontal(|ui| {
                let (dot, _) = ui.allocate_exact_size(egui::vec2(8.0, 14.0), egui::Sense::hover());
                ui.painter().circle_filled(dot.center(), 3.0, accent());
                ui.add(egui::Label::new(RichText::new(&scope).size(11.5).color(TEXT_DIM)).truncate())
                    .on_hover_text(scope.clone());
            });
            ui.add_space(2.0);
            let mut changed = false;
            egui::ScrollArea::vertical()
                .id_salt(("inspector_fields", self.inspector))
                .max_width(ui.available_width())
                .auto_shrink([false, false])
                .scroll_source(egui::scroll_area::ScrollSource { drag: false, ..Default::default() })
                .show(ui, |ui| {
            // Inspector body: one justified column so buttons share a width and rhythm.
            ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
            ui.spacing_mut().interact_size.y = 28.0;
            ui.spacing_mut().button_padding = egui::vec2(10.0, 5.0);
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.spacing_mut().slider_width = (ui.available_width() - 140.0).max(80.0);
            match self.inspector {
                Inspector::Lyrics => {
                    if ui.add_enabled(!self.project.lock_lyrics, workspace_ui::action("Import lyrics (.srt)")).clicked() {
                        self.import_lyrics(ctx);
                    }
                    changed |= self.lyric_panel(ui, ctx);
                }
                Inspector::Media => {
                    self.project_menu(ui, ctx);
                    if workspace_ui::button(ui, "Add main song").clicked() { self.import_song(ctx); }
                    if workspace_ui::button(ui, "Browse Medal clips").clicked() { self.library.open = true; }
                    if self.project.clips.is_empty() {
                        ui.label("Open a video from the Media Bin or drop one onto the editor.");
                    }
                }
                Inspector::Edit => {
                    if let Some(i) = self.selected_clip {
                        if i < self.project.clips.len() {
                            let start = self.project.clip_starts().nth(i).unwrap_or_default();
                            let clip = &mut self.project.clips[i];
                            ui.label(RichText::new(format!("V{}  ·  {}×{}  ·  {:.0} fps", clip.track.min(7) + 1, clip.width, clip.height, clip.fps)).small().color(TEXT));
                            let mut pinned = clip.timeline_start.is_some();
                            let (moved, _) = workspace_ui::section(ui, "Position", Some(&mut pinned), true, |ui| {
                                let mut changed = false;
                                if let Some(at) = &mut clip.timeline_start {
                                    ui.columns(2, |cols| {
                                        cols[0].label(RichText::new("Start").size(11.0).color(TEXT_DIM));
                                        changed |= cols[0].add(egui::DragValue::new(at).speed(0.05).range(0.0..=36000.0).suffix(" s")).changed();
                                        cols[1].label(RichText::new("Video track").size(11.0).color(TEXT_DIM));
                                        changed |= cols[1].add(egui::DragValue::new(&mut clip.track).prefix("V")).changed();
                                    });
                                } else {
                                    ui.label(RichText::new("Follows the previous clip. Switch on to place it freely.").size(11.0).color(TEXT_DIM));
                                }
                                changed
                            });
                            if moved {
                                clip.timeline_start = pinned.then_some(start);
                                if !pinned { clip.track = 0; }
                                changed = true;
                            }
                            changed |= workspace_ui::section(ui, "Speed", None, true, |ui| {
                                ui.add(crate::workspace_ui::compact_slider(&mut clip.speed, 0.25..=2.0, |s| s.text("Speed").suffix("×"))).changed()
                                    | ui.checkbox(&mut clip.muted, "Mute this clip's audio").changed()
                            }).1.unwrap_or(false);
                            let length = clip.duration();
                            let mut fades = clip.fade_in > 0.0 || clip.fade_out > 0.0;
                            let fades_open = fades;
                            let (faded, fade_edit) = workspace_ui::section(ui, "Fade", Some(&mut fades), fades_open, |ui| {
                                ui.add(crate::workspace_ui::compact_slider(&mut clip.fade_in, 0.0..=length, |s| s.text("Fade in (s)"))).changed()
                                    | ui.add(crate::workspace_ui::compact_slider(&mut clip.fade_out, 0.0..=length, |s| s.text("Fade out (s)"))).changed()
                            });
                            if faded {
                                let amount = if fades { (0.5f64).min(length / 4.0) as _ } else { 0.0 };
                                clip.fade_in = amount;
                                clip.fade_out = amount;
                                changed = true;
                            }
                            changed |= fade_edit.unwrap_or(false);
                            let (source_end, source_start) = (clip.source_end, clip.source_start);
                            changed |= workspace_ui::section(ui, "Source range", None, true, |ui| {
                                let mut changed = false;
                                ui.columns(2, |cols| {
                                    cols[0].label(RichText::new("In").size(11.0).color(TEXT_DIM));
                                    changed |= cols[0].add(egui::DragValue::new(&mut clip.source_start)
                                        .speed(0.05).range(0.0..=source_end-0.01).suffix(" s")).changed();
                                    cols[1].label(RichText::new("Out").size(11.0).color(TEXT_DIM));
                                    changed |= cols[1].add(egui::DragValue::new(&mut clip.source_end)
                                        .speed(0.05).range(source_start+0.01..=36000.0).suffix(" s")).changed();
                                });
                                ui.label(RichText::new(format!("Length on timeline  {:.2} s", clip.duration())).size(11.0).color(TEXT_DIM));
                                changed
                            }).1.unwrap_or(false);
                            ui.add_space(8.0);
                            if ui.add(egui::Button::new(RichText::new("Delete clip").color(Color32::from_rgb(240, 120, 110)))
                                .fill(Color32::from_rgb(52, 30, 32)).stroke((1.0, Color32::from_rgb(92, 46, 48)))).clicked() {
                                self.project.clips.remove(i);
                                self.selected_clip = None;
                                changed = true;
                            }
                            if !pinned && i > 0 && crate::workspace_ui::button(ui, "Move clip earlier").clicked() {
                                self.project.clips.swap(i, i-1);
                                self.selected_clip = Some(i-1); changed = true;
                            }
                            if !pinned && i+1 < self.project.clips.len()
                                && crate::workspace_ui::button(ui, "Move clip later").clicked() {
                                self.project.clips.swap(i, i+1);
                                self.selected_clip = Some(i+1); changed = true;
                            }
                        }
                    }
                    if self.selected_clip.is_none() { ui.label("Select a clip on the timeline to edit its settings."); }
                    changed |= workspace_ui::section(ui, "Timed speed", None, false, |ui| {
                        slow::controls(ui, &mut self.project, self.playhead)
                    }).1.unwrap_or(false);
                }
                Inspector::Audio => {
                    let track_name = self.selected_audio.and_then(|i| self.project.audio_tracks.get(i))
                        .map_or("Main song", |track| track.name.as_str());
                    egui::ComboBox::from_id_salt("mix_track").selected_text(track_name)
                        .wrap_mode(egui::TextWrapMode::Truncate).show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.selected_audio, None, "Main song");
                            for (index, track) in self.project.audio_tracks.iter().enumerate() {
                                ui.selectable_value(&mut self.selected_audio, Some(index), &track.name);
                            }
                        });
                    if let Some(clip) = self.selected_clip.and_then(|i| self.project.clips.get_mut(i))
                        .filter(|clip| clip.has_audio)
                    {
                        let mute = ui.checkbox(&mut clip.muted, "Mute selected video audio");
                        changed |= mute.changed();
                        mute.on_hover_text(&clip.name);
                    }
                    if let Some(i)=self.selected_audio {
                        if let Some(track) = self.project.audio_tracks.get(i) {
                            if ui.add_enabled(!self.project.lock_lyrics && track.range(self.project.duration()).is_some(),
                                workspace_ui::action("Generate lyrics from this clip")).clicked()
                            {
                                self.lyrics_tool.start_track(ctx, &self.project, i, self.import_generation);
                                self.open_inspector(Inspector::Lyrics);
                            }
                        }
                        if let Some(track)=self.project.audio_tracks.get_mut(i) {
                            changed |= ui.add(egui::DragValue::new(&mut track.start)
                                .speed(0.02).range(0.0..=36000.0).prefix("Timeline start: ").suffix("s")).changed();
                            changed |= ui.add(egui::DragValue::new(&mut track.source_start)
                                .speed(0.02).range(0.0..=36000.0).prefix("Source in: ").suffix("s")).changed();
                            changed |= ui.add(egui::DragValue::new(&mut track.length)
                                .speed(0.05).range(0.0..=36000.0).prefix("Length: ").suffix("s")).changed();
                            ui.label(RichText::new("Length 0: play to timeline end").small().color(TEXT));
                            changed |= ui.add(crate::workspace_ui::compact_slider(&mut track.volume, 0.0..=2.0, |s| s
                                .text("Track volume"))).changed();
                            changed |= ui.add(crate::workspace_ui::compact_slider(&mut track.fade_in, 0.0..=5.0, |s| s
                                .text("Fade in (s)"))).changed();
                            changed |= ui.add(crate::workspace_ui::compact_slider(&mut track.fade_out, 0.0..=5.0, |s| s
                                .text("Fade out (s)"))).changed();
                            changed |= ui.checkbox(&mut track.muted,"Mute track").changed();
                            if crate::workspace_ui::button(ui, "Delete audio track").clicked() {
                                self.project.audio_tracks.remove(i);
                                self.selected_audio=None; changed=true;
                            }
                        }
                    }
                    if self.selected_audio.is_none() {
                        if self.project.song.is_some() {
                            ui.label("Main song (legacy replacement track)");
                            changed |= ui.add(crate::workspace_ui::compact_slider(&mut self.project.song_volume, 0.0..=2.0, |s| s
                                .text("Main song volume"))).changed();
                            if crate::workspace_ui::button(ui, "Remove main song").clicked() {
                                self.project.song=None; self.project.song_duration=None; changed=true;
                            }
                        }
                    }
                    if crate::workspace_ui::button(ui, "+ Import sound / music").clicked() { self.import_audio_tracks(ctx); }
                    if workspace_ui::button(ui, "Add main song").clicked() { self.import_song(ctx); }
                    {
                        let caption_ranges: Vec<[f64; 2]> = self.project.lyrics.iter().map(|l| [l.start, l.end]).collect();
                        let ducking = &mut self.project.ducking;
                        let (mut on, was_on) = (ducking.enabled, ducking.enabled);
                        let (flipped, edited) = workspace_ui::section(ui, "Music ducking", Some(&mut on), was_on, |ui| {
                            let mut changed = false;
                            let mut level = ducking.level * 100.0;
                            if ui.add(crate::workspace_ui::compact_slider(&mut level, 0.0..=100.0, |s| s.text("Music under dialogue").suffix("%"))).changed() {
                                ducking.level = level / 100.0;
                                changed = true;
                            }
                            changed |= ui.add(crate::workspace_ui::compact_slider(&mut ducking.ramp, 0.05..=1.0, |s| s.text("Ramp (s)"))).changed();
                            ui.label(RichText::new(format!("{} dialogue ranges", ducking.merged().len())).size(11.0).color(TEXT_DIM));
                            if workspace_ui::button(ui, "Use caption timing").clicked() { ducking.ranges = caption_ranges.clone(); changed = true; }
                            changed
                        });
                        if flipped {
                            ducking.enabled = on;
                            if on && ducking.ranges.is_empty() { ducking.ranges = caption_ranges; }
                            changed = true;
                        }
                        changed |= edited.unwrap_or(false);
                    }
                    workspace_ui::section(ui, "Project audio mix", None, false, |ui| {
                        changed |= ui.checkbox(&mut self.project.end_at_audio, "Stop at last video/audio item").changed();
                        changed |= ui.checkbox(&mut self.project.mix_game_audio, "Mix gameplay audio with music").changed();
                        if self.selected_audio.is_some() && self.project.song.is_some() {
                            if crate::workspace_ui::button(ui, "Edit main song").clicked() { self.selected_audio = None; }
                        }
                    });
                }
                Inspector::Style => { changed |= self.style_panel(ui); }
                Inspector::VideoFx => {
                    let id = ui.make_persistent_id("video_fx_page");
                    let mut tab = ui.data(|data| data.get_temp::<bool>(id).unwrap_or(false));
                    if ui.data_mut(|d|d.remove_temp::<bool>(egui::Id::new("open_subject_mask")))==Some(true) {tab=true;}
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut tab, false, "Effects");
                        ui.selectable_value(&mut tab, true, "Chroma Key");
                    });
                    ui.data_mut(|data| data.insert_temp(id, tab));
                    if tab {
                        changed |= self.chroma_controls(ui, ctx);
                    } else {
                    if self.key_view.take().is_some() { self.request_frame(ctx); }
                    changed |= self.project.video_effects.controls(ui);
                    workspace_ui::section(ui, "Timed adjustments", None, false, |ui| {
                        changed |= crate::effects::adjustment_controls(ui, &mut self.project, self.playhead);
                    });
                    workspace_ui::section(ui, "Motion blur", None, self.project.motion_blur, |ui| {
                        changed |= ui.checkbox(&mut self.project.motion_blur,
                            "Motion blur (shared renderer)").changed();
                        if self.project.motion_blur {
                            let mut angle = self.project.shutter_angle.unwrap_or(180.0);
                            if ui.add(crate::workspace_ui::compact_slider(&mut angle, 0.0..=1080.0, |s| s.text("Shutter angle"))).changed() {
                                self.project.shutter_angle = Some(angle);
                                changed = true;
                            }
                            if ui.checkbox(&mut self.project.smooth_shutter, "Longer shutter").changed() {
                                self.project.shutter_angle = Some(angle);
                                changed = true;
                            }
                            changed |= ui.add(crate::workspace_ui::compact_slider(&mut self.project.motion_samples, 2..=12, |s| s
                                .text("Shutter samples"))).changed();
                        }
                    });
                    }
                }
                Inspector::Image => {
                    let bars_open = self.project.bars.height_pct > 0.0 || !self.project.cinematic_bars.is_empty();
                    workspace_ui::section(ui, "Cinematic bars", None, bars_open, |ui| changed |= self.cinema_controls(ui));
                    if let Some(i) = self.selected_image {
                        if let Some(image) = self.project.images.get_mut(i) {
                            changed |= ui.add(egui::DragValue::new(&mut image.start)
                                .speed(0.05).range(0.0..=36000.0).prefix("Start: ").suffix("s")).changed();
                            changed |= ui.add(egui::DragValue::new(&mut image.end)
                                .speed(0.05).range(0.0..=36000.0).prefix("End: ").suffix("s")).changed();
                            changed |= ui.add(crate::workspace_ui::compact_slider(&mut image.x_pct, 0.0..=100.0, |s| s
                                .text("Horizontal %"))).changed();
                            changed |= ui.add(crate::workspace_ui::compact_slider(&mut image.y_pct, 0.0..=100.0, |s| s
                                .text("Vertical %"))).changed();
                            changed |= ui.add(crate::workspace_ui::compact_slider(&mut image.width_pct, 2.0..=100.0, |s| s
                                .text("Size %"))).changed();
                            changed |= ui.add(crate::workspace_ui::compact_slider(&mut image.rotation, -360.0..=360.0, |s| s.text("Rotation (degrees)"))).changed();
                            changed |= ui.add(egui::DragValue::new(&mut image.fade_ms).range(0.0..=3600000.0).prefix("Fade in/out ").suffix(" ms")).changed();
                            changed |= ui.add(crate::workspace_ui::compact_slider(&mut image.blur, 0.0..=100.0, |s| s.text("Blur"))).changed();
                            changed |= ui.add(crate::workspace_ui::compact_slider(&mut image.opacity, 0.0..=100.0, |s| s
                                .text("Opacity %"))).changed();
                            workspace_ui::section(ui, "Image keyframes", None, false, |ui| {
                                let length=(image.end-image.start).max(0.1);
                                ui.horizontal_wrapped(|ui| {
                                    if crate::workspace_ui::button(ui, "+ Key at playhead").clicked() {
                                        image.keyframes.push(model::ImageKeyframe {
                                            time:(self.playhead-image.start).clamp(0.0,length),
                                            x_pct:image.x_pct,y_pct:image.y_pct,width_pct:image.width_pct,
                                            opacity_pct:100.0,..Default::default()
                                        }); changed=true;
                                    }
                                    if crate::workspace_ui::button(ui, "Fade in").clicked() {
                                        image.keyframes=vec![
                                            model::ImageKeyframe {time:0.0,opacity_pct:0.0,x_pct:image.x_pct,
                                                y_pct:image.y_pct,width_pct:image.width_pct,..Default::default()},
                                            model::ImageKeyframe {time:0.45_f64.min(length),x_pct:image.x_pct,
                                                y_pct:image.y_pct,width_pct:image.width_pct,..Default::default()}];
                                        changed=true;
                                    }
                                    if crate::workspace_ui::button(ui, "Slow rise").clicked() {
                                        image.keyframes=vec![
                                            model::ImageKeyframe {time:0.0,rotation_offset:0.0,y_pct:image.y_pct+12.0,
                                                x_pct:image.x_pct,width_pct:image.width_pct,opacity_pct:0.0,
                                                easing:"out".into()},
                                            model::ImageKeyframe {time:1.2_f64.min(length),y_pct:image.y_pct,
                                                x_pct:image.x_pct,width_pct:image.width_pct,..Default::default()}];
                                        changed=true;
                                    }
                                });
                                let mut remove_key=None;
                                for (ki,key) in image.keyframes.iter_mut().enumerate() {
                                    ui.collapsing(format!("Key {} · {:.2}s",ki+1,key.time),|ui| {
                                        changed |= ui.add(egui::DragValue::new(&mut key.time)
                                            .speed(0.01).range(0.0..=length).prefix("At: ").suffix("s")).changed();
                                        changed |= ui.add(crate::workspace_ui::compact_slider(&mut key.x_pct, -100.0..=200.0, |s| s
                                            .text("X %"))).changed();
                                        changed |= ui.add(crate::workspace_ui::compact_slider(&mut key.y_pct, -100.0..=200.0, |s| s
                                            .text("Y %"))).changed();
                                        changed |= ui.add(crate::workspace_ui::compact_slider(&mut key.width_pct, 1.0..=100.0, |s| s
                                            .text("Size %"))).changed();
                                        changed |= ui.add(crate::workspace_ui::compact_slider(&mut key.opacity_pct, 0.0..=100.0, |s| s
                                            .text("Opacity %"))).changed();
                                        changed |= ui.add(egui::DragValue::new(&mut key.rotation_offset).range(-3600.0..=3600.0).prefix("Rotation offset ").suffix("°")).changed();
                                        egui::ComboBox::from_id_salt(("image_ease",i,ki))
                                            .icon(crate::workspace_ui::chevron).selected_text(&key.easing).show_ui(ui,|ui|{
                                                for value in ["linear","in","out","inout","hold"] {
                                                    changed |= crate::workspace_ui::choice(ui, &mut key.easing,value.into(),value).changed();
                                                }
                                            });
                                        if crate::workspace_ui::button(ui, "Remove keyframe").clicked() {remove_key=Some(ki);}
                                    });
                                }
                                if let Some(ki)=remove_key {image.keyframes.remove(ki);changed=true;}
                            });
                            if crate::workspace_ui::button(ui, "Remove image").clicked() {
                                self.project.images.remove(i);
                                self.selected_image = None;
                                changed = true;
                            }
                        }
                    }
                    if crate::workspace_ui::button(ui, "+ Add image").clicked() { self.import_images(ctx); }

                }
                Inspector::Animate => {
                    let selected = self.lyric_selection.active.filter(|&i| i < self.project.lyrics.len());
                    if let Some(i) = selected {
                        if self.project.lock_lyrics { ui.label("Unlock Lyrics in Tracks to edit keyframes."); }
                        else { changed |= self.lyric_keyframes(ui, i, true); }
                    }
                    let open = selected.is_none() || self.project.lock_lyrics;
                    workspace_ui::section(ui, "Project lyric animation", None, open, |ui| changed |= style_panel::animation_fields(ui, &mut self.project.style));
                }
                Inspector::Export => {
                    workspace_ui::eyebrow(ui, "Output");
                    changed |= ui.text_edit_singleline(&mut self.project.name).changed();
                    changed |= ui.add(crate::workspace_ui::compact_slider(&mut self.project.fps, 24.0..=240.0, |s| s
                        .text("Frames/sec"))).changed();
                    ui.horizontal(|ui| {
                        if crate::workspace_ui::button(ui, "720p").clicked() {
                            self.project.export_width = 1280;
                            self.project.export_height = 720;
                            changed = true;
                        }
                        if crate::workspace_ui::button(ui, "1080p").clicked() {
                            self.project.export_width = 1920;
                            self.project.export_height = 1080;
                            changed = true;
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        for (label,w,h) in [("Portrait 9:16",1080,1920),("Square 1:1",1080,1080),("Portrait 4:5",1080,1350)] {
                            if crate::workspace_ui::button(ui, label).clicked() {self.project.export_width=w;self.project.export_height=h;changed=true;}
                        }
                    });
                    self.export_settings.controls(ui,self.project.duration());
                    ui.checkbox(&mut self.hardware_export, "NVIDIA hardware encoder (fallback to CPU)");
                    if ui.add_enabled(self.project.duration() > 0.0,
                        crate::workspace_ui::primary("Export / Add to queue...")).clicked() { self.export(); }
                    if self.project.duration() <= 0.0 { ui.small("Add media or lyrics to export video."); }
                    if ui.add_enabled(!self.project.lyrics.is_empty(), workspace_ui::action("Save lyrics (.srt)")).clicked() {
                        self.export_srt();
                    }
                    ui.separator();
                    ui.label(RichText::new("Export queue").strong());
                    if self.export_running.is_none() && self.export_queue.is_empty() { ui.small("Queue is empty"); }
                    if let Some(request) = &self.export_running {
                        ui.label(format!("Rendering: {}",request.path.display()));
                        if let Some(cancel) = &self.export_cancel {
                            use std::sync::atomic::Ordering;
                            if ui.add_enabled(!cancel.load(Ordering::Acquire), crate::workspace_ui::action("Cancel export")).clicked() {
                                cancel.store(true, Ordering::Release);
                            }
                        }
                        if let Some(progress) = self.export_progress {
                            ui.add(egui::ProgressBar::new(progress).show_percentage());
                        }
                    }
                    let mut remove = None;
                    for (index,request) in self.export_queue.iter().enumerate() {
                        ui.horizontal(|ui| {
                            ui.label(format!("{} · {}",index+1,request.path.display()));
                            if crate::workspace_ui::small_button(ui, "Remove").clicked() {remove=Some(index);}
                        });
                    }
                    if let Some(index) = remove { self.export_queue.remove(index); }
                    let mut retry = None;
                    for entry in &self.export_finished {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(format!("{} · {}",entry.outcome,entry.path.display()));
                            if let Some(request) = &entry.retry {
                                if crate::workspace_ui::small_button(ui, "Retry").clicked() { retry = Some(request.clone()); }
                            }
                        });
                    }
                    if let Some(request) = retry {
                        self.export_queue.push_back(request);
                        self.start_next_export();
                    }
                    ui.label(RichText::new("Export quality is independent of Lite preview scaling.")
                        .small().color(TEXT));
                }
            }
            });
            });
            if changed { self.queue_preview_refresh(ctx); }
        });
        Self::reset_divider(ctx, inspector_id);
    }

    fn handle_drop(&mut self, ctx: &egui::Context) {
        let files = ctx.input(|i| i.raw.dropped_files.clone());
        if !files.is_empty() {
            let videos: Vec<PathBuf> = files.into_iter().filter_map(|f| f.path)
                .filter(|p| p.extension().and_then(|e| e.to_str()).is_some_and(|e|
                    matches!(e.to_ascii_lowercase().as_str(), "mp4" | "mov" | "mkv" | "avi" | "webm")))
                .collect();
            if videos.is_empty() {
                self.status = "Drop an MP4, MOV, MKV, AVI or WebM video here.".into();
            } else {
                self.dropped_videos = videos;
            }
        }
        if self.dropped_videos.is_empty() { return; }
        let mut choice = None;
        egui::Window::new("Open video")
            .collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(format!("{} video file(s) selected", self.dropped_videos.len()));
                ui.label("Create a new named project, or add these clips to the open one.");
                ui.horizontal(|ui| {
                    if crate::workspace_ui::button(ui, "New project from video").clicked() { choice = Some(1); }
                    if crate::workspace_ui::button(ui, "Add to current").clicked() { choice = Some(2); }
                    if crate::workspace_ui::button(ui, "Cancel").clicked() { choice = Some(0); }
                });
            });
        if let Some(action) = choice {
            let files = std::mem::take(&mut self.dropped_videos);
            match action {
                1 => self.new_project_from_video(ctx, files),
                2 => self.import_video_paths(ctx, files),
                _ => {}
            }
        }
    }

    fn beat_marks(&self) -> beats::Marks<'_> {
        beats::Source::active(&self.project, self.selected_audio)
            .map(|source| beats::BeatMarkers::marks(&self.project, &source)).unwrap_or_default()
    }

    fn split_at_playhead(&mut self, ctx: &egui::Context) {
        let snapped = if self.beat_markers.snap {
            self.beat_marks().nearest(self.playhead, beats::SNAP_SECONDS, 0.0, self.project.duration())
        } else { None };
        if let Some(index) = self.selected_audio.filter(|&i| self.inspector == Inspector::Audio && i < self.project.audio_tracks.len()) {
            let item = bar_edit::Item::Audio(index);
            let (start, end) = item.times(&self.project);
            let at = snapped.filter(|&time| time > start + 0.08 && time < end - 0.08).unwrap_or(self.playhead);
            if at > start + 0.08 && at < end - 0.08 {
                self.playhead = at;
                self.apply_timeline_action(ctx, item, at, timeline_edit::Action::Split);
            }
            return;
        }
        if let Some(time) = self.project.split_near_beat(self.playhead, snapped) {
            self.playhead = time;
            self.modified(ctx);
        }
    }

    fn timeline_source_end(&self, item: bar_edit::Item) -> f64 {
        match item {
            bar_edit::Item::Clip(i) => {
                let clip = &self.project.clips[i];
                clip.media_duration.or_else(|| self.filmstrips.duration(&clip.path))
                    .unwrap_or_else(|| self.project.clips.iter().filter(|c| c.path == clip.path)
                        .map(|c| c.source_end).fold(clip.source_end, f64::max))
            }
            bar_edit::Item::Audio(i) => {
                let track = &self.project.audio_tracks[i];
                track.media_duration.or_else(|| self.waves.duration(&track.path)).unwrap_or(0.0)
            }
            _ => 0.0,
        }
    }

    fn timeline(&mut self, ctx: &egui::Context) {
        let total = self.project.full_duration();
        let trim_space = if self.inspector == Inspector::Audio {
            self.selected_audio.and_then(|i| self.project.audio_tracks.get(i).map(|track| {
                track.start + (self.timeline_source_end(bar_edit::Item::Audio(i)) - track.source_start) / track.effective_speed()
            }))
        } else {
            self.selected_clip.and_then(|i| self.project.clips.get(i).zip(self.project.clip_starts().nth(i)).map(|(clip, start)| {
                start + (self.timeline_source_end(bar_edit::Item::Clip(i)) - clip.source_start) / clip.effective_speed()
            }))
        };
        let height = ctx.content_rect().height();
        let loaded = total > 0.0;
        let compact = height < 680.0;
        let min_height = if compact { 128.0 } else { 150.0 };
        let max_height = height * if compact { 0.41 } else { 0.56 };
        let default_height = if loaded {
            (height * if compact { 0.36 } else { 0.43 }).clamp(min_height, 394.0)
        } else { min_height };
        let timeline_id = egui::Id::new(("timeline_header_transport", loaded, compact));
        egui::TopBottomPanel::bottom(timeline_id).resizable(true)
            .default_height(default_height).height_range(min_height..=max_height.max(min_height))
            .frame(workspace_ui::dock_frame(egui::Margin::symmetric(9, 6))).show(ctx, |ui| {
            self.chat.work_regions[0] = Some(ui.max_rect());
            ui.set_min_height(ui.available_height());
            let duration = total.max(trim_space.unwrap_or_default()).max(0.1);
            let fraction=(self.playhead/duration).clamp(0.0,1.0);
            ui.horizontal(|ui| {
                if ui.add_enabled(total>0.0,workspace_ui::capsule("Split", false)).on_hover_text("Split at playhead (S)").clicked() { self.split_at_playhead(ctx); }
                if !self.project.lyrics.is_empty() && ui.add(workspace_ui::capsule("Select lyrics", false))
                    .on_hover_text("Select all lyrics. Drag in empty lyric lane space to select a region.").clicked()
                {
                    self.lyric_filter = 0;
                    self.select_visible_lyrics();
                    self.open_inspector(Inspector::Lyrics);
                }
                self.timeline_view.snap_control(ui);
                self.timeline_view.controls(ui, fraction);
                let wide = ui.available_width() >= 620.0;
                let mut extras = |ui: &mut egui::Ui| {
                crate::workspace_ui::menu_button(ui, "Clip",|ui|{
                    if crate::workspace_ui::button(ui, "Add video").clicked(){self.import_video(ctx);ui.close();}
                    if crate::workspace_ui::button(ui, "Join next clip at playhead").clicked(){
                        let joined=self.project.clip_at(self.playhead).is_some_and(|(i,_)|self.project.join_next_clip(i));
                        if joined {self.selected_clip=self.project.clip_at(self.playhead).map(|(i,_)|i);self.modified(ctx);}
                        else {self.status="Place the playhead on the first half of a matching split pair.".into();}
                        ui.close();
                    }
                    if crate::workspace_ui::button(ui, "Close video gaps").clicked(){
                        let gaps=self.project.video_gaps();
                        if !gaps.is_empty(){self.project.close_gaps(&gaps,false);self.playhead=self.playhead.min(self.project.duration());self.modified(ctx);}
                        else {self.status="No video gaps to close.".into();}
                        ui.close();
                    }
                });
                crate::workspace_ui::menu_button(ui, "Audio ⏷",|ui|{
                    if crate::workspace_ui::button(ui, "Add audio").clicked(){self.import_audio_tracks(ctx);ui.close();}
                    if crate::workspace_ui::button(ui, "Audio mixer").clicked(){self.inspector=Inspector::Audio;self.show_inspector=true;ui.close();}
                });
                crate::workspace_ui::menu_button(ui, "Layers ⏷",|ui|{
                    if crate::workspace_ui::button(ui, "Add image").clicked(){self.import_images(ctx);ui.close();}
                    if crate::workspace_ui::button(ui, "Overlays").clicked(){self.inspector=Inspector::Image;self.show_inspector=true;ui.close();}
                });
                crate::workspace_ui::menu_button(ui, "Effects ⏷",|ui|{if crate::workspace_ui::button(ui, "Video FX").clicked(){self.inspector=Inspector::VideoFx;self.show_inspector=true;ui.close();}
                    if crate::workspace_ui::button(ui, "Add cinematic bars").clicked(){self.add_cinema(ctx);ui.close();}});
                if crate::workspace_ui::button(ui, "Tracks ⏷").clicked() {
                    let settings=track_dialog::Settings::current(&self.project,self.video_lane_height);
                    self.track_dialog.open(settings,self.import_generation);
                    ctx.request_repaint();
                }
                ui.separator();
                crate::workspace_ui::menu_button(ui, "Track size", |ui| {
                    ui.add(workspace_ui::compact_slider(&mut self.video_lane_height, 112.0..=280.0, |s| s.text("Video height")));
                    ui.add(workspace_ui::compact_slider(&mut self.audio_lane_height, 40.0..=96.0, |s| s.text("Audio height")));
                    ui.label("Drag the top edge of the timeline to resize it.");
                });
                self.timeline_view.follow_control(ui);
                let beat_source = beats::Source::active(&self.project, self.selected_audio);
                crate::workspace_ui::menu_button(ui, "Beats", |ui| {
                    self.beat_markers.toolbar(ui, beat_source.as_ref(), &self.project);
                    let has_beats = !beats::timeline_beats(&self.project).is_empty();
                    ui.separator();
                    for (code, label, tip) in [(1u8, "Cut on every beat", "Splits the video on each beat from the playhead on"),
                        (2, "Cut every 2 beats", "Splits on every second beat from the playhead on"),
                        (3, "Snap cuts to beats", "Moves each existing cut onto the nearest beat")] {
                        if ui.add_enabled(has_beats, workspace_ui::action(label)).on_hover_text(tip)
                            .on_disabled_hover_text("Detect beats first").clicked() {
                            ui.data_mut(|d| d.insert_temp(egui::Id::new("beat_cut_action"), code));
                            ui.close();
                        }
                    }
                });
                };
                if wide { extras(ui); } else { crate::workspace_ui::menu_button(ui, "More", extras); }
                if let Some(code) = ui.data_mut(|d| d.remove_temp::<u8>(egui::Id::new("beat_cut_action"))) {
                    let changed = match code {
                        1 => beats::cut_on_beats(&mut self.project, 1, self.playhead),
                        2 => beats::cut_on_beats(&mut self.project, 2, self.playhead),
                        _ => beats::snap_cuts_to_beats(&mut self.project),
                    };
                    if changed > 0 { self.modified(ctx); }
                }
            });
            let animate_facets = workspace_ui::ambient_motion_enabled(ctx);
            if total<=0.0 {
                ui.separator();
                let rect = ui.available_rect_before_wrap();
                let painter = ui.painter_at(rect);
                painter.rect_filled(rect, 8, BG);
                self.timeline_wave.paint(&painter, rect, animate_facets);
                ui.horizontal(|ui|{ui.label("Video");
                    if crate::workspace_ui::button(ui, "Add video").clicked(){self.import_video(ctx);}
                    ui.label(RichText::new("Start with a clip to place lyrics and audio.").size(11.0).color(TEXT));
                });
                return;
            }
            ui.separator();
            self.filmstrips.update(ctx,&self.project.clips);
            let (active_color, overview_seek) = ui.horizontal(|ui|{ui.label(RichText::new("Overview").size(11.0).color(TEXT_DIM));self.timeline_view.overview(ui,(self.playhead / total).clamp(0.0, 1.0),&self.project,&self.filmstrips,self.frame.as_ref())}).inner;
            if let Some((fraction, dragging)) = overview_seek {
                if dragging { self.scrub(ctx, fraction * total); }
                else { self.seek(ctx, fraction * total); }
            }
            self.waves.update(ctx,&self.project);
            let mut order: Vec<_> = (0..self.project.lyrics.len()).collect();
            order.sort_by(|&a,&b| self.project.lyrics[a].start.total_cmp(&self.project.lyrics[b].start));
            let mut row_ends=Vec::new();
            let mut lyric_rows=vec![0;order.len()];
            for i in order {
                let cue=&self.project.lyrics[i];
                let lane=row_ends.iter().position(|end| *end<=cue.start+0.000001).unwrap_or(row_ends.len());
                if lane==row_ends.len(){row_ends.push(0.0);}
                row_ends[lane]=cue.end.max(cue.start+0.25);
                lyric_rows[i]=lane;
            }
            let extra_lyrics=row_ends.len().saturating_sub(1) as f32*44.0;
            let (image_rows, image_count) = bar_edit::lanes(self.project.images.iter().map(|v| (v.start,v.end)));
            let (slow_rows, slow_count) = bar_edit::lanes(self.project.slows.iter().map(|v| (v.start,v.end)));
            let (adjustment_rows, adjustment_count) = bar_edit::lanes(self.project.adjustments.iter().map(|v| (v.start,v.end)));
            let clip_height = (self.video_lane_height * 0.5 - 12.0).clamp(44.0, 128.0);
            let track_pitch = clip_height + 8.0;
            let video_height = self.project.clips.iter().enumerate().map(|(i, clip)| {
                let id = egui::Id::new(("timeline_item", "clip", i));
                let shift = ui.data(|data| data.get_temp::<(f64, f64, i32)>(id)).map_or(0, |(_, _, shift)| shift);
                (clip.track.min(7) as i32 + shift).clamp(0, 7) as u32
            }).max().map_or(0.0, |track| (track + 1) as f32 * track_pitch);
            let audio_top = 20.0 + video_height;
            let audio_offset = self.project.audio_tracks.len() as f32 * self.audio_lane_height;
            let music_top = audio_top + audio_offset;
            let lyrics_top = music_top + if self.project.song.is_some() { 40.0 } else { 0.0 };
            let overlays_top = lyrics_top + extra_lyrics + 44.0;
            let cinema_top = overlays_top + image_count as f32 * 40.0;
            let cinema: Vec<_> = self.project.cinema_layers().enumerate()
                .filter_map(|(i, bars)| bars.range(total).map(|range| (i, range))).collect();
            let slow_top = cinema_top + cinema.len() as f32 * 40.0;
            let adjustment_top = slow_top + slow_count as f32 * 40.0;
            let rows_height = adjustment_top + adjustment_count as f32 * 40.0;
            let track_area_height = ui.available_height().max(rows_height + 4.0);
            egui::ScrollArea::vertical()
                .id_salt("timeline_tracks")
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .show(ui, |ui| {
            let (row_rect, _) = ui.allocate_exact_size(
                egui::vec2(ui.available_width(), track_area_height), egui::Sense::click_and_drag());
            let mut visible=row_rect;
            visible.min.x+=workspace_ui::TRACK_HEADER_WIDTH;
            let response=ui.interact(visible,ui.id().with("timeline_scrub"),egui::Sense::click_and_drag());
            let rect = self.timeline_view.canvas(ui,visible,fraction,self.playing);
            let painter = ui.painter_at(visible);
            painter.rect_filled(visible, 4.0, BG);
            viewport::graph_texture(&painter,rect,visible,duration,&self.project,&self.filmstrips,active_color);
            self.timeline_wave.paint_with_opacity(&ui.painter_at(row_rect), row_rect, animate_facets, 0.05);
            // Track headers: name, colour chip and per-track visibility / mute / lock toggles.
            use workspace_ui::{TrackGlyph, TrackHeader};
            let mut headers: Vec<TrackHeader> = Vec::new();
            let video_color = Color32::from_rgb(86, 140, 220);
            let audio_color = Color32::from_rgb(70, 200, 140);
            let lyric_color = Color32::from_rgb(222, 178, 72);
            let fx_color = Color32::from_rgb(170, 120, 220);
            if video_height > 0.0 {
                headers.push(TrackHeader::new("V1", "Video", 20.0, audio_top, video_color)
                    .toggle(TrackGlyph::Eye, !self.project.show_video, 0)
                    .toggle(TrackGlyph::Speaker, self.project.mute_video, 1));
            }
            for (i, track) in self.project.audio_tracks.iter().enumerate() {
                let top = audio_top + i as f32 * self.audio_lane_height;
                headers.push(TrackHeader::new(&format!("A{}", i + 1), &track.name, top, top + self.audio_lane_height, audio_color)
                    .toggle(TrackGlyph::Speaker, track.muted, 100 + i));
            }
            if self.project.song.is_some() {
                headers.push(TrackHeader::new("M", "Music", music_top, music_top + 40.0, audio_color)
                    .toggle(TrackGlyph::Eye, !self.project.show_audio, 2)
                    .toggle(TrackGlyph::Speaker, self.project.mute_audio, 3));
            }
            headers.push(TrackHeader::new("L", "Lyrics", lyrics_top, overlays_top, lyric_color)
                .toggle(TrackGlyph::Eye, !self.project.show_lyrics, 4)
                .toggle(TrackGlyph::Lock, self.project.lock_lyrics, 5));
            if !self.project.images.is_empty() {
                headers.push(TrackHeader::new("O", "Overlays", overlays_top, cinema_top, fx_color)
                    .toggle(TrackGlyph::Eye, !self.project.show_images, 6));
            }
            for (row, (i, _)) in cinema.iter().enumerate() {
                let top = cinema_top + row as f32 * 40.0;
                headers.push(TrackHeader::new("C", &format!("Cinema {}", i + 1), top, top + 40.0, fx_color));
            }
            if !self.project.slows.is_empty() {
                headers.push(TrackHeader::new("S", "Slow motion", slow_top, adjustment_top, fx_color));
            }
            if !self.project.adjustments.is_empty() {
                headers.push(TrackHeader::new("FX", "Adjustments", adjustment_top, rows_height, fx_color)
                    .toggle(TrackGlyph::Eye, !self.project.show_adjustments, 7));
            }
            let column = egui::Rect::from_min_max(row_rect.min, egui::pos2(visible.left(), row_rect.bottom()));
            for toggle in workspace_ui::track_headers(ui, column, visible, &headers) {
                match toggle {
                    0 => self.project.show_video = !self.project.show_video,
                    1 => self.project.mute_video = !self.project.mute_video,
                    2 => self.project.show_audio = !self.project.show_audio,
                    3 => self.project.mute_audio = !self.project.mute_audio,
                    4 => self.project.show_lyrics = !self.project.show_lyrics,
                    5 => self.project.lock_lyrics = !self.project.lock_lyrics,
                    6 => self.project.show_images = !self.project.show_images,
                    7 => self.project.show_adjustments = !self.project.show_adjustments,
                    n if n >= 100 => if let Some(track) = self.project.audio_tracks.get_mut(n - 100) { track.muted = !track.muted; },
                    _ => continue,
                }
                self.modified(ctx);
            }

            let grid = viewport::ruler(ui,rect,visible,duration);
            self.beat_marks().paint(ui, rect, visible, duration);
            let mut bars = Vec::new();
            let row_y = rect.min.y+20.0;

            let mut close_gap=None;
            for (index,(a,b)) in self.project.video_gaps().into_iter().enumerate(){
                let x=|t:f64|rect.left()+rect.width()*(t/duration) as f32;
                let bounds = egui::Rect::from_min_max(egui::pos2(x(a), row_y + 2.0),
                    egui::pos2(x(b), rect.top() + audio_top - 2.0));
                let gap = bounds.intersect(painter.clip_rect());
                if !gap.is_positive() { continue; }
                let hit = ui.interact(gap, ui.id().with(("gap", index)), egui::Sense::click());
                workspace_ui::timeline_gap(&painter, bounds, b - a, hit.hovered());
                if hit.double_clicked(){close_gap=Some(((a,b),ui.input(|i|i.modifiers.shift)));}
                else if hit.clicked(){if let Some(pos)=hit.interact_pointer_pos(){self.seek(ctx,((pos.x-rect.left())/rect.width()) as f64*duration);}}
                hit.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(format!(
                    "Video gap · {:.2}s\nDouble-click to close. Hold Shift to move later audio, lyrics, images and slow motion too.", b - a));
            }
            if let Some((gap,all))=close_gap{
                self.project.close_gaps(&[gap],all);self.playhead=self.playhead.min(self.project.duration());self.modified(ctx);
            }
            for (i,t) in self.project.paint_order() {
                let clip=&self.project.clips[i];
                let x0 = rect.left() + rect.width() * (t / duration) as f32;
                let played=((self.playhead-t)/clip.duration().max(0.001)).clamp(0.0,1.0);
                let t = t + clip.duration();
                let row_y=row_y+4.0+clip.track.min(7) as f32*track_pitch;
                let x1 = rect.left() + rect.width() * (t / duration) as f32;
                let r = egui::Rect::from_min_max(egui::pos2(x0,row_y),
                    egui::pos2(x1.max(x0+1.0), row_y+clip_height));
                bars.push((bar_edit::Item::Clip(i),r));
                let id = egui::Id::new(("timeline_item", "clip", i));
                let r = bar_edit::preview_rect(ui, id, r,
                    bar_edit::Item::Clip(i),
                    &self.project, f64::from(rect.width()) / duration, track_pitch);

                let selected = self.selected_clip == Some(i);
                let color = viewport::media_color(clip.timeline_color);
                painter.rect_filled(r, 3.0, BG.lerp_to_gamma(color, 0.45));
                let clip_painter=painter.with_clip_rect(r.intersect(painter.clip_rect()));
                self.filmstrips.paint(&clip_painter,clip,r.shrink(1.0),if selected {205} else {142});
                self.waves.paint(&clip_painter,&clip.path,r,clip.source_start,clip.source_end,played);
                let caption_rect = egui::Rect::from_min_max(egui::pos2(r.left(),r.bottom()-22.0),r.max);
                clip_painter.rect_filled(caption_rect,2,Color32::from_black_alpha(195));
                clip_painter.hline(r.x_range(), r.top() + 2.0, (3.0, color));
                let hovered = ui.input(|input| input.pointer.hover_pos()
                    .is_some_and(|pos| clip_painter.clip_rect().contains(pos)));
                workspace_ui::timeline_outline(&clip_painter, r, color, selected || hovered);
                let [trim_start, _] = bar_edit::clip_trim_grips(r);
                workspace_ui::timeline_label(&clip_painter, caption_rect.shrink2(egui::vec2(trim_start.width(), 0.0)),
                    &format!("{} · {:.2}x{}",clip.name,clip.effective_speed(),if clip.muted { " · Muted" } else { "" }));
                bar_edit::paint_clip_trim_grips(ui, &clip_painter, id, r, selected);
            }
            let audio_y = rect.top() + audio_top;
            for (i,track) in self.project.audio_tracks.iter().enumerate() {
                if let Some((a,b))=track.range(total) {
                    let x0=rect.left()+rect.width()*(a/duration) as f32;
                    let x1=rect.left()+rect.width()*(b/duration) as f32;
                    let yy=audio_y+i as f32*self.audio_lane_height;
                    let r=egui::Rect::from_min_max(egui::pos2(x0,yy),
                        egui::pos2(x1.max(x0+1.0),yy+self.audio_lane_height-5.0));
                    bars.push((bar_edit::Item::Audio(i), r));
                let id = egui::Id::new(("timeline_item", "audio", i));
                let r = bar_edit::preview_rect(ui, id, r,
                    bar_edit::Item::Audio(i),
                    &self.project, f64::from(rect.width()) / duration, track_pitch);

                    let color = track.timeline_color.map_or(Color32::from_gray(170),
                        |rgb| viewport::media_color(Some(rgb)));
                    let strength = if self.selected_audio == Some(i) { 0.55 } else { 0.33 };
                    painter.rect_filled(r, 2.0, BG.lerp_to_gamma(color, strength));
                    painter.hline(r.x_range(), r.top() + 1.0, (2.0, color));
                    let clipped = painter.with_clip_rect(r.intersect(painter.clip_rect()));
                    let (start, end, _) = ui.data(|data| data.get_temp::<(f64, f64, i32)>(id)).unwrap_or((a, b, 0));
                    let length = end - start;
                    let speed = track.effective_speed();
                    let source_start = if (length - (b - a)).abs() > 1e-6 {
                        (track.source_start + (start - a) * speed).max(0.0)
                    } else { track.source_start };
                    let wave = r.with_min_y(r.top() + 4.0).with_max_y(r.bottom() - 14.0);
                    self.waves.paint(&clipped, &track.path, wave, source_start, source_start + length * speed,
                        ((self.playhead - start) / length.max(0.001)).clamp(0.0, 1.0));
                    workspace_ui::timeline_outline(&clipped, r, color, self.selected_audio == Some(i));
                    bar_edit::paint_clip_trim_grips(ui, &clipped, id, r, self.selected_audio == Some(i));
                    let label = r.with_min_y(r.bottom() - 15.0);
                    clipped.rect_filled(label, 0, Color32::from_black_alpha(170));
                    workspace_ui::timeline_label(&clipped, label, &format!("A{} · {}",i+1,track.name));
                }
            }
            if let Some(song) = &self.project.song {
                let y = rect.top() + music_top;
                let end = self.project.song_duration.unwrap_or(total);
                let r = egui::Rect::from_min_max(egui::pos2(rect.left(), y), egui::pos2(rect.left()+rect.width()*(end/duration).min(1.0) as f32, y+34.0));
                let color = self.project.song_color.map_or(Color32::from_gray(170),
                    |rgb| viewport::media_color(Some(rgb)));
                painter.rect_filled(r, 2.0, BG.lerp_to_gamma(color, 0.33));
                painter.hline(r.x_range(), r.top() + 1.0, (2.0, color));
                workspace_ui::timeline_outline(&painter, r, color, false);
                self.waves.paint(&painter, song, r.with_min_y(r.top() + 4.0).with_max_y(r.bottom() - 14.0),
                    0.0, end, (self.playhead / end.max(0.001)).clamp(0.0, 1.0));
                workspace_ui::timeline_label(&painter, r.with_min_y(r.bottom() - 15.0), "Music");
            }
            let group_drag = (self.lyric_selection.len() > 1).then(|| {
                self.project.lyrics.iter().enumerate().filter(|(i, _)| self.lyric_selection.contains(*i))
                    .find_map(|(i, line)| {
                        let id = egui::Id::new(("timeline_item", "lyric", i));
                        let (start, end, _) = ui.data(|data| data.get_temp::<(f64, f64, i32)>(id))?;
                        let moving = ((end - start) - (line.end - line.start)).abs() < 1e-8;
                        moving.then(|| self.lyric_selection.clamped_shift(&self.project.lyrics, start - line.start))
                    })
            }).flatten();
            for (index,line) in self.project.lyrics.iter().enumerate() {
                let row_y=rect.top()+lyrics_top+lyric_rows[index] as f32*44.0;
                let x0 = rect.left() + rect.width() * (line.start / duration) as f32;
                let x1 = rect.left() + rect.width() * (line.end / duration) as f32;
                let r = egui::Rect::from_min_max(egui::pos2(x0,row_y),
                    egui::pos2(x1.max(x0+1.0), row_y+36.0));
                bars.push((bar_edit::Item::Lyric(index),r));
                let r = if let Some(delta) = group_drag.filter(|_| self.lyric_selection.contains(index)) {
                    r.translate(egui::vec2((delta / duration) as f32 * rect.width(), 0.0))
                } else {
                    bar_edit::preview_rect(ui, egui::Id::new(("timeline_item", "lyric", index)), r,
                        bar_edit::Item::Lyric(index), &self.project, f64::from(rect.width()) / duration, track_pitch)
                };

                workspace_ui::timeline_item(&painter, r, &line.text,
                    if index % 2 == 0 { Color32::from_rgb(222, 178, 72) }
                    else { Color32::from_rgb(196, 150, 60) }, self.lyric_selection.contains(index));
                for key in &line.keyframes {
                    let time = line.start + key.time;
                    if time < line.start || time > line.end { continue; }
                    let x = r.left() + rect.width() * (key.time / duration) as f32;
                    painter.with_clip_rect(r.intersect(painter.clip_rect())).line_segment(
                        [egui::pos2(x,r.bottom()-7.0),egui::pos2(x,r.bottom()-2.0)],
                        egui::Stroke::new(2.0_f32,accent_ink()));
                }
            }
            for (index,image) in self.project.images.iter().enumerate() {
                if let Some((start,end)) = Some((image.start.max(0.0), image.end.min(total))).filter(|(a,b)| b > a) {
                    let x0 = rect.left() + rect.width() * (start / duration) as f32;
                    let x1 = rect.left() + rect.width() * (end / duration) as f32;
                    let y = rect.top() + overlays_top + image_rows[index] as f32 * 40.0;
                    let r = egui::Rect::from_min_max(egui::pos2(x0,y), egui::pos2(x1.max(x0+1.0),y+32.0));
                    bars.push((bar_edit::Item::Image(index),r));
                let r = bar_edit::preview_rect(ui, egui::Id::new(("timeline_item", "image", index)), r,
                    bar_edit::Item::Image(index),
                    &self.project, f64::from(rect.width()) / duration, track_pitch);

                    workspace_ui::timeline_item(&painter, r, &format!("IMG · {}",image.name),
                        Color32::from_rgb(170, 120, 220), self.selected_image == Some(index));
                    for key in &image.keyframes {
                        let keytime=image.start+key.time;
                        if keytime<start || keytime>end {continue;}
                        let keyx=rect.left()+rect.width()*(keytime/duration) as f32;
                        painter.with_clip_rect(r.intersect(painter.clip_rect())).line_segment(
                            [egui::pos2(keyx,r.bottom()-7.0),egui::pos2(keyx,r.bottom()-2.0)],
                            egui::Stroke::new(1.6_f32,Color32::WHITE));
                    }

                }
            }
            for (row, &(index, (start, end))) in cinema.iter().enumerate() {
                let x = |t:f64| rect.left() + rect.width() * (t / duration) as f32;
                let y = rect.top() + cinema_top + row as f32 * 40.0;
                let r = egui::Rect::from_min_max(egui::pos2(x(start), y), egui::pos2(x(end), y+32.0));
                bars.push((bar_edit::Item::Cinema(index), r));
                let r = bar_edit::preview_rect(ui, egui::Id::new(("timeline_item", "cinema", index)), r,
                    bar_edit::Item::Cinema(index),
                    &self.project, f64::from(rect.width()) / duration, track_pitch);

                workspace_ui::timeline_item(&painter, r, &format!("Cinematic bars {}", index+1),
                    Color32::from_rgb(140, 110, 200), self.selected_cinema == index && self.inspector == Inspector::Image);
            }
            for (index,range) in self.project.slows.iter().enumerate() {
                let x0 = rect.left() + rect.width() * (range.start / duration).clamp(0.0,1.0) as f32;
                let x1 = rect.left() + rect.width() * (range.end / duration).clamp(0.0,1.0) as f32;
                if x1 <= x0 { continue; }
                let y = rect.top() + slow_top + slow_rows[index] as f32 * 40.0;
                let bar = egui::Rect::from_min_max(egui::pos2(x0,y),egui::pos2(x1,y+32.0));
                bars.push((bar_edit::Item::Slow(index),bar));
                let bar = bar_edit::preview_rect(ui, egui::Id::new(("timeline_item", "slow", index)), bar,
                    bar_edit::Item::Slow(index),
                    &self.project, f64::from(rect.width()) / duration, track_pitch);

                workspace_ui::timeline_item(&painter, bar, &format!("Slow {:.2}×",range.speed),
                    Color32::from_rgb(110, 160, 220), false);
            }
            for (i,layer) in self.project.adjustments.iter().enumerate() {
                let y=rect.top()+adjustment_top + adjustment_rows[i] as f32 * 40.0;
                let x=|t:f64|rect.left()+rect.width()*(t/duration) as f32;
                let bar=egui::Rect::from_min_max(egui::pos2(x(layer.start),y),egui::pos2(x(layer.end),y+32.0));
                bars.push((bar_edit::Item::Adjustment(i),bar));
                let bar = bar_edit::preview_rect(ui, egui::Id::new(("timeline_item", "adjustment", i)), bar,
                    bar_edit::Item::Adjustment(i),
                    &self.project, f64::from(rect.width()) / duration, track_pitch);

                workspace_ui::timeline_item(&painter, bar, "Adjustment",
                    Color32::from_rgb(200, 130, 200), false);
            }
            let mut fade_edits = Vec::new();
            let mut context_action = None;
            let mut interactions = Vec::new();
            let marquee_id = response.id.with("lyric_marquee");
            let lyric_lane = egui::Rect::from_x_y_ranges(visible.x_range(),
                rect.top() + lyrics_top..=rect.top() + overlays_top);
            let mut selecting_lyrics = ui.data(|data| data.get_temp::<bool>(marquee_id).unwrap_or(false));
            if let Some((origin, pointer)) = bar_edit::drag_points(&response) {
                if response.drag_started() && lyric_lane.contains(origin) {
                    selecting_lyrics = true;
                    ui.data_mut(|data| data.insert_temp(marquee_id, true));
                }
                if selecting_lyrics {
                    let selection = egui::Rect::from_two_pos(origin, pointer).intersect(lyric_lane).intersect(ui.clip_rect());
                    self.lyric_filter = 0;
                    self.lyric_selection.all(bars.iter().filter_map(|(item, bounds)| match *item {
                        bar_edit::Item::Lyric(index) if bounds.intersects(selection) => Some(index),
                        _ => None,
                    }));
                    painter.rect_filled(selection, 2, Color32::WHITE.gamma_multiply(0.11));
                    painter.rect_stroke(selection, 2, (1.0, accent_ink()), egui::StrokeKind::Inside);
                    if response.drag_stopped() { self.open_inspector(Inspector::Lyrics); }
                    ctx.request_repaint();
                }
            }
            if response.drag_stopped() { ui.data_mut(|data| data.remove::<bool>(marquee_id)); }
            let beat_targets = if self.beat_markers.snap { self.beat_marks() } else { Default::default() };
            for (item,bar) in bars {
                use bar_edit::Item;
                let key=match item { Item::Clip(i)=>("clip",i),Item::Lyric(i)=>("lyric",i),Item::Image(i)=>("image",i),Item::Slow(i)=>("slow",i),Item::Adjustment(i)=>("adjustment",i), Item::Audio(i)=>("audio",i), Item::Cinema(i)=>("cinema",i) };
                let media_end = self.timeline_source_end(item);
                let (hit,edit)=bar_edit::interact(ui,egui::Id::new(("timeline_item",key.0,key.1)),bar,visible,item,&self.project,
                    rect.width() as f64/duration,self.timeline_view.snap,grid,self.playhead,media_end,track_pitch,beat_targets);
                // Build detailed text only for the hovered item. In particular, avoid
                // recomputing clip start offsets and allocating strings for every lane on every frame.
                hit.clone().on_hover_ui(|ui| {
                    let title = match item {
                        Item::Clip(i) => self.project.clips[i].name.as_str(),
                        Item::Lyric(i) => self.project.lyrics[i].text.as_str(),
                        Item::Image(i) => self.project.images[i].name.as_str(),
                        Item::Audio(i) => self.project.audio_tracks[i].name.as_str(),
                        Item::Cinema(_) => "Cinematic bars",
                        Item::Slow(_) => "Slow motion",
                        Item::Adjustment(_) => "Adjustment",
                    };
                    let (start,end) = item.times(&self.project);
                    ui.label(format!("{title}\n{} – {}", srt::short_timecode(start),srt::short_timecode(end)));
                    if matches!(item, Item::Clip(_)) {
                        ui.label("Drag either end to trim. Drag the body to move.");
                    }
                });
                let fades = match item {
                    Item::Clip(i) => Some((self.project.clips[i].fade_in, self.project.clips[i].fade_out)),
                    Item::Audio(i) => Some((self.project.audio_tracks[i].fade_in, self.project.audio_tracks[i].fade_out)),
                    _ => None,
                };
                if let Some((fade_in, fade_out)) = fades {
                    let id = egui::Id::new(("timeline_item", key.0, key.1));
                    let paint_rect = bar_edit::preview_rect(ui, id, bar, item, &self.project,
                        f64::from(rect.width()) / duration, track_pitch);
                    let (start, end) = item.times(&self.project);
                    if let Some(fades) = bar_edit::fade_handles(ui, id, paint_rect, visible,
                        end-start, fade_in, fade_out, f64::from(rect.width()) / duration, matches!(item, Item::Clip(_) | Item::Audio(_)))
                    {
                        fade_edits.push((item, fades));
                    }
                }
                let clicked = hit.clicked();
                if hit.secondary_clicked() {
                    let at = hit.interact_pointer_pos().map_or(self.playhead,
                        |pos| f64::from((pos.x - rect.left()) / rect.width()) * duration);
                    ui.data_mut(|data| data.insert_temp(hit.id.with("cut_at"), at));
                }
                let at = ui.data(|data| data.get_temp::<f64>(hit.id.with("cut_at"))).unwrap_or(self.playhead);
                let mut action = None;
                hit.context_menu(|ui| { action = self.timeline_context_menu(ui, item, at); });
                if let Some(action) = action { context_action = Some((item, at, action)); }
                if clicked || edit.is_some() { interactions.push((item, clicked, edit)); }
            }
            for (item, clicked, edit) in interactions {
                use bar_edit::Item;
                if clicked {
                    self.show_inspector=true;
                    match item { Item::Clip(i)=>{self.selected_clip=Some(i);if !matches!(self.inspector, Inspector::VideoFx | Inspector::Audio) { self.inspector=Inspector::Edit; }},
                    Item::Lyric(i)=>{self.lyric_filter=0;self.pick_lyric(ctx,i);self.inspector=Inspector::Lyrics;self.seek(ctx,self.project.lyrics[i].start);},
                    Item::Image(i)=>{self.selected_image=Some(i);self.inspector=Inspector::Image;},
                    Item::Audio(i)=>{self.selected_audio=Some(i);self.inspector=Inspector::Audio;},
                    Item::Cinema(i)=>{self.selected_cinema=i;self.inspector=Inspector::Image;}, Item::Slow(_)=>self.inspector=Inspector::Edit, _=>self.inspector=Inspector::VideoFx}
                }
                if let Some((a,b,track_delta))=edit {
                    if let Item::Lyric(i) = item {
                        let line=&self.project.lyrics[i];
                        let same_length=((b-a)-(line.end-line.start)).abs()<1e-8;
                        if same_length && self.lyric_selection.len()>1 && self.lyric_selection.contains(i) {
                            let delta=a-line.start;
                            self.lyric_selection.shift(&mut self.project.lyrics,delta);
                        } else {
                            item.assign(&mut self.project,a,b);
                        }
                    } else {
                        item.assign(&mut self.project,a,b);
                    }
                    if let Item::Clip(i)=item {
                        self.selected_clip=Some(i);
                        if track_delta!=0 {self.project.clips[i].track=(self.project.clips[i].track.min(7) as i32+track_delta) as u32;}
                    }
                    self.playhead=self.playhead.min(self.project.duration());
                    self.modified(ctx);
                }
            }
            for (item, (fade_in, fade_out)) in fade_edits {
                match item {
                    bar_edit::Item::Clip(i) => {
                        self.project.clips[i].fade_in = fade_in;
                        self.project.clips[i].fade_out = fade_out;
                    }
                    bar_edit::Item::Audio(i) => {
                        self.project.audio_tracks[i].fade_in = fade_in;
                        self.project.audio_tracks[i].fade_out = fade_out;
                    }
                    _ => {}
                }
                self.modified(ctx);
            }
            if let Some((item, at, action)) = context_action { self.apply_timeline_action(ctx, item, at, action); }
            let output_end = self.project.duration();
            if output_end < total {
                let end_x = rect.left() + rect.width() * (output_end / duration) as f32;
                let tail = visible.intersect(egui::Rect::from_min_max(
                    egui::pos2(end_x, rect.top() + 17.0), rect.right_bottom()));
                if tail.is_positive() {
                    painter.rect_filled(tail, 0.0, Color32::from_black_alpha(56));
                }
                if visible.x_range().contains(end_x) {
                    let color = Color32::WHITE;
                    painter.vline(end_x, rect.y_range(), (1.5, color));
                    let label = format!("Export end · {}", srt::short_timecode(output_end));
                    let text = painter.layout_no_wrap(label, egui::FontId::proportional(10.0), color);
                    let height = text.size().y;
                    let x = (end_x - text.size().x - 5.0).max(visible.left() + 1.0);
                    let position = egui::pos2(x, rect.top() + 18.0);
                    let background = egui::Rect::from_min_size(position, egui::vec2(text.size().x, height));
                    painter.rect_filled(background.expand(2.0), 3.0, BG);
                    painter.galley(position, text, color);
                }
            }
            // Apply scrub input before painting the playhead, so the cursor and its
            // timecode never lag one frame behind the pointer.
            if !selecting_lyrics && (response.clicked() || response.dragged()) && self.project.duration() > 0.0 {
                if let Some(pos) = response.interact_pointer_pos() {
                    let time = ((pos.x-rect.left())/rect.width()).clamp(0.0,1.0) as f64 * duration;
                    if response.clicked() && pos.y >= audio_y && pos.y < audio_y+audio_offset {
                        let idx=((pos.y-audio_y)/self.audio_lane_height).floor() as usize;
                        if self.project.audio_tracks.get(idx).and_then(|track|track.range(total))
                            .map(|(a,b)|time>=a && time<=b).unwrap_or(false) {
                            self.selected_audio=Some(idx); self.inspector=Inspector::Audio;
                        }
                    }
                    if response.clicked() || !self.scrubbing || (time - self.playhead).abs() > 0.0001 {
                        if response.dragged() {
                            self.scrub(ctx, time);
                        } else {
                            self.seek(ctx,time);
                        }
                    }
                }
            }
            let x = rect.left() + rect.width() * (self.playhead / duration) as f32;
            painter.line_segment([egui::pos2(x,rect.top()),egui::pos2(x,rect.bottom())],
                egui::Stroke::new(1.5_f32, accent_ink()));
            if visible.x_range().contains(x) {
                let flag = egui::Rect::from_min_size(egui::pos2((x - 32.0).clamp(visible.left(), (visible.right() - 64.0).max(visible.left())), rect.top()), egui::vec2(64.0, 13.0));
                painter.rect_filled(flag, 2.0, accent_ink());
                painter.text(flag.center(), egui::Align2::CENTER_CENTER, srt::timecode(self.playhead), egui::FontId::monospace(9.0), BG);
            }
            });
        });
        Self::reset_divider(ctx, timeline_id);
    }
}

fn pressed_modifiers(ctx: &egui::Context, key: egui::Key) -> Option<egui::Modifiers> {
    ctx.input(|input| input.events.iter().find_map(|event| match event {
        egui::Event::Key { key: pressed, pressed: true, modifiers, .. } if *pressed == key => Some(*modifiers),
        _ => None,
    }))
}

impl eframe::App for NativeEditor {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        BG.to_normalized_gamma_f32()
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.key_view.is_some_and(|(index, _)| ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
            || self.inspector != Inspector::VideoFx
            || self.selected_clip != Some(index)
            || self.project.clips.get(index).is_none_or(|clip| clip.chroma_key.is_none()))
        {
            self.key_view = None;
            self.request_frame(ctx);
        }
        self.lyrics_tool.poll(self.import_generation);
        self.celine_tick(ctx);
        self.poll_gameplay(ctx);
        #[cfg(windows)]
        {
            static SOFTENED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !SOFTENED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                soften_window_frame();
            }
        }
        #[cfg(windows)]
        if self.startup.show(ctx) { return; }
        // A minimized window has no surface to present to. Painting into it on every video frame
        // makes Windows flash the taskbar thumbnail and the restore animation. Pause playback and
        // idle until the window returns; an export in progress keeps being serviced.
        if ctx.input(|i| i.viewport().minimized).unwrap_or(false)
            && self.export_events.is_none() && self.export_running.is_none() {
            self.timeline_wave.pause();
            self.preview_bust.pause();
            self.assistant_ui(ctx);
            if self.wants_playback() { self.pause(); }
            ctx.request_repaint_after(Duration::from_millis(500));
            return;
        }
        let reduce_motion = self.reduce_motion || self.lite_mode;
        let ambient_motion = self.ambient_motion && !reduce_motion && ctx.input(|i| i.focused);
        #[cfg(windows)]
        let ambient_motion = ambient_motion && startup::system_animations_enabled();
        // Every widget ease runs on this clock: zero disables them all at once, including
        // egui's own collapsing headers, menus and area fades.
        let mut interface_motion = !reduce_motion;
        #[cfg(windows)]
        { interface_motion = interface_motion && startup::system_animations_enabled(); }
        ctx.style_mut(|style| style.animation_time =
            if interface_motion { INTERFACE_ANIMATION_SECONDS } else { 0.0 });
        ctx.data_mut(|data| {
            data.insert_temp(egui::Id::new("slider_reduce_motion"), reduce_motion);
            data.insert_temp(egui::Id::new("ambient_motion"), ambient_motion);
        });
        if let Some(settings) = self.track_dialog.show(ctx) {
            if self.import_generation == self.track_dialog.generation
                && self.track_dialog.original.as_ref() == Some(
                    &track_dialog::Settings::current(&self.project,self.video_lane_height)) {
                if settings.apply(&mut self.project,&mut self.video_lane_height) { self.modified(ctx); }
            } else {
                self.status = "The project changed while Tracks was open. Reopen Tracks to edit it.".into();
            }
        }
        if let Some(path)=self.recoveries.show(ctx,self.history.draft.as_deref()) {
            self.load_native(ctx,path,true);
        }
        if self.show_legacy_notices {
            egui::Window::new("Legacy import report")
                .open(&mut self.show_legacy_notices)
                .default_width(460.0)
                .show(ctx, |ui| {
                    ui.label("The original .lyricsproj was not modified. Save this edit as native JSON.");
                    ui.separator();
                    if self.legacy_notices.is_empty() {
                        ui.label("No conversion warnings were reported.");
                    } else {
                        for notice in &self.legacy_notices {
                            ui.label(format!("• {notice}"));
                        }
                    }
                });
        }
        {
            // Open a video or native project passed on the command line (also enables
            // "Open with" from Explorer).
            static OPENED_ARGS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !OPENED_ARGS.swap(true, std::sync::atomic::Ordering::Relaxed) {
                let paths: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).filter(|p| p.is_file()).collect();
                if let Some(project) = paths.iter().find(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("json"))) {
                    self.load_native(ctx, project.clone(), false);
                } else if !paths.is_empty() {
                    self.import_video_paths(ctx, paths);
                }
            }
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Comma)) { self.prefs_window.open = true; }
        if self.prefs_window.show(ctx, &mut self.prefs) { self.apply_prefs(ctx, false); } else { self.sync_prefs(ctx); }
        self.fullscreen_keys(ctx);
        if !self.show_actions && ctx.input(|i| i.modifiers.alt && !i.modifiers.command && i.key_pressed(egui::Key::P)) { self.focus_preview = !self.focus_preview; }
        if self.quick_lyric.is_some() && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.quick_lyric = None;
        }
        if !self.show_keys && !self.show_actions && !ctx.wants_keyboard_input() && ctx.input(|i| i.key_pressed(egui::Key::Escape)) { self.focus_preview = false; }
        if self.inspector == Inspector::Lyrics && self.show_inspector && !self.show_keys && !self.show_actions && !ctx.wants_keyboard_input() {
            if ctx.input_mut(|input|input.consume_key(egui::Modifiers::COMMAND,egui::Key::A)) {
                self.select_visible_lyrics();
            }
            if ctx.input(|input|input.key_pressed(egui::Key::Escape)) {self.lyric_selection.clear();}
            self.retain_visible_lyrics();
            if !self.project.lock_lyrics && self.lyric_selection.len()>0 && ctx.input_mut(|input|input.consume_key(egui::Modifiers::NONE,egui::Key::Delete)) {
                self.lyric_selection.delete(&mut self.project.lyrics);
                self.modified(ctx);
            }
        }
        self.update_playhead();
        if let Some(end) = self.lyric_review_end.filter(|end| self.playhead >= *end) {
            self.pause();
            self.seek(ctx, end);
        }
        if self.beat_markers.update(&mut self.project) {
            self.history.changed(&self.project, false);
        }
        // Do not hijack Space or arrow keys while a lyric field is being typed.
        if !self.show_keys && !self.show_actions && !self.track_dialog.is_open() && !self.recoveries.is_open()
            && !ctx.wants_keyboard_input() && ctx.input(|i| !i.modifiers.command && !i.modifiers.alt) {
            let step = if ctx.input(|i| i.modifiers.shift) { 1.0 } else { self.prefs.seek_step };
            if pressed_modifiers(ctx, egui::Key::S).is_some_and(|mods| !mods.command && !mods.ctrl && !mods.alt) {
                self.split_at_playhead(ctx);
            }
            if ctx.input(|i| i.key_pressed(egui::Key::Space)) {
                self.toggle_playback(ctx);
            }
            if ctx.input(|i| i.key_pressed(egui::Key::ArrowLeft)) {
                self.seek(ctx, self.playhead - step);
            }
            if ctx.input(|i| i.key_pressed(egui::Key::ArrowRight)) {
                self.seek(ctx, self.playhead + step);
            }
            // Shuttle keys: J back, K stop, L play; comma/period step one frame.
            let frame = 1.0 / self.project.fps.max(1.0);
            if ctx.input(|i| i.key_pressed(egui::Key::K)) && self.wants_playback() { self.pause(); }
            if ctx.input(|i| i.key_pressed(egui::Key::L)) && !self.wants_playback() { self.toggle_playback(ctx); }
            if ctx.input(|i| i.key_pressed(egui::Key::J)) {
                if self.wants_playback() { self.pause(); }
                self.seek(ctx, (self.playhead - step * 10.0).max(0.0));
            }
            if ctx.input(|i| i.key_pressed(egui::Key::Comma)) { self.pause(); self.seek(ctx, (self.playhead - frame).max(0.0)); }
            if ctx.input(|i| i.key_pressed(egui::Key::Period)) { self.pause(); self.seek(ctx, self.playhead + frame); }
            if ctx.input(|i| i.key_pressed(egui::Key::Home)) { self.seek(ctx, 0.0); }
            if ctx.input(|i| i.key_pressed(egui::Key::End)) {
                self.seek(ctx, self.project.duration());
            }
        }
        self.events(ctx);
        self.song_metadata(ctx);
        self.handle_drop(ctx);
        if let Err(e) = self.history.sync(false) { self.status = format!("Autosave failed: {e}"); }
        let shortcut = |key| pressed_modifiers(ctx, key).filter(|mods| mods.command || mods.ctrl);
        if shortcut(egui::Key::S).is_some() { self.save_project(); }
        if shortcut(egui::Key::K).is_some() { self.action_query.clear(); self.action_index=0; self.show_actions = !self.show_actions; }
        if !ctx.wants_keyboard_input() {
            if let Some(mods) = shortcut(egui::Key::Z) { self.undo(ctx, mods.shift); }
            if shortcut(egui::Key::Y).is_some() { self.undo(ctx, true); }
        }
        if !self.show_actions && !ctx.wants_keyboard_input() && ctx.input(|i|i.events.iter().any(|e| matches!(e,egui::Event::Text(t) if t=="?"))) {self.show_keys=!self.show_keys;}
        if self.show_actions { self.command_menu(ctx); }
        if self.show_keys { self.shortcuts_window(ctx); }
        if let Some(path)=self.library.show(ctx, self.wants_playback() || self.scrubbing || self.awaiting_still) {self.import_video_paths(ctx, vec![path]);}
        self.chat.work_regions = [None; 3];
        if !self.fullscreen_preview { self.top_bar(ctx); self.page_bar(ctx); }
        if !self.fullscreen_preview { self.celine_panel(ctx); }
        if !self.focus_preview && !self.fullscreen_preview {
            if self.inspector.has_timeline() { self.timeline(ctx); }
            else { self.timeline_wave.pause(); }
            if self.inspector == Inspector::Media
                || (self.inspector == Inspector::Edit && self.edit_media_bin_visible(ctx))
            {
                self.workspace_rail(ctx);
            }
            if self.show_inspector { self.inspector_panel(ctx); }
        } else {
            self.timeline_wave.pause();
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin::symmetric(9, 8)))
            .show(ctx, |ui| { self.chat.work_regions[2]=Some(ui.max_rect()); self.program_monitor(ui,ctx); });
        self.assistant_ui(ctx);
        self.quick_lyric_editor(ctx);
        self.flush_preview_refresh(ctx);
        workspace_ui::window_border(ctx);
        if self.playing {
            ctx.request_repaint_after(Duration::from_secs_f64(1.0 / self.project.fps.clamp(1.0, player::PREVIEW_MAX_FPS)));
        } else if self.export_events.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        if let Some(deadline) = self.history.next_autosave() {
            ctx.request_repaint_after(deadline);
        }
    }
}

const WINDOW_TITLE: &str = "Sl-Envy Studio 0.9.0";

#[cfg(windows)]
fn soften_window_frame() {
    use windows::{
        core::PCWSTR,
        Win32::{
            Foundation::HWND,
            Graphics::Dwm::{DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND},
            UI::{Controls::MARGINS, WindowsAndMessaging::FindWindowW},
        },
    };
    let title: Vec<u16> = WINDOW_TITLE.encode_utf16().chain(std::iter::once(0)).collect();
    let Ok(hwnd) = (unsafe { FindWindowW(PCWSTR::null(), PCWSTR(title.as_ptr())) }) else { return };
    let hwnd: HWND = hwnd;
    let preference = DWMWCP_ROUND;
    let margins = MARGINS { cxLeftWidth: 1, cxRightWidth: 1, cyTopHeight: 1, cyBottomHeight: 1 };
    unsafe {
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE,
            std::ptr::addr_of!(preference).cast::<std::ffi::c_void>(), std::mem::size_of_val(&preference) as u32);
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
    }
}

fn window_controls(ctx: &egui::Context, ui: &mut egui::Ui) {
    use workspace_ui::Caption;
    let maximized = ctx.input(|input| input.viewport().maximized.unwrap_or(false));
    if workspace_ui::caption_button(ui, Caption::Close).clicked() {
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
    let (kind, command) = if maximized {
        (Caption::Restore, egui::ViewportCommand::Maximized(false))
    } else {
        (Caption::Maximize, egui::ViewportCommand::Maximized(true))
    };
    if workspace_ui::caption_button(ui, kind).clicked() {
        ctx.send_viewport_cmd(command);
    }
    if workspace_ui::caption_button(ui, Caption::Minimize).clicked() {
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
    }
}

fn main() -> eframe::Result {
    #[cfg(windows)]
    if let Err(error) = process_job::contain_children() {
        eprintln!("Could not enable automatic helper process cleanup: {error}");
    }
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Glow,
        viewport: egui::ViewportBuilder::default()
            .with_icon(eframe::icon_data::from_png_bytes(include_bytes!("../assets/sl-envy.png")).expect("bundled icon"))
            .with_title(WINDOW_TITLE)
            .with_inner_size(egui::vec2(1360.0, 850.0))
            .with_min_inner_size(egui::vec2(850.0, 550.0))
            .with_decorations(false),
        ..Default::default()
    };
    #[cfg(windows)]
    let options = windows_presentation(options);
    eframe::run_native("Sl-Envy", options,
        Box::new(|cc| Ok(Box::new(NativeEditor::new(&cc.egui_ctx)))))
}

#[cfg(windows)]
fn windows_presentation(mut options: eframe::NativeOptions) -> eframe::NativeOptions {
    use eframe::{egui_wgpu, wgpu};

    if std::env::args_os().any(|arg| arg == "--opengl") {
        options.renderer = eframe::Renderer::Glow;
        return options;
    }

    // Present complete, vsynced frames via the native Windows swap chain.
    options.renderer = eframe::Renderer::Wgpu;
    let mut setup = egui_wgpu::WgpuSetupCreateNew::default();
    setup.instance_descriptor.backends = wgpu::Backends::DX12;
    options.wgpu_options.wgpu_setup = egui_wgpu::WgpuSetup::CreateNew(setup);
    options.wgpu_options.present_mode = wgpu::PresentMode::Fifo;
    options.wgpu_options.on_surface_error = std::sync::Arc::new(|error| {
        if error == wgpu::SurfaceError::Lost {
            egui_wgpu::SurfaceErrorAction::RecreateSurface
        } else {
            egui_wgpu::SurfaceErrorAction::SkipFrame
        }
    });
    options
}

#[cfg(test)]
mod render_media;

#[cfg(test)]
mod playback_tests {
    use super::*;

    #[test]
    #[ignore = "profiles real playback using SL_ENVY_PLAYBACK_SAMPLE and a Windows audio device"]
    fn sustained_playback_profile() {
        let path=PathBuf::from(std::env::var_os("SL_ENVY_PLAYBACK_SAMPLE").unwrap());
        let mut clip=media::probe(&path).unwrap();
        clip.source_end=clip.source_start+12.0_f64.min(clip.duration());
        for (captioned, effects) in [(false, false), (true, false), (true, true)] {
            let ctx=egui::Context::default();
            let mut editor=NativeEditor::new(&ctx);
            editor.project=Project {fps:clip.fps.clamp(24.0,240.0),clips:vec![clip.clone()],..Default::default()};
            if captioned {
                editor.project.lyrics=serde_json::from_value(serde_json::json!([
                    {"start":0.0,"end":12.0,"text":"Playback timing test"}
                ])).unwrap();
            }
            if effects {
                editor.project.video_effects.contrast = 110.0;
                editor.project.video_effects.saturation = 112.0;
            }
            editor.audio.set_muted(true);
            editor.audio.refresh(&editor.project,&ctx);
            let ready=Instant::now();
            while !editor.audio.ready() {
                editor.audio.poll();
                assert!(ready.elapsed()<Duration::from_secs(20));
                std::thread::sleep(Duration::from_millis(5));
            }
            editor.start_playback(&ctx);
            let begin=Instant::now();
            let mut began=None;
            let mut previous=None;
            let mut frames=0;
            let mut gaps=Vec::new();
            let mut drift=Vec::new();
            let mut cpu=Vec::new();
            while begin.elapsed()<Duration::from_secs(12) {
                let tick=Instant::now();
                let _=ctx.run(egui::RawInput {
                    screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1360.0,850.0))),
                    ..Default::default()
                },|ctx| {
                    editor.events(ctx);editor.update_playhead();
                    egui::CentralPanel::default().show(ctx,|ui|editor.program_monitor(ui,ctx));
                });
                cpu.push(tick.elapsed().as_secs_f64()*1000.0);
                if editor.playing {
                    began.get_or_insert_with(Instant::now);
                    if previous.map(|(at,_)|at)!=Some(editor.frame_at) {
                        if let Some((_,sent))=previous {gaps.push(Instant::now().duration_since(sent).as_secs_f64()*1000.0);}
                        previous=Some((editor.frame_at,Instant::now()));frames+=1;
                        drift.push((editor.playhead-editor.frame_at).abs()*1000.0);
                    }
                }
                if began.is_some_and(|began|began.elapsed()>Duration::from_secs(4)) {break;}
                std::thread::sleep(Duration::from_millis(2));
            }
            gaps.sort_by(f64::total_cmp);drift.sort_by(f64::total_cmp);cpu.sort_by(f64::total_cmp);
            assert!(frames>10,"no playback: {}",editor.status);
            println!("captioned={captioned}, effects={effects}, input fps={:.1}: startup={:.0}ms, frames={frames} in four seconds, gap p95={:.1}ms, sync p95={:.1}ms, UI p95={:.1}ms",
                clip.fps,began.unwrap().duration_since(begin).as_secs_f64()*1000.0,
                gaps[gaps.len()*95/100],drift[drift.len()*95/100],cpu[cpu.len()*95/100]);
            editor.pause();
        }
    }

    #[test]
    fn moving_the_cursor_over_the_timeline_does_not_seek_or_start_playback() {
        let ctx = egui::Context::default();
        let mut editor = NativeEditor::new(&ctx);
        editor.project = serde_json::from_value(serde_json::json!({
            "lyrics":[{"start":0.0,"end":12.0,"text":"Test"}]
        })).unwrap();
        editor.playhead=4.0;
        editor.frame_at=4.0;
        for x in [180.0,400.0,800.0,1100.0] {
            let _=ctx.run(egui::RawInput {
                screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1200.0,800.0))),
                events:vec![egui::Event::PointerMoved(egui::pos2(x,650.0))],
                ..Default::default()
            },|ctx| {editor.timeline(ctx);editor.flush_preview_refresh(ctx);});
            assert_eq!(editor.playhead,4.0);
            assert_eq!(editor.frame_at,4.0);
            assert!(!editor.wants_playback());
            assert!(editor.seek_pending.is_none() && !editor.awaiting_still);
        }
    }

    #[test]
    fn playback_end_clears_proxy_wait_and_view_only_gestures_leave_preview_idle() {
        let ctx = egui::Context::default();
        let mut editor = NativeEditor::new(&ctx);
        editor.project = serde_json::from_value(serde_json::json!({
            "lyrics":[{"start":0.0,"end":12.0,"text":"Test"}]
        })).unwrap();
        editor.playing = true;
        editor.played_from = editor.project.duration();
        editor.awaiting_still = true;
        editor.frame_source = Some(player::FrameSource::Proxy);
        editor.update_playhead();
        assert!(!editor.playing && !editor.awaiting_still && !editor.awaiting_first_frame);
        let position = editor.playhead;
        let generation = editor.player.generation();
        for i in 0..100 {
            let modifiers = if i < 20 { egui::Modifiers::COMMAND }
                else if i < 70 { egui::Modifiers::SHIFT } else { egui::Modifiers::NONE };
            let delta = if i % 2 == 0 { 48.0 } else { -36.0 };
            let _ = ctx.run(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0))),
                modifiers,
                events: vec![egui::Event::PointerMoved(egui::pos2(500.0, 710.0)),
                    egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point,
                        delta: egui::vec2(0.0, delta), modifiers }],
                ..Default::default()
            }, |ctx| { editor.timeline(ctx); editor.flush_preview_refresh(ctx); });
            assert_eq!(editor.player.generation(), generation);
            assert_eq!(editor.playhead, position);
            assert!(!editor.awaiting_still && editor.seek_pending.is_none());
        }
    }

    #[test]
    fn physical_panel_size_controls_refinement_at_display_scales() {
        for pixels in [1.0, 1.5, 2.0] {
            let ctx = egui::Context::default();
            let mut editor = NativeEditor::new(&ctx);
            editor.project = serde_json::from_value(serde_json::json!({
                "lyrics":[{"start":0.0,"end":12.0,"text":"Test"}]
            })).unwrap();
            editor.frame = Some(ctx.load_texture("small live frame",
                ColorImage::filled([640,360], Color32::BLACK), TextureOptions::LINEAR));
            editor.frame_source = Some(player::FrameSource::Raw);
            ctx.set_pixels_per_point(pixels);
            let _ = ctx.run(Default::default(), |ctx| {
                editor.set_preview_panel(ctx, egui::Rect::from_min_size(
                    egui::Pos2::ZERO, egui::vec2(800.0,450.0)));
            });
            assert_eq!(editor.preview_target(), if pixels < 2.0 { (1280, 720) } else { (1600, 900) });
            assert!(editor.needs_preview_refine());
        }
    }

    #[test]
    fn scrub_and_skips_keep_the_latest_target_and_transport_intent() {
        let ctx = egui::Context::default();
        let mut editor = NativeEditor::new(&ctx);
        editor.project = serde_json::from_value(serde_json::json!({
            "lyrics": [{"start": 0.0, "end": 10.0, "text": "Timeline"}]
        })).unwrap();
        editor.playing = true;
        editor.scrub(&ctx, 5.0);
        editor.scrub(&ctx, 1.0);
        assert_eq!(editor.playhead, 1.0);
        assert!(!editor.playing && editor.wants_playback());

        // A click or keyboard skip arriving before the drag settles replaces it.
        editor.seek(&ctx, 4.0);
        editor.seek(&ctx, 2.0);
        assert_eq!(editor.playhead, 2.0);
        assert!(editor.seek_pending.unwrap().1);
        editor.pause();
        editor.seek(&ctx, 3.0);
        assert_eq!(editor.playhead, 3.0);
        assert!(!editor.wants_playback());

        editor.seek(&ctx, editor.project.duration());
        assert_eq!(editor.playhead, editor.project.duration());
        assert!(editor.preview_time() < editor.playhead);
    }

    #[test]
    #[ignore = "requires FFmpeg, a Windows audio device and SL_ENVY_QA_PROJECT"]
    fn repeated_skips_and_playback_use_the_warm_proxy() {
        let ctx = egui::Context::default();
        let mut editor = NativeEditor::new(&ctx);
        editor.project = serde_json::from_slice(&fs::read(
            std::env::var_os("SL_ENVY_QA_PROJECT").unwrap()).unwrap()).unwrap();
        editor.audio.set_muted(true);
        editor.audio.refresh(&editor.project,&ctx);
        editor.request_frame(&ctx);
        let began = Instant::now();
        while !editor.player.draft_ready() || !editor.audio.ready() {
            editor.events(&ctx);
            assert!(began.elapsed() < Duration::from_secs(40));
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut times = Vec::new();
        for at in [7.0,16.0,3.0,19.0,9.0] {
            let began = Instant::now();
            editor.seek(&ctx,at);
            while (editor.frame_at-at).abs() > 0.04 {
                editor.events(&ctx);
                assert!(began.elapsed() < Duration::from_millis(250),"slow cached skip");
                std::thread::sleep(Duration::from_millis(1));
            }
            times.push(began.elapsed().as_secs_f64()*1000.0);
        }
        assert_eq!(editor.playhead,9.0);
        println!("cached repeated skip pictures (ms): {times:?}");
        editor.pause();
        let began = Instant::now();
        editor.seek(&ctx,5.0);
        editor.start_playback(&ctx);
        let mut previous = None;
        let mut pictures = 0;
        let mut started = None;
        let mut backwards = false;
        while began.elapsed() < Duration::from_secs(3) {
            editor.flush_preview_refresh(&ctx);
            editor.events(&ctx);
            editor.update_playhead();
            if editor.playing && started.is_none() { started=Some(began.elapsed()); }
            if previous.is_none() && (5.0..5.1).contains(&editor.frame_at) { previous=Some(editor.frame_at); }
            if previous.is_some_and(|previous| editor.frame_at != previous) {
                backwards |= previous.is_some_and(|previous| editor.frame_at+0.002 < previous);
                previous = Some(editor.frame_at);
                pictures += 1;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(started.unwrap() < Duration::from_millis(400),"playback startup too slow");
        assert!(pictures > 45,"only {pictures} moving pictures");
        assert!(!backwards,"refinement jumped backwards");
        assert!(editor.frame.as_ref().unwrap().size()[0] > 320,"full quality never caught up");
        println!("playback start={:.1}ms, moving pictures={pictures}, full quality={:?}",
            started.unwrap().as_secs_f64()*1000.0,editor.frame.as_ref().unwrap().size());
        editor.pause();
        assert!(!editor.wants_playback());
    }

    #[test]
    #[ignore = "profiles an existing Windows FFmpeg and audio setup"]
    fn seek_and_resume_profile() {
        let ctx = egui::Context::default();
        let mut editor = NativeEditor::new(&ctx);
        let path = std::env::var_os("SL_ENVY_QA_PROJECT").unwrap();
        editor.project = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        editor.audio.set_muted(true);
        let tick = |editor: &mut NativeEditor| {
            editor.flush_preview_refresh(&ctx);
            editor.events(&ctx);
            editor.update_playhead();
            std::thread::sleep(Duration::from_millis(1));
        };
        let measure_seek = |editor: &mut NativeEditor, time: f64| {
            let start = Instant::now();
            editor.seek(&ctx, time);
            let dispatch = start.elapsed();
            let mut useful = None;
            loop {
                tick(editor);
                assert!(start.elapsed() < Duration::from_secs(15), "{}", editor.status);
                if (editor.frame_at - time).abs() < 0.025 && editor.frame.is_some() {
                    useful.get_or_insert(start.elapsed());
                    if editor.frame.as_ref().unwrap().size()[0] >= editor.project.export_width as usize {
                        println!("seek to {time:.1}s: dispatch {:.2?}, useful {:.2?}, full {:.2?}",
                            dispatch, useful.unwrap(), start.elapsed());
                        break;
                    }
                }
            }
        };
        measure_seek(&mut editor, 7.4);
        let start = Instant::now();
        while !editor.player.draft_ready() {
            tick(&mut editor);
            assert!(start.elapsed() < Duration::from_secs(35));
        }
        measure_seek(&mut editor, 18.0);
        measure_seek(&mut editor, 7.4);
        editor.start_playback(&ctx);
        let start = Instant::now();
        while !editor.playing || editor.awaiting_still {
            tick(&mut editor);
            assert!(start.elapsed() < Duration::from_secs(15), "{}", editor.status);
        }
        for _ in 0..3 {
            let start = Instant::now();
            editor.toggle_playback(&ctx);
            let held = editor.frame_at;
            let pause = start.elapsed();
            for _ in 0..20 { tick(&mut editor); }
            assert_eq!(held, editor.frame_at);
            let start = Instant::now();
            editor.toggle_playback(&ctx);
            while !editor.playing || editor.frame_at <= held {
                tick(&mut editor);
                assert!(start.elapsed() < Duration::from_secs(10), "{}", editor.status);
            }
            println!("pause call {:.2?}, resume to movement {:.2?}", pause, start.elapsed());
        }
        let rapid = Instant::now();
        for i in 0..100 {
            editor.seek(&ctx, if i % 2 == 0 { 17.0 } else { 3.0 });
            tick(&mut editor);
        }
        let prior = editor.frame_at;
        editor.seek(&ctx, 12.0);
        let mut first = None;
        let mut previous = prior;
        loop {
            tick(&mut editor);
            assert!(rapid.elapsed() < Duration::from_secs(15), "{}", editor.status);
            if editor.frame_at != previous {
                assert!(editor.frame_at >= 12.0, "superseded seek published {}", editor.frame_at);
                if first.is_none() {
                    assert!(editor.frame_at < 12.12, "obsolete picture at {}", editor.frame_at);
                    first = Some(editor.frame_at);
                }
                previous = editor.frame_at;
            }
            if editor.playing && !editor.awaiting_still && editor.frame_at > 12.3 {
                assert!(editor.audio.position().is_some_and(|at| (at - editor.frame_at).abs() < 0.08));
                break;
            }
        }
        println!("100 alternating skips then settle: {:.2?}, final time {:.3}s", rapid.elapsed(), editor.frame_at);
    }

    #[test]
    fn fullscreen_modes_exit_with_escape_and_restore_focus_layout() {
        let ctx = egui::Context::default();
        let mut editor = NativeEditor::new(&ctx);
        editor.focus_preview = true;
        let mut command = None;
        let _ = ctx.run(Default::default(),|ctx| editor.set_fullscreen(ctx,true,true));
        assert!(editor.fullscreen && editor.fullscreen_preview && editor.focus_preview);
        let output = ctx.run(egui::RawInput { events:vec![
            egui::Event::Key {key:egui::Key::Escape,physical_key:None,pressed:true,
                repeat:false,modifiers:Default::default()}
        ],..Default::default() },|ctx| editor.fullscreen_keys(ctx));
        for viewport in output.viewport_output.values() {
            for cmd in &viewport.commands {
                if let egui::ViewportCommand::Fullscreen(value) = cmd { command = Some(*value); }
            }
        }
        assert_eq!(command,Some(false));
        assert!(!editor.fullscreen && !editor.fullscreen_preview);
        assert!(editor.focus_preview);
        let _ = ctx.run(egui::RawInput { events:vec![
            egui::Event::Key {key:egui::Key::F11,physical_key:None,pressed:true,
                repeat:false,modifiers:Default::default()}
        ],..Default::default() },|ctx| editor.fullscreen_keys(ctx));
        assert!(editor.fullscreen && !editor.fullscreen_preview);
    }

    #[test]
    #[ignore = "requires FFmpeg and SL_ENVY_QA_PROJECT"]
    fn continuous_drag_keeps_presenting_preview_frames() {
        let path = std::env::var_os("SL_ENVY_QA_PROJECT").unwrap();
        let project: Project = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        let ctx = egui::Context::default();
        let mut editor = NativeEditor::new(&ctx);
        editor.project = project;
        editor.request_frame(&ctx);
        let began = Instant::now();
        let mut cold_pictures = 0;
        let tolerance = 0.5 / editor.project.fps.max(1.0) + 0.000001;
        let check_picture = |editor: &NativeEditor, previous: f64, target: f64| {
            if editor.frame_at == previous { return false; }
            assert!((editor.frame_at - target).abs() <= tolerance,
                "superseded cold picture at {} for target {target}", editor.frame_at);
            true
        };
        for index in 0..120 {
            let _ = ctx.run(egui::RawInput { events: vec![
                egui::Event::PointerButton {pos:egui::pos2(50.0,50.0),
                    button:egui::PointerButton::Primary,pressed:true,modifiers:Default::default()}
            ],..Default::default() },|ctx| {
                let mut previous = editor.frame_at;
                editor.events(ctx);
                cold_pictures += usize::from(check_picture(&editor, previous, editor.playhead));
                previous = editor.frame_at;
                editor.scrub(ctx,19.0-index as f64*0.14);
                editor.flush_preview_refresh(ctx);
                cold_pictures += usize::from(check_picture(&editor, previous, editor.playhead));
            });
            std::thread::sleep(Duration::from_millis(18));
        }
        // When no request could finish between inputs, keep the last shown
        // picture and display the newest target once the pointer holds still.
        let held_at = editor.playhead;
        let held = Instant::now();
        while (editor.frame_at - held_at).abs() > tolerance || editor.frame.is_none() {
            let previous = editor.frame_at;
            editor.events(&ctx);
            check_picture(&editor, previous, held_at);
            assert!(held.elapsed() < Duration::from_secs(4), "cold drag never reached the held target");
            std::thread::sleep(Duration::from_millis(2));
        }
        println!("cold drag presented {cold_pictures} current pictures in motion and reached the held target in {:?}",
            held.elapsed());
        while !editor.player.draft_ready() {
            editor.events(&ctx);
            assert!(began.elapsed() < Duration::from_secs(30),"proxy did not complete");
            std::thread::sleep(Duration::from_millis(10));
        }
        let mut presented = 0;
        let mut previous = editor.frame_at;
        let mut lag = Vec::new();
        let pos = egui::pos2(50.0,50.0);
        for index in 0..90 {
            let step = if index < 45 { index } else { 89 - index };
            let at = 2.0 + step as f64 * 0.32;
            let mut events = vec![egui::Event::PointerMoved(pos)];
            if index == 0 { events.push(egui::Event::PointerButton {
                pos,button:egui::PointerButton::Primary,pressed:true,modifiers:Default::default()
            }); }
            let _ = ctx.run(egui::RawInput { events,..Default::default() },|ctx| {
                editor.events(ctx);
                editor.scrub(ctx,at);
                editor.flush_preview_refresh(ctx);
            });
            if index > 8 && previous != editor.frame_at {
                presented += 1;
                lag.push((at-editor.frame_at).abs());
            }
            previous = editor.frame_at;
            std::thread::sleep(Duration::from_millis(18));
        }
        lag.sort_by(f64::total_cmp);
        assert!(presented > 55,"only {presented} pictures during the drag");
        assert!(lag[lag.len()*95/100] < 0.75,"preview fell behind: {lag:?}");
        println!("continuous drag: {presented}/81 updated pictures, p95 timeline lag {:.3}s",
            lag[lag.len()*95/100]);
        editor.player.stop();
    }

    #[test]
    #[ignore = "requires FFmpeg and SL_ENVY_QA_PROJECT"]
    fn ruler_and_overview_drags_update_the_monitor_before_release() {
        let ctx = egui::Context::default();
        let mut editor = NativeEditor::new(&ctx);
        editor.project = serde_json::from_slice(&fs::read(
            std::env::var_os("SL_ENVY_QA_PROJECT").unwrap()).unwrap()).unwrap();
        editor.request_frame(&ctx);
        let deadline = Instant::now() + Duration::from_secs(30);
        while !editor.player.draft_ready() {
            editor.events(&ctx);
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        let draw = |editor: &mut NativeEditor, events| {
            ctx.run(egui::RawInput {
                screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1360.0,850.0))),
                events, ..Default::default()
            }, |ctx| {
                editor.events(ctx);
                editor.timeline(ctx);
                egui::CentralPanel::default().show(ctx, |ui| editor.program_monitor(ui, ctx));
                editor.flush_preview_refresh(ctx);
            })
        };
        let button = |pos, pressed| egui::Event::PointerButton {
            pos, button:egui::PointerButton::Primary, pressed, modifiers:Default::default()
        };
        for label in ["Time", "Overview"] {
            draw(&mut editor, vec![]);
            let output = draw(&mut editor, vec![]);
            let y = output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text().eq_ignore_ascii_case(label) =>
                    Some(text.visual_bounding_rect().center().y),
                _ => None,
            }).unwrap();
            let pos = |x| egui::pos2(x,y);
            draw(&mut editor, vec![egui::Event::PointerMoved(pos(250.0)), button(pos(250.0),true)]);
            let mut last = None;
            for x in [740.0,990.0,520.0] {
                draw(&mut editor, vec![egui::Event::PointerMoved(pos(x))]);
                assert!(editor.scrubbing, "{label} missed drag");
                let target = editor.playhead;
                assert!(last.is_none_or(|prev: f64| (target-prev).abs() > 1.0));
                let began = Instant::now();
                while (editor.frame_at-target).abs() > 0.04 {
                    draw(&mut editor, vec![]);
                    assert!(began.elapsed() < Duration::from_millis(300), "{label} failed at {target}");
                    std::thread::sleep(Duration::from_millis(1));
                }
                assert!(editor.frame.is_some() && editor.seek_pending.is_none());
                println!("{label} held at {target:.2}s: monitor updated in {:.1}ms", began.elapsed().as_secs_f64()*1000.0);
                last = Some(target);
            }
            draw(&mut editor, vec![button(pos(520.0),false)]);
            assert!(!editor.scrubbing && !editor.wants_playback());
        }
    }

    #[test]
    #[ignore = "profiles the local FFmpeg preview using SL_ENVY_QA_PROJECT"]
    fn preview_interaction_profile() {
        let path = std::env::var_os("SL_ENVY_QA_PROJECT").expect("set SL_ENVY_QA_PROJECT");
        let project: Project = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
        let ctx = egui::Context::default();
        let player = player::VideoPlayer::new();
        for lite in [false,true] {
            for at in [1.0,9.0,18.0] {
                let start = Instant::now();
                player.request(ctx.clone(),project.clone(),at,false,lite);
                let dispatch = start.elapsed();
                loop {
                    if player.latest().is_some() { break; }
                    if let Some(error) = player.error() { panic!("{error}"); }
                    assert!(start.elapsed() < Duration::from_secs(20),"preview timed out");
                    std::thread::sleep(Duration::from_millis(2));
                }
                println!("seek lite={lite} at={at}: dispatch={:.2} ms, picture={:.1} ms",
                    dispatch.as_secs_f64()*1000.0,start.elapsed().as_secs_f64()*1000.0);
            }
        }
        player.stop();
        let mut editor = NativeEditor::new(&ctx);
        editor.project = project;
        let mut times = Vec::new();
        for index in 0..40 {
            let start = Instant::now();
            let _ = ctx.run(egui::RawInput {
                screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1360.0,850.0))),
                time:Some(index as f64/60.0),..Default::default()
            }, |ctx| {
                editor.top_bar(ctx);
                editor.timeline(ctx);
                editor.workspace_rail(ctx);
                editor.inspector_panel(ctx);
                egui::CentralPanel::default().show(ctx,|ui| editor.program_monitor(ui,ctx));
            });
            if index > 4 { times.push(start.elapsed().as_secs_f64()*1000.0); }
        }
        times.sort_by(f64::total_cmp);
        println!("UI CPU median={:.2} ms, p95={:.2} ms",times[times.len()/2],times[times.len()*95/100]);
    }

    #[cfg(windows)]
    #[test]
    fn windows_build_includes_the_direct3d_backend() {
        use eframe::wgpu::{Backends, Instance};
        assert!(Instance::enabled_backend_features().contains(Backends::DX12));
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires FFmpeg, a Windows audio device and the QA project"]
    fn medal_playback_clock_comparison() {
        let path = PathBuf::from(std::env::var_os("SL_ENVY_QA_PROJECT").unwrap());
        let folder = path.parent().unwrap().join("Medal");
        let raw_project = fs::read_to_string(path).unwrap();
        let area = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0));
        for (name, open, hovered) in [
            ("closed", false, false), ("open", true, false), ("hovered", true, true),
        ] {
            let ctx = egui::Context::default();
            let mut editor = NativeEditor::new(&ctx);
            editor.project = serde_json::from_str(&raw_project).unwrap();
            editor.audio.set_muted(true);
            if open { editor.library = library::Library::fixture(&folder); }
            let mut pointer = egui::pos2(1040.0, 32.0);
            let start = Instant::now();
            let mut started = false;
            let mut frames = 0;
            let mut dropped = 0;
            let mut previous = None;
            let mut offsets = Vec::new();
            while start.elapsed() < Duration::from_secs(7) {
                let output = ctx.run(egui::RawInput {
                    screen_rect: Some(area),
                    time: Some(start.elapsed().as_secs_f64()),
                    events: vec![egui::Event::PointerMoved(pointer)],
                    ..Default::default()
                }, |ctx| {
                    if !started && (!hovered || editor.library.motion_active()) {
                        editor.start_playback(ctx);
                        started = true;
                    }
                    editor.events(ctx);
                    editor.update_playhead();
                    editor.library.show(ctx, editor.wants_playback());
                    if started {
                        assert!(!editor.library.motion_active(), "{name}");
                        if editor.playing && previous != Some(editor.frame_at) {
                            if let Some(prior) = previous {
                                let steps = ((editor.frame_at - prior) * editor.project.fps).round() as u32;
                                dropped += steps.saturating_sub(1);
                            }
                            previous = Some(editor.frame_at);
                            frames += 1;
                            if let Some(audio) = editor.audio.position() {
                                offsets.push((audio - editor.frame_at).abs() * 1000.0);
                            }
                        }
                    }
                });
                if hovered && !started {
                    if let Some(card) = output.shapes.iter().find_map(|shape| match &shape.shape {
                        egui::Shape::Rect(card) if card.fill == Color32::from_gray(36) && card.rect.height() > 60.0 => Some(card.rect.center()),
                        _ => None,
                    }) {
                        pointer = card;
                    }
                }
                if editor.playhead >= 2.0 { break; }
                std::thread::sleep(Duration::from_millis(8));
            }
            assert!(started && frames > 25 && offsets.len() > 25, "{name}: {frames} frames, status {}", editor.status);
            offsets.sort_by(f64::total_cmp);
            println!("{name}: displayed={frames}, skipped={dropped}, median clock difference={:.1} ms, p95={:.1} ms",
                offsets[offsets.len() / 2], offsets[offsets.len() * 95 / 100]);
        }
    }

    #[test]
    fn pause_keeps_the_displayed_frame_without_starting_a_still_render() {
        let ctx = egui::Context::default();
        let mut editor = NativeEditor::new(&ctx);
        editor.project = serde_json::from_value(serde_json::json!({
            "lyrics": [{"start": 0.0, "end": 5.0, "text": "Test caption"}]
        })).unwrap();
        editor.playing = true;
        editor.played_from = 1.4;
        editor.played_at = Instant::now();
        editor.frame_at = 1.25;
        let frame = ctx.load_texture("paused frame", ColorImage::filled([2, 2], Color32::BLACK), TextureOptions::NEAREST);
        let texture = frame.id();
        editor.frame = Some(frame);

        editor.toggle_playback(&ctx);

        assert!(!editor.wants_playback());
        assert!(!editor.awaiting_still);
        assert_eq!(editor.playhead, 1.25);
        assert_eq!(editor.frame.as_ref().unwrap().id(), texture);
    }
}


#[cfg(test)]
mod ui_tests {
    use super::*;

    #[test]
    fn shortcut_uses_key_event_modifiers_even_after_control_release() {
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            modifiers: egui::Modifiers::NONE,
            events: vec![egui::Event::Key {
                key: egui::Key::S, physical_key: None, pressed: true, repeat: false,
                modifiers: egui::Modifiers::CTRL | egui::Modifiers::COMMAND,
            }],
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            assert!(pressed_modifiers(ctx, egui::Key::S).unwrap().command);
            assert!(!ctx.input(|input| input.modifiers.command));
        });
    }

    #[test]
    #[ignore = "checks the pre-0.9 layout and button faces; rewrite for the studio layout"]
    fn narrow_timeline_keeps_primary_controls_in_place() {
        fn text_positions(output: &egui::FullOutput) -> std::collections::BTreeMap<String, f32> {
            fn visit(shape: &egui::Shape, positions: &mut std::collections::BTreeMap<String, f32>) {
                match shape {
                    egui::Shape::Vec(shapes) => for shape in shapes { visit(shape, positions); },
                    egui::Shape::Text(text) => { positions.insert(text.galley.job.text.clone(), text.pos.x); }
                    _ => {}
                }
            }
            let mut positions = std::collections::BTreeMap::new();
            for shape in &output.shapes { visit(&shape.shape, &mut positions); }
            positions
        }
        let tool_positions = |width, height| {
            let ctx = egui::Context::default();
            let mut editor = NativeEditor::new(&ctx);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, height))),
                ..Default::default()
            };
            text_positions(&ctx.run(input, |ctx| editor.timeline(ctx)))
        };
        let narrow = tool_positions(850.0, 550.0);
        let fullscreen = tool_positions(1920.0, 1080.0);
        for key in ["Split", "Snap     ", "Zoom", "Fit"] {
            assert_eq!(narrow.get(key).unwrap(), fullscreen.get(key).unwrap(), "{key}");
        }
        assert!(narrow.contains_key("More"));
        assert!(!fullscreen.contains_key("More"));
    }

    #[test]
    fn lyric_lane_marquee_selects_cues_and_moves_the_group_before_release() {
        let ctx = egui::Context::default();
        let mut editor = NativeEditor::new(&ctx);
        editor.project = serde_json::from_value(serde_json::json!({"lyrics":[
            {"text":"First", "start":2, "end":3},
            {"text":"Second", "start":4, "end":5},
            {"text":"Third", "start":8, "end":10}
        ]})).unwrap();
        let frame = |editor: &mut NativeEditor, events| ctx.run(egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0))),
            events, ..Default::default()
        }, |ctx| editor.timeline(ctx));
        let position = |output: &egui::FullOutput, label: &str| output.shapes.iter().find_map(|shape| {
            let egui::Shape::Text(text) = &shape.shape else { return None; };
            (text.galley.text() == label).then_some(text.pos + text.galley.size()*0.5)
        }).unwrap();
        let button = |pos, pressed| egui::Event::PointerButton {
            pos, pressed, button: egui::PointerButton::Primary, modifiers: Default::default(),
        };
        let before = frame(&mut editor, vec![]);
        let first = position(&before, "First");
        let second = position(&before, "Second");
        let start = first - egui::vec2(85.0, 4.0);
        let end = second + egui::vec2(0.0, 8.0);
        frame(&mut editor, vec![egui::Event::PointerMoved(start), button(start, true)]);
        frame(&mut editor, vec![egui::Event::PointerMoved(end)]);
        frame(&mut editor, vec![button(end, false)]);
        assert_eq!(editor.lyric_selection.len(), 2);
        assert_eq!(editor.playhead, 0.0);
        let to = first + egui::vec2(60.0, 0.0);
        frame(&mut editor, vec![egui::Event::PointerMoved(first), button(first, true)]);
        frame(&mut editor, vec![egui::Event::PointerMoved(to)]);
        let live = frame(&mut editor, vec![]);
        assert!(position(&live, "Second").x > second.x + 20.0);
        assert_eq!(editor.project.lyrics[1].start, 4.0);
        frame(&mut editor, vec![button(to, false)]);
        assert!(editor.project.lyrics[1].start > 4.0);
    }

    #[test]
    #[ignore = "checks the pre-0.9 layout and button faces; rewrite for the studio layout"]
    fn timeline_wheel_reaches_lower_tracks_with_the_scrollbar_hidden() {
        let ctx = egui::Context::default();
        let mut editor = NativeEditor::new(&ctx);
        editor.project.audio_tracks = (0..8).map(|i| model::AudioTrack {
            name: format!("Track {i}"), length: 10.0, ..Default::default()
        }).collect();
        let frame = |editor: &mut NativeEditor, events| {
            ctx.run(egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0))),
                events, ..Default::default()
            }, |ctx| editor.timeline(ctx))
        };
        let track_label = |output: &egui::FullOutput, label: &str| {
            output.shapes.iter().find_map(|entry| {
                let egui::Shape::Text(text) = &entry.shape else { return None; };
                let center = text.pos + text.galley.size() * 0.5;
                (text.galley.text() == label && entry.clip_rect.contains(center)).then_some(center)
            })
        };
        let first = frame(&mut editor, vec![]);
        let pointer = track_label(&first, "Audio 1").expect("first audio lane");
        assert!(track_label(&first, "Audio 8").is_none());
        let mut reached_end = false;
        for _ in 0..12 {
            let output = frame(&mut editor, vec![egui::Event::PointerMoved(pointer), egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.0, -100.0), modifiers: Default::default(),
            }]);
            reached_end |= track_label(&output, "Audio 8").is_some();
        }
        assert!(reached_end);
        assert_eq!(editor.playhead, 0.0);
    }

    #[test]
    fn outlined_timeline_gap_click_seeks_and_double_click_closes() {
        let ctx = egui::Context::default();
        let mut editor = NativeEditor::new(&ctx);
        editor.project = serde_json::from_value(serde_json::json!({
            "clips": [
                {"name":"A", "path":"gap-qa.mkv", "fps":30, "width":64, "height":64, "has_audio":false,
                 "source_start":0, "source_end":2, "timeline_start":0},
                {"name":"B", "path":"gap-qa.mkv", "fps":30, "width":64, "height":64, "has_audio":false,
                 "source_start":2, "source_end":4, "timeline_start":4}
            ]
        })).unwrap();
        let frame = |editor: &mut NativeEditor, events| {
            ctx.run(egui::RawInput {
                time: Some(0.1),
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0))),
                events, ..Default::default()
            }, |ctx| editor.timeline(ctx))
        };
        let output = frame(&mut editor, vec![]);
        let gap = output.shapes.iter().find_map(|entry| match &entry.shape {
            egui::Shape::Text(text) if text.galley.text() == "Gap · 2.00s" => {
                Some(text.pos + text.galley.size() * 0.5)
            }
            _ => None,
        }).expect("labeled video gap");
        frame(&mut editor, vec![egui::Event::PointerMoved(gap)]);
        assert_eq!(editor.playhead, 0.0);
        let button = |pressed| egui::Event::PointerButton {
            pos: gap, pressed, button: egui::PointerButton::Primary, modifiers: Default::default(),
        };
        frame(&mut editor, vec![button(true)]);
        frame(&mut editor, vec![button(false)]);
        assert!((editor.playhead - 3.0).abs() < 0.01);
        assert_eq!(editor.project.video_gaps(), [(2.0, 4.0)]);
        frame(&mut editor, vec![button(true)]);
        frame(&mut editor, vec![button(false)]);
        assert!(editor.project.video_gaps().is_empty());
        assert_eq!(editor.project.clips[1].timeline_start, Some(2.0));
    }

    #[test]
    fn inspector_workflow_keeps_lyric_and_asset_selection() {
        for width in [850.0, 1440.0] {
            let ctx = egui::Context::default();
            let mut editor = NativeEditor::new(&ctx);
            editor.project = serde_json::from_value(serde_json::json!({
                "lyrics": [{"text": "QA lyric", "start": 1.0, "end": 2.0}],
                "audio_tracks": [{"name": "QA sound", "path": "qa.wav", "muted": true, "length": 2.0}],
            })).unwrap();
            editor.pick_lyric(&ctx, 0);
            editor.open_inspector(Inspector::Lyrics);
            let run = |editor: &mut NativeEditor, events| {
                ctx.run(egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 550.0))),
                    events, ..Default::default()
                }, |ctx| {
                    if editor.inspector == Inspector::Media { editor.workspace_rail(ctx); }
                    editor.inspector_panel(ctx);
                })
            };
            let find = |output: &egui::FullOutput, label: &str, right: bool| {
                output.shapes.iter().find_map(|entry| {
                    let egui::Shape::Text(text) = &entry.shape else { return None; };
                    let pos = text.pos + text.galley.size() * 0.5;
                    (text.galley.text() == label && (pos.x > width / 2.0) == right &&
                        entry.clip_rect.contains(pos)).then_some(pos)
                }).unwrap_or_else(|| panic!("Missing {label} at {width}"))
            };
            let click = |editor: &mut NativeEditor, label, right| {
                let output = run(editor, vec![]);
                let pos = find(&output, label, right);
                let pointer = |pressed| egui::Event::PointerButton {
                    pos, pressed, button: egui::PointerButton::Primary, modifiers: Default::default(),
                };
                run(editor, vec![egui::Event::PointerMoved(pos), pointer(true)]);
                run(editor, vec![pointer(false)]);
                run(editor, vec![])
            };
            click(&mut editor, "+0.1 s", true);
            assert!((editor.project.lyrics[0].start - 1.1).abs() < 1.0e-9);
            let output = click(&mut editor, "Style", true);
            find(&output, "Entire project · Main style", true);
            editor.open_inspector(Inspector::Lyrics);
            let output = run(&mut editor, vec![]);
            find(&output, "Selected lyric · Line 1", true);
            assert_eq!(editor.lyric_selection.active, Some(0));
            let output = click(&mut editor, "Animate", true);
            find(&output, "Lyric keyframes (0)", true);
            editor.open_inspector(Inspector::Media);
            let output = click(&mut editor, "QA sound", false);
            find(&output, "Audio track · QA sound", true);
            assert_eq!(editor.selected_audio, Some(0));
            editor.open_inspector(Inspector::Export);
            let output = run(&mut editor, vec![]);
            find(&output, "Entire project", true);
            assert!(editor.inspector == Inspector::Export);
            assert_eq!(editor.selected_audio, Some(0));
            assert_eq!(editor.lyric_selection.active, Some(0));
        }
    }

    #[test]
    #[ignore = "checks the pre-0.9 layout and button faces; rewrite for the studio layout"]
    fn workflow_navigation_fits_and_switches_steps_at_both_sizes() {
        for (width, height) in [(850.0, 550.0), (1360.0, 850.0)] {
            let ctx = egui::Context::default();
            let mut editor = NativeEditor::new(&ctx);
            assert!(editor.inspector == Inspector::Edit);
            assert!(editor.inspector.has_timeline());
            editor.open_inspector(Inspector::Media);
            editor.playhead = 1.5;
            editor.selected_audio = Some(0);
            let frame = |editor: &mut NativeEditor, events| {
                ctx.run(egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, height))),
                    events, ..Default::default()
                }, |ctx| editor.top_bar(ctx))
            };
            let find = |output: &egui::FullOutput, label| {
                output.shapes.iter().find_map(|entry| {
                    let egui::Shape::Text(text) = &entry.shape else { return None; };
                    let rect = egui::Rect::from_min_size(text.pos, text.galley.size());
                    (text.galley.text().contains(label) && entry.clip_rect.contains(rect.center())).then_some(rect.center())
                }).unwrap_or_else(|| panic!("{label} missing at {width}: {:?}", output.shapes.iter().filter_map(|entry| {
                    if let egui::Shape::Text(text) = &entry.shape { Some(text.galley.text()) } else { None }
                }).collect::<Vec<_>>()))
            };
            let click = |editor: &mut NativeEditor, label| {
                let output = frame(editor, vec![]);
                let pos = find(&output, label);
                let pointer = |pressed| egui::Event::PointerButton {
                    pos, pressed, button: egui::PointerButton::Primary, modifiers: Default::default(),
                };
                frame(editor, vec![egui::Event::PointerMoved(pos), pointer(true)]);
                frame(editor, vec![pointer(false)]);
            };
            frame(&mut editor, vec![]);
            let output = frame(&mut editor, vec![]);
            if width >= 960.0 {
                for (_, label) in STEPS { find(&output, label); }
                click(&mut editor, "Export");
                assert!(editor.inspector == Inspector::Export);
                assert!(!editor.inspector.has_timeline());
                click(&mut editor, "Back");
                assert!(editor.inspector == Inspector::Style);
            } else {
                find(&output, "Step 1 of 6 · Project & Media");
                click(&mut editor, "Next");
                assert!(editor.inspector == Inspector::Edit);
                assert!(!editor.edit_media_bin_visible(&ctx));
                click(&mut editor, "Media Bin");
                assert!(editor.edit_media_bin_visible(&ctx));
                click(&mut editor, "Back");
                assert!(editor.inspector == Inspector::Media);
            }
            assert_eq!(editor.playhead, 1.5);
            assert_eq!(editor.selected_audio, Some(0));
        }
    }
}
