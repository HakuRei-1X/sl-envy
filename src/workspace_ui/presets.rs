use crate::{
    effects::VideoEffects,
    model::{CinematicBars, HorizontalPosition, Project, VerticalPosition},
};
use eframe::egui::containers::menu::{MenuButton, MenuConfig};
use eframe::egui::{self, RichText};
use serde::Deserialize;
use std::sync::OnceLock;

#[derive(Deserialize)]
struct PresetPage {
    name: String,
    presets: Vec<OriginalPreset>,
}

/// Read the properties supported by the native renderer from the 2.1.1 catalog.
/// Retain the reference's original names, grouped layout, and defaults.
#[derive(Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct OriginalPreset {
    name: String,
    font: String,
    opacity: f32,
    fill: f32,
    outline_opacity: f32,
    shadow: f32,
    shadow_opacity: f32,
    glow_opacity: f32,
    anim: String,
    anim_order: String,
    anim_span: f32,
    anim_fade: f32,
    anim_out: bool,
    size: f32,
    bold: bool,
    italic: bool,
    upper: bool,
    color: String,
    outline_on: bool,
    outline: f32,
    outline_color: String,
    glow: f32,
    glow_color: String,
    #[serde(rename = "box")]
    caption_card: bool,
    box_full: bool,
    box_color: String,
    box_width: f32,
    box_height: f32,
    box_opacity: f32,
    box_pad: f32,
    #[serde(rename = "hpos")]
    horizontal: HorizontalPosition,
    #[serde(rename = "vpos")]
    vertical: VerticalPosition,
    margin: f32,
    fade: u32,
    line_layout: Option<String>,
    lbox: f32,
    #[serde(flatten)]
    video_effects: VideoEffects,
}

impl Default for OriginalPreset {
    fn default() -> Self {
        Self {
            name: String::new(),
            font: "Arial".into(),
            opacity: 100.0,
            fill: 100.0,
            outline_opacity: 100.0,
            shadow: 0.0,
            shadow_opacity: 60.0,
            glow_opacity: 75.0,
            anim: "none".into(),
            anim_order: "seq".into(),
            anim_span: 60.0,
            anim_fade: 250.0,
            anim_out: false,
            size: 6.0,
            bold: true,
            italic: false,
            upper: false,
            color: "#ffffff".into(),
            outline_on: true,
            outline: 2.0,
            outline_color: "#000000".into(),
            glow: 0.0,
            glow_color: "#ffffff".into(),
            caption_card: false,
            box_full: false,
            box_color: "#000000".into(),
            box_width: 100.0,
            box_height: 100.0,
            box_opacity: 50.0,
            box_pad: 1.2,
            horizontal: HorizontalPosition::Center,
            vertical: VerticalPosition::Bottom,
            margin: 6.0,
            fade: 150,
            line_layout: None,
            lbox: 0.0,
            video_effects: VideoEffects::default(),
        }
    }
}

impl OriginalPreset {
    fn apply(&self, project: &mut Project, scope: &PresetScope) {
        let height = project.export_height as f32;
        let style = &mut project.style;
        if scope.text {
            style.font.clone_from(&self.font);
            style.text_opacity = self.opacity;
            style.letter_fill = self.fill;
            style.size = (height * self.size / 100.0).round().max(6.0);
            style.bold = self.bold;
            style.italic = self.italic;
            style.uppercase = self.upper;
            style.white_text = self.color.eq_ignore_ascii_case("#ffffff");
            style.text_color.clone_from(&self.color);
        }
        if scope.outline {
            style.outline_enabled = self.outline_on;
            style.outline = self.outline * height / 1080.0;
            style.outline_color.clone_from(&self.outline_color);
            style.outline_opacity = self.outline_opacity;
            style.shadow = self.shadow;
            style.shadow_opacity = self.shadow_opacity;
        }
        if scope.glow {
            style.glow = self.glow > 0.0;
            if self.glow > 0.0 {
                style.glow_size = self.glow;
            }
            style.glow_color.clone_from(&self.glow_color);
            style.glow_opacity = self.glow_opacity;
        }
        if scope.boxes {
            style.caption_card = self.caption_card && !self.box_full;
            style.white_panel = self.box_full;
            style.panel_color.clone_from(&self.box_color);
            style.panel_width_pct = self.box_width;
            style.panel_height_pct = self.box_height;
            style.panel_opacity = self.box_opacity;
            style.card_padding_pct = self.box_pad;
        }
        if scope.position {
            style.horizontal = self.horizontal;
            style.vertical = Some(self.vertical);
            style.center = self.vertical == VerticalPosition::Middle;
            style.margin = self.margin;
            style.text_position_pct = None;
            style.fade_ms = self.fade;
        }
        if scope.animation {
            // Whole-text motion is reset; the 2.1.1 word and letter reveal is carried over.
            style.animation = "none".into();
            style.reveal = if matches!(self.anim.as_str(), "word" | "letter") {
                self.anim.clone()
            } else {
                "none".into()
            };
            style.reveal_order = if self.anim_order == "random" { "random".into() } else { "seq".into() };
            style.reveal_span = self.anim_span.clamp(5.0, 100.0);
            style.reveal_fade_ms = self.anim_fade.clamp(10.0, 2000.0);
            style.reveal_out = self.anim_out;
        }
        if scope.video {
            project.video_effects = self.video_effects.clone();
            project.bars = CinematicBars {
                height_pct: self.lbox,
                enter_seconds: 1.5,
                exit_seconds: 1.5,
                ..CinematicBars::default()
            };
        }
        if scope.motion_blur {
            project.motion_blur = false;
            project.shutter_angle = None;
            project.motion_samples = 6;
            project.smooth_shutter = false;
        }
        if let Some(layout) = &self.line_layout {
            style.layout.clone_from(layout);
        }
    }
}

#[derive(Clone)]
struct PresetScope {
    text: bool,
    outline: bool,
    glow: bool,
    boxes: bool,
    position: bool,
    animation: bool,
    video: bool,
    motion_blur: bool,
}

impl Default for PresetScope {
    fn default() -> Self {
        Self {
            text: true,
            outline: true,
            glow: true,
            boxes: true,
            position: true,
            animation: true,
            video: true,
            motion_blur: false,
        }
    }
}

#[derive(Clone, Default)]
struct PresetMenu {
    page: usize,
    last_applied: Option<String>,
    scope: PresetScope,
}

fn original_pages() -> &'static [PresetPage] {
    static PAGES: OnceLock<Vec<PresetPage>> = OnceLock::new();
    PAGES.get_or_init(|| {
        serde_json::from_str(include_str!("../../assets/original-design-presets.json"))
            .expect("validate bundled Sl-Envy 2.1.1 preset data")
    })
}

pub fn style_presets(ui: &mut egui::Ui, project: &mut Project) -> bool {
    let state_id = ui.make_persistent_id("style_preset_menu");
    let mut menu = ui
        .data(|data| data.get_temp::<PresetMenu>(state_id))
        .unwrap_or_default();
    let original_pages = original_pages();
    let pages = original_pages.len() + 1;
    let mut applied = false;
    ui.label(RichText::new("Preset").strong());
    let label = menu
        .last_applied
        .as_ref()
        .map_or_else(|| "Presets".into(), |name| format!("Presets · {name}"));
    let slot = ui.painter().add(egui::Shape::Noop);
    let button = egui::Button::new(label).fill(egui::Color32::TRANSPARENT).stroke(egui::Stroke::NONE);
    let (response, popup) = MenuButton::from_button(button)
        .config(MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside))
        .ui(ui, |ui| {
            let width = 278.0;
            ui.set_min_width(width);
            ui.set_max_width(width);
            let name = original_pages
                .get(menu.page)
                .map_or("Native presets", |page| &page.name);
            ui.horizontal(|ui| {
                let previous = ui
                    .add_sized([32.0, 30.0], crate::workspace_ui::action("‹"))
                    .on_hover_text("Previous preset group")
                    .clicked();
                let title_width = width - 64.0 - 2.0 * ui.spacing().item_spacing.x;
                ui.add_sized(
                    [title_width, 30.0],
                    egui::Label::new(
                        RichText::new(format!("{name}  ·  {} / {pages}", menu.page + 1)).strong(),
                    )
                    .wrap(),
                );
                let next = ui
                    .add_sized([32.0, 30.0], crate::workspace_ui::action("›"))
                    .on_hover_text("Next preset group")
                    .clicked();
                if previous {
                    menu.page = (menu.page + pages - 1) % pages;
                } else if next {
                    menu.page = (menu.page + 1) % pages;
                }
            });
            ui.separator();
            if let Some(page) = original_pages.get(menu.page) {
                for preset in &page.presets {
                    if ui
                        .add_sized(
                            [width, 33.0],
                            super::option_button(
                                menu.last_applied.as_deref() == Some(preset.name.as_str()),
                                &preset.name,
                            ),
                        )
                        .clicked()
                    {
                        preset.apply(project, &menu.scope);
                        menu.last_applied = Some(preset.name.clone());
                        applied = true;
                        ui.close();
                    }
                }
                ui.label(
                    RichText::new(
                        "Installed fonts apply; Google fonts fall back to Liberation Sans. Glass effects are pending.",
                    )
                    .small()
                    .color(super::TEXT),
                );
            } else {
                applied = native_presets(ui, project, &mut menu.last_applied, &menu.scope, width);
            }
        });
    ui.painter().set(slot, super::button_face(ui, &response, popup.is_some(), false));
    ui.collapsing("Preset settings", |ui| {
        for (label, enabled) in [
            ("Text", &mut menu.scope.text),
            ("Outline & shadow", &mut menu.scope.outline),
            ("Glow", &mut menu.scope.glow),
            ("Box", &mut menu.scope.boxes),
            ("Position & fade", &mut menu.scope.position),
            ("Animation", &mut menu.scope.animation),
            ("Video effects", &mut menu.scope.video),
            ("Motion blur", &mut menu.scope.motion_blur),
        ] {
            ui.checkbox(enabled, label);
        }
    });
    ui.data_mut(|data| data.insert_temp(state_id, menu));
    applied
}

/// Keep the six earlier native recipes available in the final preset group.
fn native_presets(
    ui: &mut egui::Ui,
    project: &mut Project,
    last_applied: &mut Option<String>,
    scope: &PresetScope,
    width: f32,
) -> bool {
    for (label, size, outline, white, glow, layout) in [
        ("Clean white (native)", 52.0, 2.0, true, false, "normal"),
        ("VALORANT impact", 76.0, 3.0, true, true, "normal"),
        ("White neon", 58.0, 2.5, true, true, "normal"),
        ("3-row stack", 57.0, 2.0, true, false, "stack3"),
        ("2-row punch", 65.0, 2.0, true, true, "stack2"),
        ("White panel", 55.0, 1.0, false, false, "stack3"),
    ] {
        if ui
            .add_sized(
                [width, 33.0],
                super::option_button(last_applied.as_deref() == Some(label), label),
            )
            .clicked()
        {
            let style = &mut project.style;
            if scope.text {
                style.size = size;
                style.bold = true;
                style.italic = false;
                style.uppercase = false;
                style.white_text = white;
                style.text_color.clear();
            }
            if scope.outline {
                style.outline_enabled = true;
                style.outline = outline;
                style.outline_color = "#000000".into();
            }
            if scope.glow {
                style.glow = glow;
            }
            if scope.boxes {
                style.panel_color = "#ffffff".into();
                style.caption_card = false;
                style.white_panel = label == "White panel";
            }
            style.layout = layout.into();
            *last_applied = Some(label.into());
            ui.close();
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preset(name: &str) -> &'static OriginalPreset {
        original_pages()
            .iter()
            .flat_map(|page| &page.presets)
            .find(|preset| preset.name == name)
            .unwrap()
    }

    #[test]
    fn original_catalog_includes_all_groups_and_reference_panel() {
        let pages = original_pages();
        assert_eq!(pages.len(), 9);
        assert_eq!(
            pages.iter().map(|page| page.presets.len()).sum::<usize>(),
            43
        );
        let mut project = Project {
            export_height: 720,
            ..Default::default()
        };
        preset("White stacked panel").apply(&mut project, &PresetScope::default());
        let style = project.style;
        assert_eq!(style.size, 79.0);
        assert_eq!(style.layout, "stack3");
        assert_eq!(style.text_color, "#12121a");
        assert_eq!(style.fade_ms, 160);
        assert!(style.white_panel && !style.caption_card && !style.outline_enabled);
        assert_eq!(
            (
                style.panel_width_pct,
                style.panel_height_pct,
                style.panel_opacity
            ),
            (94.0, 76.0, 100.0)
        );
    }

    #[test]
    fn presets_carry_font_shadow_opacity_and_glow_settings() {
        let mut project = Project { export_height: 1080, ..Default::default() };
        preset("Competitive HUD").apply(&mut project, &PresetScope::default());
        let style = &project.style;
        assert_eq!(style.font, "Bahnschrift");
        assert_eq!((style.outline_opacity, style.shadow, style.shadow_opacity), (95.0, 1.0, 75.0));
        assert!(!style.glow);

        preset("Red impact").apply(&mut project, &PresetScope::default());
        let style = &project.style;
        assert_eq!(style.font, "Impact");
        assert!(style.glow);
        assert_eq!((style.glow_size, style.glow_opacity, style.shadow), (10.0, 76.0, 1.5));

        let scope = PresetScope { text: false, outline: false, ..Default::default() };
        preset("Soft dreamy").apply(&mut project, &scope);
        assert_eq!(project.style.font, "Impact");
        assert_eq!(project.style.shadow, 1.5);
        assert_eq!(project.style.glow_opacity, 50.0);
    }

    #[test]
    fn presets_carry_word_and_letter_reveal() {
        let mut project = Project::default();
        preset("Scrambled reveal").apply(&mut project, &PresetScope::default());
        let style = &project.style;
        assert_eq!(style.reveal, "letter");
        assert_eq!(style.reveal_order, "random");
        assert_eq!((style.reveal_span, style.reveal_fade_ms, style.reveal_out), (52.0, 110.0, false));
        preset("Word reveal").apply(&mut project, &PresetScope::default());
        assert_eq!(project.style.reveal, "word");
        assert!(project.style.reveal_out);
        preset("Clean white").apply(&mut project, &PresetScope::default());
        assert_eq!(project.style.reveal, "none");
        project.style.reveal = "word".into();
        let scope = PresetScope { animation: false, ..Default::default() };
        preset("Clean white").apply(&mut project, &scope);
        assert_eq!(project.style.reveal, "word");
    }

    #[test]
    fn scopes_preserve_unchecked_properties_and_layout_without_override() {
        let mut project = Project::default();
        project.style.layout = "single".into();
        project.style.bold = true;
        project.style.text_position_pct = Some([36.0, 83.0]);
        project.motion_blur = true;
        project.shutter_angle = Some(360.0);

        let scope = PresetScope {
            text: false,
            position: false,
            ..Default::default()
        };
        preset("Cinematic bars").apply(&mut project, &scope);
        assert!(project.style.bold && project.motion_blur);
        assert_eq!(project.shutter_angle, Some(360.0));
        assert_eq!(project.style.text_position_pct, Some([36.0, 83.0]));
        assert_eq!(project.style.layout, "single");
        assert_eq!(project.video_effects.temperature, -10.0);
        assert_eq!(project.video_effects.contrast, 112.0);
        assert_eq!(project.bars.height_pct, 9.0);

        let scope = PresetScope {
            video: false,
            motion_blur: true,
            ..Default::default()
        };
        preset("Minimal subtitle").apply(&mut project, &scope);
        assert!(!project.motion_blur && project.shutter_angle.is_none());
        assert_eq!(project.motion_samples, 6);
        assert_eq!(project.bars.height_pct, 9.0);
        assert_eq!(project.style.layout, "single");
        assert!(project.style.caption_card && !project.style.white_panel);
        assert_eq!(project.style.panel_opacity, 54.0);
    }
}
