#![cfg_attr(windows, windows_subsystem = "windows")]
//! Sl-Envy native Windows editor foundation. No HTML, WebView, or local server.
mod audio;
mod export;
mod fonts;
mod encoding;
mod library;
mod medal_preview;
#[cfg(windows)]
mod track_dialog;
mod effects;
mod keyframe;
mod legacy;
mod media;
mod model;
mod player;
mod render;
mod srt;
mod storage;
mod swarm;
mod slow;
mod transcribe;
mod viewport;
mod palette;
mod lyric_panel;
mod lyric_selection;
mod style_panel;
mod caption_canvas;
mod workspace_ui;
mod bar_edit;
mod clip_edit;
mod filmstrip;
mod waveform;

use eframe::egui::{self, Color32, ColorImage, RichText, TextureHandle, TextureOptions};
use model::{Clip, Project};
use std::{collections::VecDeque, fs, path::PathBuf,
    sync::mpsc::{self, Receiver, Sender}, time::{Duration, Instant}};

const BG: Color32 = Color32::from_rgb(10, 10, 13);
const PANEL: Color32 = Color32::from_rgb(18, 18, 24);
const PURPLE: Color32 = Color32::from_rgb(163, 133, 235);
const GRAY: Color32 = Color32::from_rgb(154, 156, 166);

#[derive(PartialEq, Eq, Clone, Copy, Hash)]
enum Inspector { Lyrics, Media, Audio, Style, VideoFx, Image, Animate, Export }

const NAV: &[(&str, &[(Inspector,&str,&str)])] = &[
    ("Create", &[(Inspector::Media,"Media","Video & audio"),(Inspector::Lyrics,"Lyrics","Words & timing")]),
    ("Design", &[(Inspector::Style,"Style","Text & presets"),(Inspector::VideoFx,"Video FX","Color & motion"),
        (Inspector::Image,"Overlays","Images & layers"),(Inspector::Animate,"Animate","Keyframes & timing")]),
    ("Finish", &[(Inspector::Export,"Export","Render output")]),
];

struct ExportHistory {
    path: PathBuf,
    outcome: String,
    retry: Option<export::ExportRequest>,
}

struct NativeEditor {
    project: Project,
    lyrics_tool: transcribe::LyricsTool,
    logo: TextureHandle,
    nav_icons: TextureHandle,
    preview_scale: f32,
    frame_times: VecDeque<Instant>,
    history: storage::History,
    show_inspector: bool,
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
    quick_lyric: Option<caption_canvas::QuickLyric>,
    frame: Option<TextureHandle>,
    swarm: swarm::Swarm,
    library: library::Library,
    timeline_view: viewport::TimelineView,
    filmstrips:filmstrip::Filmstrips,
    waves:waveform::Waveforms,
    video_lane_height:f32,
    tracks_open: bool,
    #[cfg(windows)]
    track_dialog: track_dialog::Dialog,
    focus_preview: bool,
    playhead: f64,
    playing: bool,
    played_from: f64,
    played_at: Instant,
    lite_mode: bool,
    inspector: Inspector,
    selected_clip: Option<usize>,
    lyric_selection: lyric_selection::Selection,
    lyric_filter: usize,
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
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        cc.egui_ctx.set_theme(egui::ThemePreference::Dark);
        cc.egui_ctx.set_visuals(egui::Visuals::dark());
        let mut style = (*cc.egui_ctx.style()).clone();
        style.visuals.window_fill = BG;
        style.visuals.panel_fill = PANEL;
        style.visuals.selection.bg_fill = PURPLE;
        style.visuals.hyperlink_color = PURPLE;
        style.spacing.item_spacing = egui::vec2(8.0,7.0);
        style.spacing.button_padding = egui::vec2(10.0,6.0);
        style.visuals.widgets.inactive.bg_fill = Color32::from_rgb(27,26,32);
        style.visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(27,26,32);
        style.visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1.0_f32,Color32::from_rgb(52,49,61));
        style.visuals.selection.bg_fill = Color32::from_rgb(78,59,122);
        style.visuals.panel_fill = Color32::from_rgb(14,13,18);
        style.spacing.item_spacing = egui::vec2(7.0,6.0);
        for state in [&mut style.visuals.widgets.inactive,&mut style.visuals.widgets.active,&mut style.visuals.widgets.hovered] {
            state.corner_radius=egui::CornerRadius::same(7);
        }
        style.visuals.widgets.hovered.weak_bg_fill=Color32::from_rgb(47,43,56);
        style.visuals.widgets.active.weak_bg_fill=Color32::from_rgb(65,53,82);
        cc.egui_ctx.set_style(style);
        let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/sl-envy.png")).expect("bundled Sl-Envy icon");
        let logo = cc.egui_ctx.load_texture("Sl-Envy logo",ColorImage::from_rgba_unmultiplied(
            [icon.width as usize,icon.height as usize], &icon.rgba),TextureOptions::LINEAR);
        let atlas=eframe::icon_data::from_png_bytes(include_bytes!("../assets/workspace-icons.png")).expect("workspace icons");
        let nav_icons=cc.egui_ctx.load_texture("Workspace icons",ColorImage::from_rgba_unmultiplied([atlas.width as usize,atlas.height as usize],&atlas.rgba),TextureOptions::LINEAR);
        let (import_tx, import_rx) = mpsc::channel();
        let (legacy_tx, legacy_rx) = mpsc::channel();
        Self {
            logo, nav_icons, preview_scale:1.0,frame_times:VecDeque::new(),history: storage::History::new(&Project::default()), show_inspector: true,
            show_actions: false, action_query: String::new(), action_index:0,show_keys:false, recovered_from: None,
            project: Project::default(), lyrics_tool: Default::default(), player: player::VideoPlayer::new(),
            audio: audio::AudioPreview::new(), pending_play: false,
            awaiting_first_frame: false,
            awaiting_still: false,
            quick_lyric: None,
            tracks_open: false,
            #[cfg(windows)]
            track_dialog: Default::default(),
            frame: None, swarm: swarm::Swarm::new(), library: Default::default(), timeline_view: Default::default(),filmstrips:Default::default(),waves:Default::default(),video_lane_height:132.0, focus_preview: false, playhead: 0.0, playing: false,
            played_from: 0.0, played_at: Instant::now(), lite_mode: false,
            inspector: Inspector::Media, selected_clip: None, lyric_selection: Default::default(), lyric_filter:0,
            editing_look: None,
            selected_image: None, selected_audio: None,
            export_progress: None, export_events: None,
            export_queue: VecDeque::new(), export_running: None, export_cancel: None, export_finished: VecDeque::new(),
            import_tx, import_rx, import_generation: 0,
            status: "Ready. Add a video to begin.".into(),
            fullscreen: false, input_project: None, hardware_export: true, export_settings: Default::default(),
            deferred_preview: None, defer_until_release: false, dropped_videos: Vec::new(),
            legacy_tx, legacy_rx, legacy_notices: Vec::new(), show_legacy_notices: false,
        }
    }

    fn update_playhead(&mut self) {
        if self.playing {
            // Sound drives the timeline clock when it is playing. A separate
            // wall clock is used only for footage with no sound or no device.
            let position = self.audio.position().unwrap_or_else(||
                self.played_from + self.played_at.elapsed().as_secs_f64());
            self.playhead = position.min(self.project.duration());
            if self.playhead >= self.project.duration() {
                self.playing = false;
                self.player.stop();
                self.audio.stop();
            }
        }
    }

    fn request_frame(&mut self, ctx: &egui::Context) {
        self.awaiting_still = self.project.duration() > 0.0;
        if !self.awaiting_still { self.frame = None; return; }
        self.player.request(ctx.clone(), self.project.clone(), self.playhead.min((self.project.duration() - 1.0/self.project.fps).max(0.0)),
                            false, self.lite_mode);
    }

    fn request_frame_playing(&self, ctx: &egui::Context) {
        if self.project.duration() <= 0.0 { return; }
        self.player.request(ctx.clone(), self.project.clone(), self.playhead.min((self.project.duration() - 1.0/self.project.fps).max(0.0)),
                            true, self.lite_mode);
    }

    fn wants_playback(&self) -> bool {
        self.playing || self.pending_play || self.awaiting_first_frame
    }

    fn pause(&mut self) {
        self.update_playhead();
        self.frame_times.clear();
        self.deferred_preview = None;
        self.playing = false;
        self.pending_play = false;
        self.awaiting_first_frame = false;
        self.awaiting_still = false;
        self.player.stop();
        self.audio.stop();
    }

    fn start_playback(&mut self, ctx: &egui::Context) {
        self.quick_lyric = None;
        if self.project.duration() <= 0.0 { return; }
        self.deferred_preview = None;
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
        if resume && self.playhead < self.project.duration() {
            self.start_playback(ctx);
        } else {
            self.request_frame(ctx);
        }
    }

    fn modified(&mut self, ctx: &egui::Context) {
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
        // Keep the current composition moving while the control is being edited.
        self.deferred_preview = Some(Instant::now() + Duration::from_millis(170));
        self.defer_until_release = true;
        ctx.request_repaint_after(Duration::from_millis(180));
    }

    fn scrub(&mut self, ctx: &egui::Context, position: f64) {
        self.quick_lyric = None;
        self.pause();
        self.playhead = position.clamp(0.0, self.project.duration());
        self.deferred_preview = Some(Instant::now() + Duration::from_millis(90));
        self.defer_until_release = false;
        ctx.request_repaint_after(Duration::from_millis(90));
    }

    fn flush_preview_refresh(&mut self, ctx: &egui::Context) {
        if let Some(deadline) = self.deferred_preview {
            // Never restart FFmpeg while a slider or handle is still held. A
            // pause in mouse motion used to trigger a restart mid-drag, which
            // showed up as a hitch or flash on every pause.
            let held = self.defer_until_release && ctx.input(|i| i.pointer.any_down());
            if held {
                ctx.request_repaint_after(Duration::from_millis(60));
            } else if Instant::now() >= deadline {
                self.refresh_preview(ctx);
            } else {
                ctx.request_repaint_after(deadline.saturating_duration_since(Instant::now()));
            }
        }
    }

    fn import_video_paths(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() { return; }
        // Import a batch in selection order, not in arbitrary thread order.
        let tx = self.import_tx.clone();
        let generation = self.import_generation;
        std::thread::spawn(move || {
            for path in paths {
                // A late result from a previous project must not populate the
                // current project's timeline.
                let _ = tx.send((generation, media::probe(&path)));
            }
        });
        self.status = "Importing video metadata...".into();
    }

    fn import_video(&mut self) {
        if let Some(paths) = rfd::FileDialog::new()
            .add_filter("Video", &["mp4", "mov", "mkv", "avi", "webm"])
            .pick_files() {
            self.import_video_paths(paths);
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
        self.import_video_paths(paths);
    }

    fn import_song(&mut self, ctx: &egui::Context) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Music", &["mp3", "wav", "m4a", "flac", "ogg"])
            .pick_file() {
            self.project.song = Some(path);
            self.status = "Song added".into();
            self.modified(ctx);
        }
    }

    fn import_audio_tracks(&mut self, ctx: &egui::Context) {
        if let Some(paths) = rfd::FileDialog::new()
            .add_filter("Audio", &["mp3", "wav", "m4a", "flac", "ogg", "aac"])
            .pick_files() {
            let at = self.playhead;
            for path in paths {
                let name = path.file_name().map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| "Sound track".into());
                self.project.audio_tracks.push(model::AudioTrack {
                    path, name, start: at, ..Default::default()
                });
            }
            self.selected_audio = self.project.audio_tracks.len().checked_sub(1);
            self.inspector = Inspector::Audio;
            self.status = "Audio tracks added to the timeline".into();
            self.modified(ctx);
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
        self.quick_lyric = None;
        self.lyric_filter=0;
        self.editing_look = None;
        self.timeline_view = Default::default();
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
            self.pause(); self.status=format!("Preview failed: {error}");
        }
        if let Some(frame) = self.player.latest() {
            self.awaiting_still = false;
            if self.awaiting_first_frame {
                self.awaiting_first_frame = false;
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
            let image = ColorImage::from_rgb([frame.width, frame.height], &frame.rgb);
            match self.frame.as_mut() {
                // Same-size frames are written into the existing GL texture.
                // A full set() makes egui_glow delete and re-create the
                // texture on every frame, which flickers on some Windows
                // drivers and wastes GPU time.
                Some(texture) if texture.size() == image.size => {
                    let delta = egui::epaint::ImageDelta::partial([0, 0], image, TextureOptions::LINEAR);
                    ctx.tex_manager().write().set(texture.id(), delta);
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

    fn project_menu(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
                if ui.button("New project").clicked() {
                    self.pause();
                    self.import_generation = self.import_generation.wrapping_add(1);
                    self.project = Project::default(); self.reset_history(); self.frame = None;
                    self.audio.refresh(&self.project, ctx);
                    self.input_project = None; self.selected_clip = None;
                    self.selected_audio = None;
                    self.lyric_selection.clear(); self.selected_image = None; self.playhead = 0.0;
                }
                // Keep project operations together instead of overflowing the
                // toolbar as new native/legacy project formats are supported.

                    if ui.button("Open native JSON...").clicked() {
                        self.open_project(ctx); ui.close();
                    }
                    if ui.button("Import original .lyricsproj...").clicked() {
                        self.import_legacy_project(ctx); ui.close();
                    }
                    ui.separator();
                    if ui.button("Save").clicked() { self.save_project(); ui.close(); }
                    if ui.button("Save as native JSON...").clicked() { self.save_project_as(); ui.close(); }
                    if !self.legacy_notices.is_empty() && ui.button("View import report").clicked() {
                        self.show_legacy_notices = true; ui.close();
                    }

        ui.menu_button("Recover autosave", |ui| {
            let drafts = storage::recoveries();
            if drafts.is_empty() { ui.label("No recovery drafts"); }
            for (name,path) in drafts {
                if ui.button(name).on_hover_text(path.display().to_string()).clicked() {
                    self.load_native(ctx,path,true);
                    ui.close();
                }
            }
        });
    }

    fn top_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("topbar").exact_height(57.0).show(ctx, |ui| {
            ui.horizontal_centered(|ui| {
                egui::Frame::new().fill(Color32::from_rgb(65,48,95)).corner_radius(11)
                    .inner_margin(egui::Margin::symmetric(16,5)).show(ui, |ui| {
                        ui.set_min_width(if ctx.content_rect().width()>1050.0 {159.0} else {92.0});
                        ui.image((self.logo.id(),egui::vec2(26.0,26.0)));
                        // The 2.1.1 recording (reference/Sl-Envy-2.1.1-gui-reference.mp4) shows the name in plain white.
                        ui.label(RichText::new("Sl-Envy").size(18.0).color(Color32::WHITE).strong());
                    });
                let project_title=if self.project.clips.is_empty() && self.project.name=="Untitled Edit" {"No video loaded"} else {&self.project.name};
                let project_title=project_title.to_owned();
                // Reference project chip: a status dot (green once a video is loaded, grey before) then the name.
                let loaded=!self.project.clips.is_empty();
                let (chip_dot,_)=ui.allocate_exact_size(egui::vec2(8.0,8.0),egui::Sense::hover());
                ui.painter().circle_filled(chip_dot.center(),3.0,if loaded {Color32::from_rgb(94,222,154)} else {Color32::from_gray(90)});
                ui.menu_button(project_title, |ui| {
                    ui.label("Project name");
                    if ui.text_edit_singleline(&mut self.project.name).changed(){self.history.changed(&self.project,true);}
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui| {
                    if ui.add(workspace_ui::primary("Export").min_size(egui::vec2(74.0,34.0))).clicked() {
                        self.focus_preview = false; self.inspector = Inspector::Export; self.show_inspector = true;
                    }
                    ui.menu_button("View", |ui| {
                        if ui.checkbox(&mut self.lite_mode,"Lite preview").changed() { self.modified(ctx); }
                        if ui.button("Keyboard shortcuts").clicked(){self.show_keys=true;ui.close();}
                        if ui.button("Fullscreen").clicked() {
                            self.fullscreen = !self.fullscreen;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fullscreen)); ui.close();
                        }
                    });
                    
                    if ui.toggle_value(&mut self.show_inspector,"Inspector").changed() { self.focus_preview=false; }
                    if ui.button("Search actions   Ctrl K").clicked() { self.action_query.clear(); self.action_index=0; self.show_actions = true; }
                });
            });
        });
    }

    fn workspace_rail(&mut self,ctx: &egui::Context) {
        let wide=ctx.content_rect().width()>=1050.0;
        egui::SidePanel::left("workspace_rail").exact_width(if wide {207.0} else {158.0})
            .frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin::symmetric(10,10))).show(ctx,|ui| {
            egui::ScrollArea::vertical().id_salt("rail_scroll").show(ui,|ui| {
                ui.add_space(9.0);
                ui.horizontal(|ui|{
                    // Reference `.railbrand`: a rounded violet tile holding a four-point sparkle, the two-line
                    // title and a glowing dot at the right edge. The sparkle is painted, so it needs no font glyph.
                    let (tile,_)=ui.allocate_exact_size(egui::vec2(27.0,27.0),egui::Sense::hover());
                    let painter=ui.painter();
                    painter.rect_filled(tile,9,Color32::from_rgb(36,28,66));
                    painter.rect_stroke(tile,9,(1.0,Color32::from_rgb(85,67,138)),egui::StrokeKind::Inside);
                    let c=tile.center();
                    let (long,short)=(8.0,2.2);
                    painter.add(egui::Shape::convex_polygon(vec![
                        egui::pos2(c.x,c.y-long),egui::pos2(c.x+short,c.y-short),egui::pos2(c.x+long,c.y),egui::pos2(c.x+short,c.y+short),
                        egui::pos2(c.x,c.y+long),egui::pos2(c.x-short,c.y+short),egui::pos2(c.x-long,c.y),egui::pos2(c.x-short,c.y-short),
                    ],Color32::from_rgb(196,181,253),egui::Stroke::NONE));
                    ui.vertical(|ui| {ui.spacing_mut().item_spacing.y=0.0;
                        ui.label(RichText::new("WORKSPACE").strong().size(11.0).color(Color32::from_rgb(222,214,255)));
                        ui.label(RichText::new("CREATIVE EDITOR").size(9.0).color(Color32::from_rgb(112,105,132)));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui|{
                        let (dot,_)=ui.allocate_exact_size(egui::vec2(9.0,9.0),egui::Sense::hover());
                        ui.painter().circle_filled(dot.center(),6.0,Color32::from_rgba_unmultiplied(113,88,208,70));
                        ui.painter().circle_filled(dot.center(),2.5,Color32::from_rgb(140,117,232));
                    });
                });
                ui.separator();
                let height=((ctx.content_rect().height()-440.0)/7.0).clamp(40.0,62.0);
                let mut index=0;
                for (group,entries) in NAV {
                    ui.add_space(5.0);
                    ui.vertical_centered(|ui| ui.label(RichText::new(group.to_uppercase()).size(10.0).color(GRAY)));
                    for &(item,label,detail) in *entries {
                        let active=item==self.inspector || item==Inspector::Media && self.inspector==Inspector::Audio;
                        if workspace_ui::nav(ui,self.nav_icons.id(),index,label,detail,active,height).clicked(){
                            self.inspector=item; self.show_inspector=true;
                        }
                        index+=1;
                    }
                }
                ui.add_space((ctx.content_rect().bottom()-ui.cursor().top()-140.0).max(9.0));ui.separator();
                ui.label(RichText::new("YOUR PROJECT").small().color(GRAY));
                ui.menu_button("Projects   Ctrl S",|ui| self.project_menu(ui,ctx));
                if ui.button("Medal clips").clicked(){self.library.open=true;}
                ui.horizontal(|ui|{
                    let (dot,_)=ui.allocate_exact_size(egui::vec2(8.0,8.0),egui::Sense::hover());
                    ui.painter().circle_filled(dot.center(),2.5,Color32::from_rgb(74,190,120));
                    ui.label(RichText::new("Changes save automatically").size(9.0).color(Color32::from_rgb(86,94,109)));
                });
            });
        });
    }

    fn media_controls(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
            ui.label(RichText::new("MEDIA").size(11.0).strong());
            if ui.add_sized([ui.available_width(),40.0],workspace_ui::primary("Open video")).clicked() {
                if let Some(path)=rfd::FileDialog::new().add_filter("Video",&["mp4","mov","mkv","avi","webm"]).pick_file() {
                    if self.project.duration()>0.0 {self.dropped_videos=vec![path];}
                    else {self.import_video_paths(vec![path]);}
                }
            }
            ui.columns(2,|cols|{
                if cols[0].add_sized([cols[0].available_width(),33.0],egui::Button::new("Add video")).clicked(){self.import_video();}
                if cols[1].add_sized([cols[1].available_width(),33.0],egui::Button::new("Add audio")).clicked(){self.import_audio_tracks(ctx);}
            });
            if self.project.clips.is_empty(){ui.label(RichText::new("Pick a video to start editing.").size(11.0).color(GRAY));}
            ui.separator();
            let lines=ui.add_enabled_ui(!self.project.lock_lyrics,|ui|self.lyrics_tool.panel(ui,&self.project,self.import_generation)).inner;
            if let Some(lines)=lines {
                if self.project.lock_lyrics {self.status="Lyrics are locked. Transcription did not replace the lines.".into();}
                else {self.project.lyrics=lines; self.lyric_selection.clear(); self.modified(ctx);}
            }
            ui.collapsing("Media tools",|ui|{
                if ui.button("Audio mixer").clicked() { self.inspector = Inspector::Audio; }
                if ui.button("Add song").clicked() { self.import_song(ctx); }
                if ui.add_enabled(!self.project.lock_lyrics,egui::Button::new("Import lyrics (.srt)")).clicked() { self.import_lyrics(ctx); }
                if ui.button("Add image overlay").clicked() { self.import_images(ctx); }
                if ui.button("Save lyrics (.srt)").clicked() { self.export_srt(); }
            });
            if !self.project.clips.is_empty(){ui.label(RichText::new("Video clips").strong());}
            for (i, clip) in self.project.clips.iter().enumerate() {
                if ui.selectable_label(self.selected_clip == Some(i),
                    format!("{:02}  {} ({:.1}s)", i+1, clip.name, clip.duration())).clicked() {
                    self.selected_clip = Some(i);
                    self.inspector = Inspector::Media;
                }
            }
            ui.separator();
            if self.project.song.is_some() || !self.project.audio_tracks.is_empty(){ui.label(RichText::new("Audio tracks").strong());}
            if self.project.song.is_some() {
                if ui.selectable_label(false,"Main song (replacement music)").clicked() {
                    self.selected_audio=None; self.inspector=Inspector::Audio;
                }
            }
            for (i, track) in self.project.audio_tracks.iter().enumerate() {
                if ui.selectable_label(self.selected_audio==Some(i),
                    format!("{:.1}s  {}{}",track.start,track.name,if track.muted {" (muted)"} else {""})).clicked() {
                    self.selected_audio=Some(i); self.inspector=Inspector::Audio;
                }
            }
            ui.separator();
            if !self.project.images.is_empty(){ui.label(RichText::new("Image overlays").strong());}
            for (i, image) in self.project.images.iter().enumerate() {
                if ui.selectable_label(self.selected_image == Some(i),
                    format!("{:.1}s  {}", image.start, image.name)).clicked() {
                    self.selected_image = Some(i);
                    self.inspector = Inspector::Image;
                }
            }
            ui.separator();
            ui.label(RichText::new("Lyrics").strong());
            let mut lyric_jump = None;
            egui::ScrollArea::vertical().show(ui, |ui| {
                for (i, line) in self.project.lyrics.iter().enumerate() {
                    if ui.selectable_label(self.lyric_selection.contains(i),
                        format!("{:.1}s  {}", line.start, line.text.replace('\n', " / "))).clicked() {
                        lyric_jump = Some((i, line.start));
                    }
                }
            });
            if let Some((index, time)) = lyric_jump {
                self.pick_lyric(ctx,index);
                self.seek(ctx, time);
            }
    }

    fn inspector_panel(&mut self, ctx: &egui::Context) {
        egui::SidePanel::right("inspector").resizable(true)
            .default_width(365.0).width_range(240.0..=(ctx.content_rect().width()*0.34).clamp(240.0,610.0)).frame(egui::Frame::new().fill(PANEL).inner_margin(egui::Margin::symmetric(17,12))).show(ctx, |ui| {
            ui.add_space(9.0);
            let title = NAV.iter().flat_map(|(_,items)| items.iter()).find(|(item,_,_)| *item==self.inspector)
                .map(|(_,name,_)| *name).unwrap_or("Audio");
            let (section,desc)=match self.inspector {
                Inspector::Media=>("CREATE · STEP 1","Bring in your video and music, then create timed lyrics."),
                Inspector::Lyrics=>("CREATE · STEP 2","Edit the words, fine-tune timing, and review every line."),
                Inspector::Style=>("DESIGN","Choose a preset or craft the exact look of your lyrics."),
                Inspector::VideoFx=>("DESIGN","Shape the color, texture, framing, and motion of your video."),
                Inspector::Image=>("DESIGN","Position and customize images on your canvas."),
                Inspector::Animate=>("DESIGN","Add keyframes and bring text or images to life."),
                Inspector::Export=>("FINISH · STEP 3","Choose your destination, review quality, and render your video."),
                Inspector::Audio=>("CREATE · STEP 1","Mix your music and clip audio."),
            };
            workspace_ui::eyebrow(ui,section);
            ui.heading(title);
            ui.label(RichText::new(desc).size(11.0).color(GRAY));
            ui.add_space(8.0);

            ui.separator();
            let mut changed = false;
            egui::ScrollArea::vertical()
                .id_salt(("inspector_fields", self.inspector))
                .scroll_source(egui::scroll_area::ScrollSource { drag: false, ..Default::default() })
                .show(ui, |ui| {
            match self.inspector {
                Inspector::Lyrics => {changed |= self.lyric_panel(ui,ctx);}
                Inspector::Media => {
                    self.media_controls(ui,ctx);
                    if self.selected_clip.is_some() { ui.heading("Clip settings"); }
                    if let Some(i) = self.selected_clip {
                        if i < self.project.clips.len() {
                            let start = self.project.clip_starts().nth(i).unwrap_or_default();
                            let clip = &mut self.project.clips[i];
                            ui.label(&clip.name);
                            let mut pinned = clip.timeline_start.is_some();
                            if ui.checkbox(&mut pinned, "Set timeline position").changed() {
                                clip.timeline_start = pinned.then_some(start);
                                changed = true;
                            }
                            if let Some(at) = &mut clip.timeline_start {
                                changed |= ui.add(egui::DragValue::new(at).speed(0.05)
                                    .range(0.0..=36000.0).prefix("Start: ").suffix(" s")).changed();
                                changed |= ui.add(egui::DragValue::new(&mut clip.track)
                                    .prefix("Video track: ")).changed();
                            } else if clip.track != 0 {
                                clip.track = 0;
                                changed = true;
                            }
                            ui.label(RichText::new("Clip time and speed").small().color(GRAY));
                            changed |= ui.add(egui::Slider::new(&mut clip.speed, 0.25..=2.0)
                                .text("Playback speed (0.25x–2x)")).changed();
                            changed |= ui.checkbox(&mut clip.muted,"Mute this clip's audio").changed();
                            let length = clip.duration();
                            changed |= ui.add(egui::Slider::new(&mut clip.fade_in, 0.0..=length).text("Fade in (s)")).changed();
                            changed |= ui.add(egui::Slider::new(&mut clip.fade_out, 0.0..=length).text("Fade out (s)")).changed();
                            ui.label(format!("Timeline length: {:.2}s",clip.duration()));
                            changed |= ui.add(egui::DragValue::new(&mut clip.source_start)
                                .speed(0.05).range(0.0..=clip.source_end-0.01)
                                .prefix("In: ").suffix("s")).changed();
                            changed |= ui.add(egui::DragValue::new(&mut clip.source_end)
                                .speed(0.05).range(clip.source_start+0.01..=36000.0)
                                .prefix("Out: ").suffix("s")).changed();
                            if ui.button("Delete clip").clicked() {
                                self.project.clips.remove(i);
                                self.selected_clip = None;
                                changed = true;
                            }
                            if !pinned && i > 0 && ui.button("Move clip earlier").clicked() {
                                self.project.clips.swap(i, i-1);
                                self.selected_clip = Some(i-1); changed = true;
                            }
                            if !pinned && i+1 < self.project.clips.len()
                                && ui.button("Move clip later").clicked() {
                                self.project.clips.swap(i, i+1);
                                self.selected_clip = Some(i+1); changed = true;
                            }
                        }
                    }
                }
                Inspector::Audio => {
                    ui.heading("Audio mixer");
                    ui.label(RichText::new("All tracks use the export audio graph for native preview sound.")
                        .small().color(GRAY));
                    if ui.button("+ Import sound / music").clicked() { self.import_audio_tracks(ctx); }
                    if self.project.song.is_some() {
                        ui.label("Main song (legacy replacement track)");
                        changed |= ui.add(egui::Slider::new(&mut self.project.song_volume,0.0..=2.0)
                            .text("Main song volume")).changed();
                        if ui.button("Remove main song").clicked() {
                            self.project.song=None; changed=true;
                        }
                    }
                    changed |= ui.checkbox(&mut self.project.mix_game_audio,
                        "Mix gameplay audio with music").changed();
                    ui.separator();
                    ui.label("Choose an audio track in the Media panel to edit its range.");
                    if let Some(i)=self.selected_audio {
                        if let Some(track)=self.project.audio_tracks.get_mut(i) {
                            ui.label(&track.name);
                            changed |= ui.add(egui::DragValue::new(&mut track.start)
                                .speed(0.02).range(0.0..=36000.0).prefix("Timeline start: ").suffix("s")).changed();
                            changed |= ui.add(egui::DragValue::new(&mut track.source_start)
                                .speed(0.02).range(0.0..=36000.0).prefix("Source in: ").suffix("s")).changed();
                            changed |= ui.add(egui::DragValue::new(&mut track.length)
                                .speed(0.05).range(0.0..=36000.0).prefix("Length: ").suffix("s")).changed();
                            ui.label(RichText::new("Length 0: play to timeline end").small().color(GRAY));
                            changed |= ui.add(egui::Slider::new(&mut track.volume,0.0..=2.0)
                                .text("Track volume")).changed();
                            changed |= ui.add(egui::Slider::new(&mut track.fade_in,0.0..=5.0)
                                .text("Fade in (s)")).changed();
                            changed |= ui.add(egui::Slider::new(&mut track.fade_out,0.0..=5.0)
                                .text("Fade out (s)")).changed();
                            changed |= ui.checkbox(&mut track.muted,"Mute track").changed();
                            if ui.button("Delete audio track").clicked() {
                                self.project.audio_tracks.remove(i);
                                self.selected_audio=None; changed=true;
                            }
                        }
                    }
                }
                Inspector::Style => { changed |= self.style_panel(ui); }
                Inspector::VideoFx => {
                    changed |= slow::controls(ui, &mut self.project,self.playhead);
                    changed |= self.project.video_effects.controls(ui);
                    changed |= crate::effects::adjustment_controls(ui, &mut self.project, self.playhead);
                    ui.heading("Video effects");
                    changed |= ui.checkbox(&mut self.project.motion_blur,
                        "Motion blur (shared renderer)").changed();
                    if self.project.motion_blur {
                        let mut angle = self.project.shutter_angle.unwrap_or(180.0);
                        if ui.add(egui::Slider::new(&mut angle, 0.0..=1080.0).text("Shutter angle")).changed() {
                            self.project.shutter_angle = Some(angle);
                            changed = true;
                        }
                        if ui.checkbox(&mut self.project.smooth_shutter, "Longer shutter").changed() {
                            self.project.shutter_angle = Some(angle);
                            changed = true;
                        }
                        changed |= ui.add(egui::Slider::new(&mut self.project.motion_samples, 2..=12)
                            .text("Shutter samples")).changed();
                    }
                    ui.label(RichText::new("Preview and export share exactly the same blur filter.")
                        .small().color(GRAY));
                    ui.separator();
                    ui.heading("Cinematic bars");
                    changed |= ui.add(egui::Slider::new(&mut self.project.bars.height_pct, 0.0..=30.0)
                        .text("Bar height %")).changed();
                    egui::ComboBox::from_label("Movement")
                        .selected_text(match self.project.bars.mode.as_str() {
                            "enter" => "Slide in", "exit" => "Slide out", "enter_exit" => "Slide in + out", _ => "Static" })
                        .show_ui(ui, |ui| {
                            for (v, label) in [("static", "Static"), ("enter", "Slide in"),
                                ("exit", "Slide out"), ("enter_exit", "Slide in + out")] {
                                changed |= ui.selectable_value(&mut self.project.bars.mode, v.into(), label).clicked();
                            }
                        });
                    changed |= ui.add(egui::DragValue::new(&mut self.project.bars.start)
                        .speed(0.1).range(0.0..=36000.0).prefix("Start: ").suffix("s")).changed();
                    changed |= ui.add(egui::DragValue::new(&mut self.project.bars.end)
                        .speed(0.1).range(0.0..=36000.0).prefix("End (0 = video end): ").suffix("s")).changed();
                    ui.horizontal(|ui| {
                        if ui.button("Start at playhead").clicked() {
                            self.project.bars.start = self.playhead; changed = true;
                        }
                        if ui.button("End at playhead").clicked() {
                            self.project.bars.end = self.playhead; changed = true;
                        }
                    });
                    changed |= ui.add(egui::Slider::new(&mut self.project.bars.enter_seconds, 0.1..=6.0)
                        .text("Slide-in seconds")).changed();
                    changed |= ui.add(egui::Slider::new(&mut self.project.bars.exit_seconds, 0.1..=6.0)
                        .text("Slide-out seconds")).changed();
                    ui.label(RichText::new("The bars appear as a block in the timeline.")
                        .small().color(GRAY));
                }
                Inspector::Image => {
                    ui.heading("Image overlays");
                    if ui.button("+ Add image").clicked() { self.import_images(ctx); }
                    if let Some(i) = self.selected_image {
                        if let Some(image) = self.project.images.get_mut(i) {
                            ui.label(&image.name);
                            changed |= ui.add(egui::DragValue::new(&mut image.start)
                                .speed(0.05).range(0.0..=36000.0).prefix("Start: ").suffix("s")).changed();
                            changed |= ui.add(egui::DragValue::new(&mut image.end)
                                .speed(0.05).range(0.0..=36000.0).prefix("End: ").suffix("s")).changed();
                            changed |= ui.add(egui::Slider::new(&mut image.x_pct, 0.0..=100.0)
                                .text("Horizontal %")).changed();
                            changed |= ui.add(egui::Slider::new(&mut image.y_pct, 0.0..=100.0)
                                .text("Vertical %")).changed();
                            changed |= ui.add(egui::Slider::new(&mut image.width_pct, 2.0..=100.0)
                                .text("Size %")).changed();
                            changed |= ui.add(egui::Slider::new(&mut image.rotation, -360.0..=360.0).text("Rotation (degrees)")).changed();
                            changed |= ui.add(egui::DragValue::new(&mut image.fade_ms).range(0.0..=3600000.0).prefix("Fade in/out ").suffix(" ms")).changed();
                            changed |= ui.add(egui::Slider::new(&mut image.blur, 0.0..=100.0).text("Blur")).changed();
                            changed |= ui.add(egui::Slider::new(&mut image.opacity, 0.0..=100.0)
                                .text("Opacity %")).changed();
                            ui.separator();
                            ui.label(RichText::new("Image keyframes (same FFmpeg preview/export)").strong());
                            let length=(image.end-image.start).max(0.1);
                            ui.horizontal(|ui| {
                                if ui.button("+ Key at playhead").clicked() {
                                    image.keyframes.push(model::ImageKeyframe {
                                        time:(self.playhead-image.start).clamp(0.0,length),
                                        x_pct:image.x_pct,y_pct:image.y_pct,width_pct:image.width_pct,
                                        opacity_pct:100.0,..Default::default()
                                    }); changed=true;
                                }
                                if ui.button("Fade in").clicked() {
                                    image.keyframes=vec![
                                        model::ImageKeyframe {time:0.0,opacity_pct:0.0,x_pct:image.x_pct,
                                            y_pct:image.y_pct,width_pct:image.width_pct,..Default::default()},
                                        model::ImageKeyframe {time:0.45_f64.min(length),x_pct:image.x_pct,
                                            y_pct:image.y_pct,width_pct:image.width_pct,..Default::default()}];
                                    changed=true;
                                }
                                if ui.button("Slow rise").clicked() {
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
                                    changed |= ui.add(egui::Slider::new(&mut key.x_pct,-100.0..=200.0)
                                        .text("X %")).changed();
                                    changed |= ui.add(egui::Slider::new(&mut key.y_pct,-100.0..=200.0)
                                        .text("Y %")).changed();
                                    changed |= ui.add(egui::Slider::new(&mut key.width_pct,1.0..=100.0)
                                        .text("Size %")).changed();
                                    changed |= ui.add(egui::Slider::new(&mut key.opacity_pct,0.0..=100.0)
                                        .text("Opacity %")).changed();
                                    changed |= ui.add(egui::DragValue::new(&mut key.rotation_offset).range(-3600.0..=3600.0).prefix("Rotation offset ").suffix("°")).changed();
                                    egui::ComboBox::from_id_salt(("image_ease",i,ki))
                                        .selected_text(&key.easing).show_ui(ui,|ui|{
                                            for value in ["linear","in","out","inout","hold"] {
                                                changed |= ui.selectable_value(&mut key.easing,value.into(),value).changed();
                                            }
                                        });
                                    if ui.button("Remove keyframe").clicked() {remove_key=Some(ki);}
                                });
                            }
                            if let Some(ki)=remove_key {image.keyframes.remove(ki);changed=true;}
                            if ui.button("Remove image").clicked() {
                                self.project.images.remove(i);
                                self.selected_image = None;
                                changed = true;
                            }
                        }
                    }
                }
                Inspector::Animate => {
                    ui.heading("Lyric animation presets");
                    ui.label(RichText::new("Each animation is authored in the same ASS caption render for preview and MP4.")
                        .small().color(GRAY));
                    ui.label(RichText::new("Custom keyframes: select a lyric in Media, then open Style → Keyframes. Selected-line keyframes override these global presets.")
                        .small().color(GRAY));
                    changed |= style_panel::animation_fields(ui, &mut self.project.style);
                }
                Inspector::Export => {
                    ui.heading("Export");
                    changed |= ui.text_edit_singleline(&mut self.project.name).changed();
                    changed |= ui.add(egui::Slider::new(&mut self.project.fps, 24.0..=240.0)
                        .text("Frames/sec")).changed();
                    ui.horizontal(|ui| {
                        if ui.button("720p").clicked() {
                            self.project.export_width = 1280;
                            self.project.export_height = 720;
                            changed = true;
                        }
                        if ui.button("1080p").clicked() {
                            self.project.export_width = 1920;
                            self.project.export_height = 1080;
                            changed = true;
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        for (label,w,h) in [("Portrait 9:16",1080,1920),("Square 1:1",1080,1080),("Portrait 4:5",1080,1350)] {
                            if ui.button(label).clicked() {self.project.export_width=w;self.project.export_height=h;changed=true;}
                        }
                    });
                    self.export_settings.controls(ui,self.project.duration());
                    ui.checkbox(&mut self.hardware_export, "NVIDIA hardware encoder (fallback to CPU)");
                    if ui.add_enabled(self.project.duration() > 0.0,
                        egui::Button::new("Export / Add to queue...")).clicked() { self.export(); }
                    ui.separator();
                    ui.label(RichText::new("Export queue").strong());
                    if let Some(request) = &self.export_running {
                        ui.label(format!("Rendering: {}",request.path.display()));
                        if let Some(cancel) = &self.export_cancel {
                            use std::sync::atomic::Ordering;
                            if ui.add_enabled(!cancel.load(Ordering::Acquire), egui::Button::new("Cancel export")).clicked() {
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
                            if ui.small_button("Remove").clicked() {remove=Some(index);}
                        });
                    }
                    if let Some(index) = remove { self.export_queue.remove(index); }
                    let mut retry = None;
                    for entry in &self.export_finished {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(format!("{} · {}",entry.outcome,entry.path.display()));
                            if let Some(request) = &entry.retry {
                                if ui.small_button("Retry").clicked() { retry = Some(request.clone()); }
                            }
                        });
                    }
                    if let Some(request) = retry {
                        self.export_queue.push_back(request);
                        self.start_next_export();
                    }
                    ui.label(RichText::new("Export quality is independent of Lite preview scaling.")
                        .small().color(GRAY));
                }
            }
            });
            if changed { self.queue_preview_refresh(ctx); }
        });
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
                    if ui.button("New project from video").clicked() { choice = Some(1); }
                    if ui.button("Add to current").clicked() { choice = Some(2); }
                    if ui.button("Cancel").clicked() { choice = Some(0); }
                });
            });
        if let Some(action) = choice {
            let files = std::mem::take(&mut self.dropped_videos);
            match action {
                1 => self.new_project_from_video(ctx, files),
                2 => self.import_video_paths(files),
                _ => {}
            }
        }
    }

    fn timeline(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("timeline").resizable(true)
            .default_height((ctx.content_rect().height()*0.383).clamp(175.0,330.0)).height_range(150.0..=(ctx.content_rect().height()*0.52).max(150.0)).show(ctx, |ui| {
            ui.set_min_height(ui.available_height());
            let total=self.project.duration();
            ui.horizontal(|ui| {
                ui.label(RichText::new("Timeline").strong());
                ui.label(RichText::new(format!("{}  /  {}", srt::timecode(self.playhead),srt::timecode(total))).monospace().color(PURPLE));
                if total==0.0 {ui.label(RichText::new("Add a video to start editing.").size(11.0).color(GRAY));}
                else {
                    let (clips,lines)=(self.project.clips.len(),self.project.lyrics.len());
                    ui.label(RichText::new(format!("{clips} clip{} · {lines} lyric line{}",if clips==1{""}else{"s"},if lines==1{""}else{"s"})).size(11.0).color(GRAY));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui|{
                    if ui.add_enabled(self.history.can_redo(),egui::Button::new("Redo")).clicked(){self.undo(ctx,true);}
                    if ui.add_enabled(self.history.can_undo(),egui::Button::new("Undo")).clicked(){self.undo(ctx,false);}
                });
            });
            ui.separator();
            let duration=total.max(0.1);
            let fraction=(self.playhead/duration).clamp(0.0,1.0);
            ui.horizontal_wrapped(|ui|{
                if ui.add_enabled(total>0.0,egui::Button::new("Split")).clicked() && self.project.split_at(self.playhead){self.modified(ctx);}
                ui.menu_button("Clip ⏷",|ui|{
                    if ui.button("Add video").clicked(){self.import_video();ui.close();}
                    if ui.button("Join next clip at playhead").clicked(){
                        let joined=self.project.clip_at(self.playhead).is_some_and(|(i,_)|self.project.join_next_clip(i));
                        if joined {self.selected_clip=self.project.clip_at(self.playhead).map(|(i,_)|i);self.modified(ctx);}
                        else {self.status="Place the playhead on the first half of a matching split pair.".into();}
                        ui.close();
                    }
                    if ui.button("Close video gaps").clicked(){
                        let gaps=self.project.video_gaps();
                        if !gaps.is_empty(){self.project.close_gaps(&gaps,false);self.playhead=self.playhead.min(self.project.duration());self.modified(ctx);}
                        else {self.status="No video gaps to close.".into();}
                        ui.close();
                    }
                });
                ui.menu_button("Audio ⏷",|ui|{
                    if ui.button("Add audio").clicked(){self.import_audio_tracks(ctx);ui.close();}
                    if ui.button("Audio mixer").clicked(){self.inspector=Inspector::Audio;self.show_inspector=true;ui.close();}
                });
                ui.menu_button("Layers ⏷",|ui|{
                    if ui.button("Add image").clicked(){self.import_images(ctx);ui.close();}
                    if ui.button("Overlays").clicked(){self.inspector=Inspector::Image;self.show_inspector=true;ui.close();}
                });
                ui.menu_button("Effects ⏷",|ui|{if ui.button("Video FX").clicked(){self.inspector=Inspector::VideoFx;self.show_inspector=true;ui.close();}});
                if ui.button("Tracks ⏷").clicked() {
                    #[cfg(windows)]
                    {
                        let settings=track_dialog::Settings::current(&self.project,self.video_lane_height);
                        if self.track_dialog.open(settings,self.import_generation).is_err(){self.tracks_open=true;}
                    }
                    #[cfg(not(windows))]
                    {self.tracks_open=true;}
                }
                ui.separator();
                // Reference order: Spacing slider, then Snap and Follow, then the zoom group.
                ui.add(egui::Slider::new(&mut self.video_lane_height,112.0..=280.0).step_by(4.0).text("Spacing").suffix(" px"))
                    .on_hover_text("Adjust the vertical space available for video clips");
                self.timeline_view.toggles(ui);
                ui.separator();
                self.timeline_view.controls(ui,fraction);
            });
            ui.separator();
            ui.horizontal(|ui|{ui.label(RichText::new("Overview").size(11.0));self.timeline_view.overview(ui,fraction,&self.project);});
            if total<=0.0 {
                ui.separator();ui.label(RichText::new("Time").size(11.0).color(GRAY));ui.separator();
                ui.add_space(25.0);
                ui.horizontal(|ui|{ui.label("Video");ui.add_space(44.0);
                    if ui.button("Add video").clicked(){self.import_video();}
                    ui.label(RichText::new("Start with a clip to place lyrics and audio.").size(11.0).color(GRAY));
                });
                return;
            }
            self.waves.update(ctx,&self.project);
            self.filmstrips.update(ctx,&self.project.clips);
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
            let extra_lyrics=row_ends.len().saturating_sub(1) as f32*22.0;
            let video_height=if self.project.clips.is_empty(){0.0}else{self.video_lane_height-28.0};
            let track_pitch=(self.video_lane_height-64.0)/7.0;
            egui::ScrollArea::vertical().id_salt("timeline_tracks").show(ui, |ui| {
            let (row_rect, _) = ui.allocate_exact_size(
                egui::vec2(ui.available_width(), 175.0 + extra_lyrics + video_height + self.project.audio_tracks.len() as f32 * 18.0), egui::Sense::click_and_drag());
            let mut visible=row_rect;
            visible.min.x+=82.0;
            let response=ui.interact(visible,ui.id().with("timeline_scrub"),egui::Sense::click_and_drag());
            let labels=ui.painter_at(row_rect);
            let column = egui::Rect::from_min_max(row_rect.min, egui::pos2(visible.left(), row_rect.bottom()));
            labels.rect_filled(column, 0, PANEL);
            labels.vline(column.left(), column.y_range(), egui::Stroke::new(2.0, PURPLE.gamma_multiply(0.62)));
            labels.vline(column.right(), column.y_range(), egui::Stroke::new(1.0, Color32::from_gray(43)));
            labels.hline(column.x_range(), column.top() + 18.0, egui::Stroke::new(1.0, Color32::from_gray(43)));
            let label=|y:f32,text:&str| labels.text(egui::pos2(row_rect.left()+4.0,row_rect.top()+y),egui::Align2::LEFT_CENTER,text,egui::FontId::proportional(10.0),GRAY);
            label(7.0,"Time");
            label(28.0+video_height*0.5,if !self.project.show_video {"Video (hidden)"} else if self.project.mute_video {"Video (muted)"} else {"Video"});
            for i in 0..self.project.audio_tracks.len(){let suffix=if !self.project.show_audio {" (hidden)"} else if self.project.mute_audio {" (muted)"} else {""};label(52.0+video_height+i as f32*18.0,&format!("Audio {}{suffix}",i+1));}
            let lower=video_height+self.project.audio_tracks.len() as f32*18.0;
            if self.project.song.is_some(){label(54.0+lower,if !self.project.show_audio {"Music (hidden)"} else if self.project.mute_audio {"Music (muted)"} else {"Music"});}
            label(75.0+lower,if self.project.show_lyrics {"Lyrics"} else {"Lyrics (hidden)"});
            for (y,name) in [(96.0,if self.project.show_images {"Overlays"} else {"Images (hidden)"}),(118.0,"Cinema"),(140.0,"Slow motion"),(158.0,if self.project.show_adjustments {"Adjustments"} else {"Adjust (hidden)"})] {
                label(y+lower+extra_lyrics,name);
            }
            let rect = self.timeline_view.canvas(ui,visible,fraction,self.playing);
            let painter = ui.painter_at(visible);
            painter.rect_filled(visible, 4.0, Color32::from_rgb(12, 12, 18));
            let grid = viewport::ruler(ui,rect,visible,duration);
            let mut bars = Vec::new();
            let row_y = rect.min.y+14.0;

            let mut close_gap=None;
            for (index,(a,b)) in self.project.video_gaps().into_iter().enumerate(){
                let x=|t:f64|rect.left()+rect.width()*(t/duration) as f32;
                let gap=egui::Rect::from_min_max(egui::pos2(x(a),row_y+4.0),egui::pos2(x(b),row_y+4.0+self.video_lane_height-8.0)).intersect(visible);
                if !gap.is_positive(){continue;}
                painter.rect_filled(gap,4,Color32::from_gray(30));
                if gap.width()>56.0 {painter.text(gap.center(),egui::Align2::CENTER_CENTER,format!("Gap · {:.1}s",b-a),egui::FontId::proportional(11.0),GRAY);}
                let hit=ui.interact(gap,ui.id().with(("gap",index)),egui::Sense::click());
                if hit.double_clicked(){close_gap=Some(((a,b),ui.input(|i|i.modifiers.shift)));}
                else if hit.clicked(){if let Some(pos)=hit.interact_pointer_pos(){self.seek(ctx,((pos.x-rect.left())/rect.width()) as f64*duration);}}
                hit.on_hover_text("Double-click to close this gap. Hold Shift to move later audio, lyrics, images and slow motion too.");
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
                    egui::pos2(x1.max(x0+1.0), row_y+56.0));
                bars.push((bar_edit::Item::Clip(i),r));
                painter.rect_filled(r, 3.0, if self.selected_clip == Some(i) { PURPLE }
                    else { Color32::from_rgb(70, 58, 101) });
                let clip_painter=painter.with_clip_rect(r.intersect(painter.clip_rect()));
                self.filmstrips.paint(&clip_painter,clip,r.shrink(1.0));
                self.waves.paint(&clip_painter,&clip.path,r,clip.source_start,clip.source_end,played);
                clip_painter.rect_filled(egui::Rect::from_min_max(egui::pos2(r.left(),r.bottom()-16.0),r.max),2,Color32::from_black_alpha(185));
                clip_painter.rect_stroke(r,3,(if self.selected_clip==Some(i){2.0}else{1.0},PURPLE),egui::StrokeKind::Inside);
                for x in [r.left()+3.0,r.right()-3.0] {clip_painter.vline(x,r.center().y-5.0..=r.center().y+5.0,(2.0,Color32::WHITE));}
                clip_painter.text(egui::pos2(r.left()+5.0,r.bottom()-14.0), egui::Align2::LEFT_TOP,
                    format!("{} · {:.2}x",clip.name,clip.effective_speed()),
                    egui::FontId::proportional(10.0), Color32::WHITE);
            }
            let row_y = row_y + video_height;
            let audio_offset=self.project.audio_tracks.len() as f32 * 18.0;
            for (i,track) in self.project.audio_tracks.iter().enumerate() {
                if let Some((a,b))=track.range(duration) {
                    let x0=rect.left()+rect.width()*(a/duration) as f32;
                    let x1=rect.left()+rect.width()*(b/duration) as f32;
                    let yy=row_y+30.0+i as f32*18.0;
                    let r=egui::Rect::from_min_max(egui::pos2(x0,yy),
                        egui::pos2(x1.max(x0+1.0),yy+16.0));
                    painter.rect_filled(r,2.0,if self.selected_audio==Some(i) {
                        Color32::from_rgb(65,132,99) } else {Color32::from_rgb(39,92,72)});
                    self.waves.paint(&painter,&track.path,r,track.source_start,track.source_start+b-a,((self.playhead-a)/(b-a)).clamp(0.0,1.0));
                    painter.text(r.left_top()+egui::vec2(3.0,2.0),egui::Align2::LEFT_TOP,
                        format!("A{} {}",i+1,track.name),egui::FontId::proportional(9.0),Color32::WHITE);
                }
            }
            if self.project.song.is_some() {
                let r = egui::Rect::from_min_max(egui::pos2(rect.left(),row_y+30.0+audio_offset),
                    egui::pos2(rect.right(),row_y+49.0+audio_offset));
                painter.rect_filled(r, 2.0, Color32::from_rgb(63,75,66));
                painter.text(r.left_top()+egui::vec2(4.0,2.0), egui::Align2::LEFT_TOP,
                    "MUSIC", egui::FontId::proportional(10.0), Color32::WHITE);
            }
            for (index,line) in self.project.lyrics.iter().enumerate() {
                let row_y=row_y+lyric_rows[index] as f32*22.0;
                let x0 = rect.left() + rect.width() * (line.start / duration) as f32;
                let x1 = rect.left() + rect.width() * (line.end / duration) as f32;
                let r = egui::Rect::from_min_max(egui::pos2(x0,row_y+audio_offset+53.0),
                    egui::pos2(x1.max(x0+1.0), row_y+audio_offset+72.0));
                bars.push((bar_edit::Item::Lyric(index),r));
                painter.rect_filled(r, 2.0, if self.lyric_selection.contains(index) {
                    Color32::from_rgb(165,133,235) } else { Color32::from_rgb(88,74,125) });
                for key in &line.keyframes {
                    let time = line.start + key.time;
                    if time < line.start || time > line.end { continue; }
                    let x = rect.left() + rect.width() * (time / duration) as f32;
                    painter.line_segment([egui::pos2(x,row_y+audio_offset+54.0),egui::pos2(x,row_y+audio_offset+70.0)],
                        egui::Stroke::new(2.0_f32,Color32::WHITE));
                }
            }
            let audio_y=row_y+30.0;
            let row_y=row_y+extra_lyrics;
            for (index,image) in self.project.images.iter().enumerate() {
                if let Some((start,end)) = self.project.image_range(image) {
                    let x0 = rect.left() + rect.width() * (start / duration) as f32;
                    let x1 = rect.left() + rect.width() * (end / duration) as f32;
                    let r = egui::Rect::from_min_max(egui::pos2(x0,row_y+audio_offset+75.0),
                        egui::pos2(x1.max(x0+1.0),row_y+audio_offset+92.0));
                    bars.push((bar_edit::Item::Image(index),r));
                    painter.rect_filled(r,2.0,if self.selected_image==Some(index) {
                        Color32::from_rgb(119,120,178) } else {Color32::from_rgb(69,70,96)});
                    for key in &image.keyframes {
                        let keytime=image.start+key.time;
                        if keytime<start || keytime>end {continue;}
                        let keyx=rect.left()+rect.width()*(keytime/duration) as f32;
                        painter.line_segment([egui::pos2(keyx,row_y+audio_offset+76.0),
                            egui::pos2(keyx,row_y+audio_offset+91.0)],
                            egui::Stroke::new(1.6_f32,Color32::WHITE));
                    }
                    painter.text(r.left_top()+egui::vec2(4.0,2.0), egui::Align2::LEFT_TOP,
                        format!("IMG: {}",image.name),egui::FontId::proportional(9.0),Color32::WHITE);
                }
            }
            if let Some((start,end)) = self.project.bar_range() {
                let x0 = rect.left() + rect.width() * (start / duration) as f32;
                let x1 = rect.left() + rect.width() * (end / duration) as f32;
                let r = egui::Rect::from_min_max(egui::pos2(x0,row_y+audio_offset+96.0),
                    egui::pos2(x1.max(x0+1.0),row_y+audio_offset+112.0));
                painter.rect_filled(r,2.0,Color32::from_rgb(119,82,153));
                painter.text(r.left_top()+egui::vec2(3.0,1.0),egui::Align2::LEFT_TOP,
                    "Cinematic bars",egui::FontId::proportional(9.0),Color32::WHITE);
            }
            for (index,range) in self.project.slows.iter().enumerate() {
                let x0 = rect.left() + rect.width() * (range.start / duration).clamp(0.0,1.0) as f32;
                let x1 = rect.left() + rect.width() * (range.end / duration).clamp(0.0,1.0) as f32;
                if x1 <= x0 { continue; }
                let y = row_y + audio_offset + 116.0;
                let bar = egui::Rect::from_min_max(egui::pos2(x0,y),egui::pos2(x1,y+16.0));
                bars.push((bar_edit::Item::Slow(index),bar));
                painter.rect_filled(bar,2.0,Color32::from_rgb(58,95,139));
                painter.text(bar.left_center(),egui::Align2::LEFT_CENTER,format!("Slow {:.2}×",range.speed),
                    egui::FontId::proportional(10.0),Color32::WHITE);
            }
            for (i,layer) in self.project.adjustments.iter().enumerate() {
                let y=row_y+audio_offset+136.0;
                let x=|t:f64|rect.left()+rect.width()*(t/duration) as f32;
                let bar=egui::Rect::from_min_max(egui::pos2(x(layer.start),y),egui::pos2(x(layer.end),y+16.0));
                bars.push((bar_edit::Item::Adjustment(i),bar));
                painter.rect_filled(bar,2.0,Color32::from_rgb(98,85,57));
                painter.text(bar.left_center(),egui::Align2::LEFT_CENTER,"Adjustment",egui::FontId::proportional(10.0),Color32::WHITE);
            }
            for (item,bar) in bars {
                use bar_edit::Item;
                let key=match item { Item::Clip(i)=>("clip",i),Item::Lyric(i)=>("lyric",i),Item::Image(i)=>("image",i),Item::Slow(i)=>("slow",i),Item::Adjustment(i)=>("adjustment",i) };
                let media_end=if let Item::Clip(i)=item {
                    self.filmstrips.duration(&self.project.clips[i].path).unwrap_or_else(||self.project.clips.iter().filter(|c|c.path==self.project.clips[i].path).map(|c|c.source_end).fold(0.0,f64::max))
                } else {0.0};
                let (clicked,edit)=bar_edit::interact(ui,ui.id().with(key),bar,visible,item,&self.project,
                    rect.width() as f64/duration,self.timeline_view.snap,grid,self.playhead,media_end,track_pitch);
                if clicked {
                    self.show_inspector=true;
                    match item { Item::Clip(i)=>{self.selected_clip=Some(i);self.inspector=Inspector::Media;},
                    Item::Lyric(i)=>{self.pick_lyric(ctx,i);self.lyric_filter=0;self.inspector=Inspector::Lyrics;self.seek(ctx,self.project.lyrics[i].start);},
                    Item::Image(i)=>{self.selected_image=Some(i);self.inspector=Inspector::Image;}, _=>self.inspector=Inspector::VideoFx}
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
            let x = rect.left() + rect.width() * (self.playhead / duration) as f32;
            painter.line_segment([egui::pos2(x,rect.top()),egui::pos2(x,rect.bottom())],
                egui::Stroke::new(2.0_f32, Color32::WHITE));
            if (response.clicked() || response.dragged()) && self.project.duration() > 0.0 {
                if let Some(pos) = response.interact_pointer_pos() {
                    let time = ((pos.x-rect.left())/rect.width()).clamp(0.0,1.0) as f64 * duration;
                    if response.clicked() && pos.y >= audio_y && pos.y < audio_y+audio_offset {
                        let idx=((pos.y-audio_y)/18.0).floor() as usize;
                        if self.project.audio_tracks.get(idx).and_then(|track|track.range(duration))
                            .map(|(a,b)|time>=a && time<=b).unwrap_or(false) {
                            self.selected_audio=Some(idx); self.inspector=Inspector::Audio;
                        }
                    }
                    if (time-self.playhead).abs() > 0.02 {
                        if response.dragged() {
                            self.scrub(ctx, time);
                        } else {
                            self.seek(ctx,time);
                        }
                    }
                }
            }
            });
        });
    }
}

impl eframe::App for NativeEditor {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // A minimized window has no surface to present to. Painting into it on every video frame
        // makes Windows flash the taskbar thumbnail and the restore animation. Pause playback and
        // idle until the window returns; an export in progress keeps being serviced.
        if ctx.input(|i| i.viewport().minimized).unwrap_or(false)
            && self.export_events.is_none() && self.export_running.is_none() {
            if self.wants_playback() { self.pause(); }
            ctx.request_repaint_after(Duration::from_millis(500));
            return;
        }
        #[cfg(windows)]
        match self.track_dialog.poll() {
            Ok(Some(settings)) if self.import_generation==self.track_dialog.generation &&
                self.track_dialog.original.as_ref()==Some(&track_dialog::Settings::current(&self.project,self.video_lane_height)) => {
                if settings.apply(&mut self.project,&mut self.video_lane_height) {self.modified(ctx);}
            }
            Ok(Some(_)) => self.status="The project changed while Tracks was open. Reopen Tracks to edit it.".into(),
            Ok(None) => {}
            Err(_) => {self.tracks_open=true;}
        }
        if self.tracks_open {
            let mut open=true;
            egui::Window::new("Tracks").open(&mut open).resizable(false).show(ctx, |ui| {
                    let mut changed = false;
                    egui::Grid::new("timeline_track_settings").show(ui, |ui| {
                        ui.label("Track"); ui.label("Show"); ui.label("Mute"); ui.end_row();
                        let p = &mut self.project;
                        for (name, shown, mute) in [
                            ("Video", &mut p.show_video, Some(&mut p.mute_video)),
                            ("Audio", &mut p.show_audio, Some(&mut p.mute_audio)),
                            ("Lyrics", &mut p.show_lyrics, None),
                            ("Images", &mut p.show_images, None),
                            ("Adjustments", &mut p.show_adjustments, None),
                        ] {
                            ui.label(name);
                            changed |= ui.checkbox(shown, "").on_hover_text(format!("Show {name}")).changed();
                            if let Some(muted) = mute {
                                changed |= ui.checkbox(muted, "").on_hover_text(format!("Mute {name}")).changed();
                            }
                            ui.end_row();
                        }
                    });
                    changed |= ui.checkbox(&mut self.project.lock_lyrics,"Lock lyrics").changed();
                    if changed { self.modified(ctx); }
                    ui.separator();
                    ui.add(egui::Slider::new(&mut self.video_lane_height,112.0..=280.0).text("Video lane height"));
            });
            self.tracks_open=open;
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
        if !self.show_actions && ctx.input(|i| i.modifiers.alt && !i.modifiers.command && i.key_pressed(egui::Key::P)) { self.focus_preview = !self.focus_preview; }
        if self.quick_lyric.is_some() && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.quick_lyric = None;
        }
        if !self.show_keys && !self.show_actions && !ctx.wants_keyboard_input() && ctx.input(|i| i.key_pressed(egui::Key::Escape)) { self.focus_preview = false; }
        if self.inspector == Inspector::Lyrics && self.show_inspector && !self.show_keys && !self.show_actions && !ctx.wants_keyboard_input() {
            if ctx.input_mut(|input|input.consume_key(egui::Modifiers::COMMAND,egui::Key::A)) {
                self.lyric_selection.all(self.project.lyrics.len());
            }
            if ctx.input(|input|input.key_pressed(egui::Key::Escape)) {self.lyric_selection.clear();}
            if !self.project.lock_lyrics && self.lyric_selection.len()>0 && ctx.input_mut(|input|input.consume_key(egui::Modifiers::NONE,egui::Key::Delete)) {
                self.lyric_selection.delete(&mut self.project.lyrics);
                self.modified(ctx);
            }
        }
        self.update_playhead();
        // Do not hijack Space or arrow keys while a lyric field is being typed.
        if !self.show_keys && !self.show_actions && !ctx.wants_keyboard_input() && ctx.input(|i| !i.modifiers.command && !i.modifiers.alt) {
            let step = if ctx.input(|i| i.modifiers.shift) { 1.0 } else { 0.1 };
            if ctx.input(|i| i.key_pressed(egui::Key::S)) && self.project.split_at(self.playhead) { self.modified(ctx); }
            if ctx.input(|i| i.key_pressed(egui::Key::Space)) {
                if self.wants_playback() { self.pause(); self.request_frame(ctx); }
                else { self.start_playback(ctx); }
            }
            if ctx.input(|i| i.key_pressed(egui::Key::ArrowLeft)) {
                self.pause(); self.seek(ctx, self.playhead - step);
            }
            if ctx.input(|i| i.key_pressed(egui::Key::ArrowRight)) {
                self.pause(); self.seek(ctx, self.playhead + step);
            }
            if ctx.input(|i| i.key_pressed(egui::Key::Home)) { self.seek(ctx, 0.0); }
            if ctx.input(|i| i.key_pressed(egui::Key::End)) {
                self.seek(ctx, self.project.duration());
            }
        }
        self.events(ctx);
        self.handle_drop(ctx);
        if let Err(e) = self.history.sync(false) { self.status = format!("Autosave failed: {e}"); }
        let shortcut = |key| ctx.input(|i| i.modifiers.command && i.key_pressed(key));
        if shortcut(egui::Key::S) { self.save_project(); }
        if shortcut(egui::Key::K) { self.action_query.clear(); self.action_index=0; self.show_actions = !self.show_actions; }
        if !ctx.wants_keyboard_input() && shortcut(egui::Key::Z) { self.undo(ctx,ctx.input(|i| i.modifiers.shift)); }
        if !ctx.wants_keyboard_input() && shortcut(egui::Key::Y) { self.undo(ctx,true); }
        if !self.show_actions && !ctx.wants_keyboard_input() && ctx.input(|i|i.events.iter().any(|e| matches!(e,egui::Event::Text(t) if t=="?"))) {self.show_keys=!self.show_keys;}
        if self.show_actions { self.command_menu(ctx); }
        if self.show_keys { self.shortcuts_window(ctx); }
        if let Some(path)=self.library.show(ctx, self.wants_playback()) {self.import_video_paths(vec![path]);}
        self.top_bar(ctx);
        if !self.focus_preview {
            self.workspace_rail(ctx);
            self.timeline(ctx);
            if self.show_inspector { self.inspector_panel(ctx); }
        }
        egui::CentralPanel::default().frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin::symmetric(16,10))).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y=0.0;
                    workspace_ui::eyebrow(ui,"CANVAS");
                    ui.heading("Preview");
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui| {
                    let label=if self.focus_preview {"Exit focus"} else {"Focus"};
                    if ui.button(label).on_hover_text("Alt+P").clicked(){self.focus_preview=!self.focus_preview;}
                    let fps=if self.playing && self.frame_times.len()>1 {
                        let elapsed=self.frame_times.back().unwrap().duration_since(*self.frame_times.front().unwrap()).as_secs_f64();
                        format!("{:.0} fps",(self.frame_times.len()-1) as f64/elapsed.max(0.001))
                    } else { "— fps".into() };
                    // Reference `.previewbadge`: a rounded pill holding the green dot, "Live" and the frame rate.
                    egui::Frame::new().fill(Color32::from_rgb(17,21,28)).stroke((1.0,Color32::from_rgb(37,43,55))).corner_radius(99)
                        .inner_margin(egui::Margin::symmetric(8,3)).show(ui,|ui|{
                            ui.horizontal(|ui|{
                                let (dot,_)=ui.allocate_exact_size(egui::vec2(7.0,7.0),egui::Sense::hover());
                                ui.painter().circle_filled(dot.center(),3.0,Color32::from_rgb(94,222,154));
                                ui.label(RichText::new(format!("Live  {fps}")).size(10.0).color(Color32::from_rgb(160,168,182)));
                            });
                        });
                });
            });
            ui.separator();
            ui.add_space(10.0);
            let width=ui.available_width();
            let height=(ui.available_height()-69.0).max(55.0);
            let (row,_)=ui.allocate_exact_size(egui::vec2(width,height),egui::Sense::hover());
            let rails=width>350.0;
            let side=if rails {35.0} else {0.0};
            let stage=row.shrink2(egui::vec2(side,0.0));
            ui.painter().rect_filled(stage,10,Color32::from_gray(6));
            ui.painter().rect_stroke(stage,10,(1.0,Color32::from_gray(45)),egui::StrokeKind::Inside);
            let aspect=self.frame.as_ref().map(|t|t.aspect_ratio()).unwrap_or(16.0/9.0);
            let fit_width=(stage.width()-8.0).min((stage.height()-8.0)*aspect).max(1.0)*self.preview_scale;
            let screen=egui::Rect::from_center_size(stage.center(),egui::vec2(fit_width,fit_width/aspect));
            ui.painter().rect_filled(screen,8,Color32::BLACK);
            if let Some(texture)=&self.frame {
                ui.painter().image(texture.id(),screen,egui::Rect::from_min_max(egui::Pos2::ZERO,egui::pos2(1.0,1.0)),Color32::WHITE);
                self.caption_canvas(ui, screen);
            } else if self.project.duration() > 0.0 {
                ui.painter().text(screen.center(), egui::Align2::CENTER_CENTER, "Video preview", egui::FontId::proportional(14.0), Color32::GRAY);
            } else {
                self.swarm.paint(ui,screen);
                let open=ui.interact(screen,ui.id().with("empty_preview"),egui::Sense::click());
                if open.clicked() {self.import_video();}
            }
            ui.painter().rect_stroke(screen,8,(1.0,Color32::from_gray(41)),egui::StrokeKind::Inside);
            if rails {
                let mut volume=self.audio.volume();
                for (index,value,label,min) in [(0,&mut volume,"Preview volume",0.0),(1,&mut self.preview_scale,"Preview size",0.4)] {
                    let x=if index==0 {row.left()} else {row.right()-28.0};
                    let rail=egui::Rect::from_min_size(egui::pos2(x,row.top()),egui::vec2(28.0,height));
                    ui.painter().rect_filled(rail,8,Color32::from_rgb(24,22,28));
                    let icon=if index==0 {if self.audio.muted() {"×"} else {"♪"}} else {"↗"};
                    if ui.put(egui::Rect::from_center_size(egui::pos2(rail.center().x,rail.top()+15.0),egui::vec2(24.0,22.0)),egui::Button::new(icon).frame(false)).on_hover_text(if index==0 {"Mute / unmute"} else {"Reset preview size"}).clicked(){
                        if index==0 {self.audio.set_muted(!self.audio.muted());} else {*value=1.0;}
                    }
                    let slider=egui::Rect::from_min_max(rail.min+egui::vec2(4.0,32.0),rail.max-egui::vec2(4.0,8.0));
                    if slider.height()>12.0 {
                        ui.scope(|ui| {ui.spacing_mut().slider_width=slider.height();
                            ui.visuals_mut().slider_trailing_fill=true;ui.visuals_mut().selection.bg_fill=Color32::from_rgb(108,79,171);
                            ui.put(slider,egui::Slider::new(value,min..=1.0).vertical().show_value(false)).on_hover_text(label);
                        });
                    }
                }
                if volume!=self.audio.volume(){self.audio.set_volume(volume);}
            }
            egui::Frame::new().fill(PANEL).corner_radius(8).inner_margin(6).show(ui,|ui| {
                ui.horizontal(|ui| {
                    let active=self.wants_playback();
                    let duration=self.project.duration();
                    let play_button = workspace_ui::primary(if active {"Pause"} else {"Play"})
                        .min_size(egui::vec2(74.0, 30.0));
                    if ui.add_enabled(duration>0.0,play_button).clicked(){
                        if active {self.pause();self.request_frame(ctx);} else {self.start_playback(ctx);}
                    }
                    let wide = width >= 650.0;
                    let control_width = if wide { 485.0 } else if width > 410.0 { 340.0 } else { 255.0 };
                    ui.spacing_mut().slider_width=(width-control_width).clamp(32.0,540.0);
                    let mut position=self.playhead;
                    let seek=ui.add_enabled(duration>0.0,egui::Slider::new(&mut position,0.0..=duration.max(0.001))
                        .clamping(egui::SliderClamping::Edits).show_value(false));
                    if seek.dragged() && seek.changed(){self.scrub(ctx,position);}
                    else if seek.changed(){self.seek(ctx,position);}
                    let stamp=|v:f64|format!("{}:{:02}",v as u64/60,v as u64%60);
                    ui.label(RichText::new(format!("{} / {}",stamp(self.playhead),stamp(duration))).size(11.0));
                    if wide {
                        if ui.button("?").on_hover_text("Keyboard shortcuts").clicked() { self.show_keys = true; }
                    }
                    let reset_position = |editor: &mut Self, ui: &mut egui::Ui| {
                        let clicked = ui.add_enabled(!editor.project.lock_lyrics, egui::Button::new("Reset position"))
                            .on_hover_text("Restore the default anchor for captions")
                            .clicked();
                        if clicked && editor.project.reset_text_positions() {
                            editor.modified(ctx);
                        }
                        clicked
                    };
                    if wide { reset_position(self, ui); }
                    ui.menu_button("Transport",|ui|{
                        if ui.button("Start").clicked(){self.seek(ctx,0.0);ui.close();}
                        if !wide && reset_position(self, ui) { ui.close(); }
                        for (label,step) in [("Previous frame",-1.0),("Next frame",1.0)]{
                            if ui.button(label).clicked(){self.pause();self.seek(ctx,self.playhead+step/self.project.fps.max(1.0));ui.close();}
                        }
                        if ui.button("Mute / unmute").clicked(){self.audio.set_muted(!self.audio.muted());ui.close();}
                    });
                    if width>410.0 && ui.button("Fullscreen").clicked(){self.fullscreen=!self.fullscreen;ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fullscreen));}
                });
            });
            let message = if self.pending_play { "Preparing preview audio…" }
                else if self.awaiting_first_frame || self.awaiting_still { "Updating preview…" }
                else { &self.status };
            if message != "Ready. Add a video to begin." {
                ui.add(egui::Label::new(RichText::new(message).size(11.0).color(GRAY))
                    .truncate()).on_hover_text(message);
            }
        });
        self.quick_lyric_editor(ctx);
        self.flush_preview_refresh(ctx);
        if self.playing {
            ctx.request_repaint_after(Duration::from_millis(33));
        } else if self.export_events.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        } else {
            ctx.request_repaint_after(Duration::from_millis(300));
        }
    }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_icon(eframe::icon_data::from_png_bytes(include_bytes!("../assets/sl-envy.png")).expect("bundled icon"))
            .with_title("Sl-Envy — Native Rust Alpha 0.8.3")
            .with_inner_size(egui::vec2(1360.0, 850.0))
            .with_min_inner_size(egui::vec2(850.0, 550.0)),
        ..Default::default()
    };
    eframe::run_native("Sl-Envy", options,
        Box::new(|cc| Ok(Box::new(NativeEditor::new(cc)))))
}

#[cfg(test)]
mod render_media;
