//! User preferences: one JSON file in the app data folder, edited in the
//! Preferences window (Edit > Preferences, Ctrl+,) and applied on start-up.

use eframe::egui::{self, Color32, RichText};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const ACCENTS: [(&str, Color32); 6] = [
    ("Wine", Color32::from_rgb(110, 38, 61)),
    ("Electric blue", Color32::from_rgb(54, 124, 255)),
    ("Jade", Color32::from_rgb(61, 220, 151)),
    ("Amber", Color32::from_rgb(245, 166, 35)),
    ("Coral", Color32::from_rgb(255, 112, 102)),
    ("Violet", Color32::from_rgb(168, 130, 255)),
];

const START_PAGES: [&str; 6] = ["Media", "Edit", "Audio", "Lyrics", "Look", "Deliver"];
const MODELS: [(&str, &str); 5] = [("Automatic", ""), ("Tiny", "tiny"), ("Base", "base"), ("Small", "small"),
    ("Large v3 Turbo", "large-v3-turbo")];
const CAPTION_MODES: [(&str, &str); 3] = [("Impact", "impact"), ("Word", "word"), ("Line", "line")];

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(default)]
pub struct Prefs {
    // Interface
    pub ui_scale: f32,
    pub accent: usize,
    pub reduce_motion: bool,
    pub ambient_motion: bool,
    pub start_page: usize,
    pub show_media_pool: bool,
    // Playback
    pub lite_preview: bool,
    pub start_muted: bool,
    // Timeline
    pub video_lane_height: f32,
    pub audio_lane_height: f32,
    pub seek_step: f64,
    // Saving
    pub autosave_seconds: u64,
    // Lyrics
    pub whisper_model: String,
    pub language: String,
    pub caption_mode: String,
    pub lead_in: f64,
    pub word_alignment: bool,
    // Export
    pub hardware_export: bool,
    // AI assistant: 0 built-in, 1 own model file, 2 own server
    pub ai_provider: u8,
    pub ai_model_path: String,
    pub ai_url: String,
    pub ai_model: String,
    pub ai_key: String,
    pub ai_assistant_dir: String,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            ui_scale: 1.0, accent: 0, reduce_motion: false, ambient_motion: true, start_page: 1,
            show_media_pool: true, lite_preview: false, start_muted: false,
            video_lane_height: 176.0, audio_lane_height: 48.0, seek_step: 0.1,
            autosave_seconds: 60,
            whisper_model: String::new(), language: "auto".into(), caption_mode: "impact".into(),
            lead_in: 0.08, word_alignment: true, hardware_export: true,
            ai_provider: 0, ai_model_path: String::new(), ai_url: "http://localhost:11434/v1".into(),
            ai_model: String::new(), ai_key: String::new(), ai_assistant_dir: String::new(),
        }
    }
}

impl Prefs {
    fn path() -> PathBuf { crate::storage::data_dir().join("preferences.json") }

    pub fn load() -> Self {
        std::fs::read(Self::path()).ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::path();
        if let Some(dir) = path.parent() { std::fs::create_dir_all(dir).map_err(|e| e.to_string())?; }
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        crate::storage::write_atomic(&path, &bytes)
    }

    pub fn accent_color(&self) -> Color32 { ACCENTS.get(self.accent).map_or(ACCENTS[0].1, |(_, c)| *c) }

    pub fn ai_backend(&self) -> crate::assistant::AiBackend {
        crate::assistant::AiBackend { kind: self.ai_provider.min(2), model_path: self.ai_model_path.clone(),
            url: self.ai_url.clone(), model: self.ai_model.clone(), key: self.ai_key.clone() }
    }

    pub fn speech_options(&self) -> crate::transcribe::SpeechOptions {
        crate::transcribe::SpeechOptions {
            model: (!self.whisper_model.is_empty()).then(|| self.whisper_model.clone()),
            language: Some(self.language.trim().to_lowercase())
                .filter(|l| l == "auto" || ((2..=3).contains(&l.len()) && l.bytes().all(|b| b.is_ascii_lowercase()))),
            mode: Some(self.caption_mode.clone()),
            lead: Some(self.lead_in.clamp(0.0, 0.5)),
            align: Some(self.word_alignment),
        }
    }
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Section { #[default] Interface, Playback, Timeline, Lyrics, Ai, Export }

#[derive(Default)]
pub struct PrefsWindow {
    pub open: bool,
    section: Section,
}

impl PrefsWindow {
    /// Opens the window on the section with this name (as listed in the window).
    pub fn open_at(&mut self, section: &str) {
        self.open = true;
        self.section = match section {
            "Playback" => Section::Playback, "Timeline" => Section::Timeline, "Lyrics" => Section::Lyrics,
            "AI assistant" => Section::Ai, "Saving & export" => Section::Export, _ => Section::Interface,
        };
    }

    /// Shows the window. Returns true when a preference changed this frame.
    pub fn show(&mut self, ctx: &egui::Context, prefs: &mut Prefs) -> bool {
        if !self.open { return false; }
        let before = prefs.clone();
        let mut open = self.open;
        egui::Window::new("Preferences").id(egui::Id::new("preferences_window"))
            .open(&mut open).collapsible(false).resizable(false).fixed_size(egui::vec2(580.0, 340.0))
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(130.0);
                        for (section, label) in [(Section::Interface, "Interface"), (Section::Playback, "Playback"),
                            (Section::Timeline, "Timeline"), (Section::Lyrics, "Lyrics"), (Section::Ai, "AI assistant"), (Section::Export, "Saving & export")] {
                            if ui.add_sized([130.0, 26.0], egui::Button::selectable(self.section == section, label)).clicked() {
                                self.section = section;
                            }
                        }
                    });
                    ui.add_space(14.0);
                    ui.vertical(|ui| {
                        ui.set_width(390.0);
                        ui.set_min_height(290.0);
                        egui::Grid::new("prefs_grid").num_columns(2).spacing([18.0, 10.0]).show(ui, |ui| {
                            self.section_ui(ui, prefs);
                        });
                    });
                });
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button("Restore defaults").clicked() { *prefs = Prefs::default(); }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new("Changes apply immediately and are saved automatically.")
                            .size(11.0).color(crate::TEXT_DIM));
                    });
                });
            });
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) { open = false; }
        self.open = open;
        let changed = *prefs != before;
        if changed { let _ = prefs.save(); }
        changed
    }

    fn section_ui(&mut self, ui: &mut egui::Ui, p: &mut Prefs) {
        let row = |ui: &mut egui::Ui, label: &str| {
            let rect = ui.label(RichText::new(label).color(crate::TEXT_DIM)).rect;
            crate::workspace_ui::spotlight(ui, label, rect.expand2(egui::vec2(0.0, 2.0)));
        };
        match self.section {
            Section::Interface => {
                row(ui, "Interface scale");
                ui.add(egui::Slider::new(&mut p.ui_scale, 0.8..=1.5).step_by(0.05).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)));
                ui.end_row();
                row(ui, "Accent colour");
                ui.horizontal(|ui| {
                    for (index, (name, color)) in ACCENTS.iter().enumerate() {
                        let (rect, response) = ui.allocate_exact_size(egui::vec2(24.0, 24.0), egui::Sense::click());
                        ui.painter().circle_filled(rect.center(), 9.0, *color);
                        if p.accent == index { ui.painter().circle_stroke(rect.center(), 11.5, (1.5, Color32::WHITE)); }
                        if response.on_hover_text(*name).clicked() { p.accent = index; }
                    }
                });
                ui.end_row();
                row(ui, "Open on page");
                egui::ComboBox::from_id_salt("pref_start_page").selected_text(START_PAGES[p.start_page.min(5)])
                    .show_ui(ui, |ui| for (i, name) in START_PAGES.iter().enumerate() { ui.selectable_value(&mut p.start_page, i, *name); });
                ui.end_row();
                row(ui, "Media pool");
                ui.checkbox(&mut p.show_media_pool, "Show on the Edit page");
                ui.end_row();
                row(ui, "Motion");
                ui.vertical(|ui| {
                    ui.checkbox(&mut p.reduce_motion, "Reduce interface motion");
                    ui.checkbox(&mut p.ambient_motion, "Ambient background animation");
                });
                ui.end_row();
            }
            Section::Playback => {
                row(ui, "Preview quality");
                ui.checkbox(&mut p.lite_preview, "Lite preview (faster on slow PCs)");
                ui.end_row();
                row(ui, "Preview audio");
                ui.checkbox(&mut p.start_muted, "Start with preview audio muted");
                ui.end_row();
                row(ui, "Arrow-key step");
                egui::ComboBox::from_id_salt("pref_seek").selected_text(format!("{:.2} s", p.seek_step)).show_ui(ui, |ui| {
                    for step in [0.04, 0.1, 0.25, 0.5, 1.0] { ui.selectable_value(&mut p.seek_step, step, format!("{step:.2} s")); }
                });
                ui.end_row();
            }
            Section::Timeline => {
                row(ui, "Video track height");
                ui.add(egui::Slider::new(&mut p.video_lane_height, 112.0..=280.0).suffix(" px"));
                ui.end_row();
                row(ui, "Audio track height");
                ui.add(egui::Slider::new(&mut p.audio_lane_height, 40.0..=96.0).suffix(" px"));
                ui.end_row();
            }
            Section::Lyrics => {
                row(ui, "Default model");
                let current = MODELS.iter().find(|(_, id)| *id == p.whisper_model).map_or("Automatic", |(n, _)| *n);
                egui::ComboBox::from_id_salt("pref_model").selected_text(current).show_ui(ui, |ui| {
                    for (name, id) in MODELS { ui.selectable_value(&mut p.whisper_model, id.to_string(), name); }
                });
                ui.end_row();
                row(ui, "Language");
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut p.language).desired_width(60.0));
                    ui.label(RichText::new("auto, en, ja, ko, es…").size(11.0).color(crate::TEXT_DIM));
                });
                ui.end_row();
                row(ui, "Caption length");
                ui.horizontal(|ui| for (name, id) in CAPTION_MODES { ui.selectable_value(&mut p.caption_mode, id.to_string(), name); });
                ui.end_row();
                row(ui, "Lead-in");
                ui.add(egui::Slider::new(&mut p.lead_in, 0.0..=0.5).suffix(" s").fixed_decimals(2));
                ui.end_row();
                row(ui, "Timing");
                ui.checkbox(&mut p.word_alignment, "Word-level alignment");
                ui.end_row();
            }
            Section::Ai => {
                const PROVIDERS: [&str; 3] = ["Built-in Envy AI", "My own model file", "My own AI server"];
                row(ui, "Envy uses");
                egui::ComboBox::from_id_salt("pref_ai").width(220.0).selected_text(PROVIDERS[p.ai_provider.min(2) as usize])
                    .show_ui(ui, |ui| for (i, name) in PROVIDERS.iter().enumerate() { ui.selectable_value(&mut p.ai_provider, i as u8, *name); });
                ui.end_row();
                match p.ai_provider {
                    1 => {
                        row(ui, "Model (.gguf)");
                        ui.horizontal(|ui| {
                            ui.add(egui::TextEdit::singleline(&mut p.ai_model_path).desired_width(250.0).hint_text("C:\\Models\\my-model.gguf"));
                            if ui.button("Browse…").clicked() {
                                if let Some(path) = rfd::FileDialog::new().add_filter("GGUF model", &["gguf"]).pick_file() {
                                    p.ai_model_path = path.display().to_string();
                                }
                            }
                        });
                        ui.end_row();
                        row(ui, "");
                        ui.label(RichText::new("Any GGUF chat model runs offline with Envy's built-in runtime.").size(11.0).color(crate::TEXT_DIM));
                        ui.end_row();
                    }
                    2 => {
                        row(ui, "Server address");
                        ui.add(egui::TextEdit::singleline(&mut p.ai_url).desired_width(250.0).hint_text("http://localhost:11434/v1"));
                        ui.end_row();
                        row(ui, "Model name");
                        ui.add(egui::TextEdit::singleline(&mut p.ai_model).desired_width(250.0).hint_text("llama3.1, qwen2.5…"));
                        ui.end_row();
                        row(ui, "API key");
                        ui.add(egui::TextEdit::singleline(&mut p.ai_key).password(true).desired_width(250.0).hint_text("Leave empty for local servers"));
                        ui.end_row();
                        row(ui, "");
                        ui.label(RichText::new("Works with Ollama, LM Studio, llama-server or any OpenAI-compatible API.").size(11.0).color(crate::TEXT_DIM));
                        ui.end_row();
                    }
                    _ => {
                        row(ui, "");
                        ui.label(RichText::new("The bundled offline model. Pick your own to use a stronger or custom AI.").size(11.0).color(crate::TEXT_DIM));
                        ui.end_row();
                    }
                }
            }
            Section::Export => {
                row(ui, "Autosave every");
                egui::ComboBox::from_id_salt("pref_autosave").selected_text(format!("{} s", p.autosave_seconds)).show_ui(ui, |ui| {
                    for s in [15, 30, 60, 120, 300] { ui.selectable_value(&mut p.autosave_seconds, s, format!("{s} s")); }
                });
                ui.end_row();
                row(ui, "Encoder");
                ui.checkbox(&mut p.hardware_export, "Use GPU (hardware) encoding when available");
                ui.end_row();
            }
        }
    }
}
