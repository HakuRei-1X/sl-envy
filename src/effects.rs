//! Effect controls for the egui editor. The effect data and FFmpeg filters live in the engine.
pub use sl_envy_engine::effects::*;
use crate::workspace_ui::labeled_slider;
use eframe::egui;

pub trait VideoEffectsUi { fn controls(&mut self, ui: &mut egui::Ui) -> bool; }

impl VideoEffectsUi for VideoEffects {
    fn controls(&mut self, ui: &mut egui::Ui) -> bool {
        let mut changed = false;
        let id = ui.make_persistent_id("effect_category");
        let mut group = ui.data(|d| d.get_temp::<&'static str>(id)).unwrap_or("Grade");
        for (name, labels) in [("Grade", &["Blur","Saturation","Vibrance","Brightness","Contrast","Temperature","Tint","Hue","Gamma","Grayscale","Sepia","Invert"][..]),
            ("Film", &["Vignette","Grain","Sharpen","RGB split"][..]), ("Frame", &["Zoom","Rotation"][..]),
            ("Stylize", &["Posterize","Pixelate","Flicker","Shake","Shake speed","Neon edges","Glow","Edge detail","Darken picture","Beat pulse"][..])] {
            if labels.iter().any(|label| crate::workspace_ui::spotlit(ui.ctx(), label)) && group != name {
                group = name;
                ui.data_mut(|d| d.insert_temp(id, group));
            }
        }
        crate::workspace_ui::eyebrow(ui, "Looks");
        let current = self.current_look();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
            for look in LOOKS {
                if ui.add(crate::workspace_ui::option_button(current == Some(look), look)).on_hover_text("Sets the grade sliders below; tweak them after").clicked() {
                    self.apply_look(look);
                    changed = true;
                }
            }
        });
        ui.add_space(4.0);
        let width = (ui.available_width() - ui.spacing().item_spacing.x) * 0.5;
        egui::Grid::new("effect_categories").num_columns(2).show(ui, |ui| {
            for (index, label) in ["Grade", "Film", "Frame", "Stylize"].into_iter().enumerate() {
                if ui.add_sized([width, 36.0], crate::workspace_ui::option_button(group == label, label)).clicked() {
                    group = label;
                    ui.data_mut(|d| d.insert_temp(id, group));
                }
                if index % 2 == 1 { ui.end_row(); }
            }
        });
        ui.separator();
        if group == "Grade" {
            changed |= labeled_slider(ui, "Blur", crate::workspace_ui::compact_slider(&mut self.blur, 0.0..=20.0, |s| s));
            changed |= labeled_slider(ui, "Saturation", crate::workspace_ui::compact_slider(&mut self.saturation, 0.0..=300.0, |s| s));
            changed |= labeled_slider(ui, "Vibrance", crate::workspace_ui::compact_slider(&mut self.vibrance, 0.0..=100.0, |s| s));
            changed |= labeled_slider(ui, "Brightness", crate::workspace_ui::compact_slider(&mut self.brightness, -50.0..=50.0, |s| s));
            changed |= labeled_slider(ui, "Contrast", crate::workspace_ui::compact_slider(&mut self.contrast, 50.0..=200.0, |s| s));
            changed |= labeled_slider(ui, "Temperature", crate::workspace_ui::compact_slider(&mut self.temperature, -100.0..=100.0, |s| s));
            changed |= labeled_slider(ui, "Tint", crate::workspace_ui::compact_slider(&mut self.tint, -100.0..=100.0, |s| s));
            changed |= labeled_slider(ui, "Hue", crate::workspace_ui::compact_slider(&mut self.hue, -180.0..=180.0, |s| s));
            changed |= labeled_slider(ui, "Gamma", crate::workspace_ui::compact_slider(&mut self.gamma, 40.0..=250.0, |s| s));
            changed |= labeled_slider(ui, "Grayscale", crate::workspace_ui::compact_slider(&mut self.grayscale, 0.0..=100.0, |s| s));
            changed |= labeled_slider(ui, "Sepia", crate::workspace_ui::compact_slider(&mut self.sepia, 0.0..=100.0, |s| s));
            changed |= labeled_slider(ui, "Invert", crate::workspace_ui::compact_slider(&mut self.invert, 0.0..=100.0, |s| s));
            changed |= labeled_slider(ui, "Teal & orange", crate::workspace_ui::compact_slider(&mut self.split_tone, 0.0..=100.0, |s| s));
            changed |= ui.checkbox(&mut self.isolate, "Keep one color").on_hover_text("Everything except the chosen color turns gray").changed();
            if self.isolate {
                changed |= crate::edit_color(ui, "Color to keep", &mut self.isolate_color, [224, 16, 42]);
                changed |= labeled_slider(ui, "Color range", crate::workspace_ui::compact_slider(&mut self.isolate_range, 1.0..=100.0, |s| s));
            }
        } else if group == "Film" {
            changed |= labeled_slider(ui, "Vignette", crate::workspace_ui::compact_slider(&mut self.vignette, 0.0..=100.0, |s| s));
            changed |= labeled_slider(ui, "Grain", crate::workspace_ui::compact_slider(&mut self.grain, 0.0..=100.0, |s| s));
            changed |= labeled_slider(ui, "Sharpen", crate::workspace_ui::compact_slider(&mut self.sharpen, 0.0..=100.0, |s| s));
            changed |= labeled_slider(ui, "RGB split", crate::workspace_ui::compact_slider(&mut self.rgb_split, 0.0..=20.0, |s| s));
        } else if group == "Frame" {
            changed |= labeled_slider(ui, "Zoom", crate::workspace_ui::compact_slider(&mut self.zoom, 100.0..=400.0, |s| s));
            changed |= labeled_slider(ui, "Rotation", crate::workspace_ui::compact_slider(&mut self.rotation, -45.0..=45.0, |s| s));
            changed |= ui.checkbox(&mut self.fill_corners, "Fill corners").changed();
            changed |= ui.checkbox(&mut self.flip_horizontally, "Flip horizontally").changed();
            changed |= ui.checkbox(&mut self.flip_vertically, "Flip vertically").changed();
        } else if group == "Stylize" {
            changed |= labeled_slider(ui, "Posterize", crate::workspace_ui::compact_slider(&mut self.posterize, 0.0..=16.0, |s| s));
            changed |= ui.checkbox(&mut self.duotone, "Duotone").changed();
            changed |= crate::edit_color(ui, "Shadows", &mut self.shadows, [128; 3]);
            changed |= crate::edit_color(ui, "Highlights", &mut self.highlights, [128; 3]);
            changed |= labeled_slider(ui, "Pixelate", crate::workspace_ui::compact_slider(&mut self.pixelate, 0.0..=60.0, |s| s));
            changed |= ui.checkbox(&mut self.edge_outline, "Neon edges").on_hover_text("Traces edges and makes them glow: wide, medium and a bright core").changed();
            if self.edge_outline {
                changed |= crate::edit_color(ui, "Neon color", &mut self.neon_color, [255, 47, 208]);
                changed |= labeled_slider(ui, "Glow", crate::workspace_ui::compact_slider(&mut self.neon_glow, 0.0..=100.0, |s| s));
                changed |= labeled_slider(ui, "Edge detail", crate::workspace_ui::compact_slider(&mut self.neon_detail, 0.0..=100.0, |s| s));
                changed |= labeled_slider(ui, "Darken picture", crate::workspace_ui::compact_slider(&mut self.neon_dim, 0.0..=100.0, |s| s));
                changed |= ui.checkbox(&mut self.neon_rainbow, "Rainbow").changed();
                changed |= labeled_slider(ui, "Beat pulse", crate::workspace_ui::compact_slider(&mut self.neon_pulse, 0.0..=100.0, |s| s))
                    ;
            }
            changed |= labeled_slider(ui, "Flicker", crate::workspace_ui::compact_slider(&mut self.flicker, 0.0..=100.0, |s| s));
            changed |= labeled_slider(ui, "Shake", crate::workspace_ui::compact_slider(&mut self.shake, 0.0..=10.0, |s| s));
            changed |= labeled_slider(ui, "Shake speed", crate::workspace_ui::compact_slider(&mut self.shake_speed, 10.0..=100.0, |s| s));
        }
        changed
    }
}

pub fn adjustment_controls(ui: &mut egui::Ui, project: &mut crate::model::Project, playhead: f64) -> bool {
    let mut changed = false;
    crate::workspace_ui::fold(ui, "Impacts", true, |ui| {
        ui.label(egui::RichText::new("Hits that land at the playhead and fade out. Each one is a timed layer you can move.").size(11.5).color(crate::TEXT_DIM));
        let beats = crate::beats::timeline_beats(project);
        let mut on_beats = ui.data(|d| d.get_temp::<bool>(egui::Id::new("impact_on_beats"))).unwrap_or(false);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
            for (name, ..) in IMPACTS {
                if ui.add(crate::workspace_ui::option_button(false, name)).clicked() {
                    changed |= add_impacts(project, name, playhead, on_beats, &beats) > 0;
                }
            }
        });
        if ui.add_enabled(!beats.is_empty(), egui::Checkbox::new(&mut on_beats, "On every beat for 8 s"))
            .on_disabled_hover_text("Detect beats first (Beats in the timeline toolbar)").changed() {
            ui.data_mut(|d| d.insert_temp(egui::Id::new("impact_on_beats"), on_beats));
        }
    });
    crate::workspace_ui::fold(ui, "Adjustment layers", false, |ui| {
        changed |= ui.checkbox(&mut project.show_adjustments, "Show adjustment layers").changed();
        if crate::workspace_ui::button(ui, "Add adjustment at playhead").clicked() {
            let start = playhead.min((project.duration()-0.5).max(0.0));
            project.adjustments.push(Adjustment { start, end: (start+5.0).min(project.duration().max(start+0.5)), ..Default::default() });
            changed = true;
        }
        let mut remove = None;
        for (i, a) in project.adjustments.iter_mut().enumerate() {
            ui.collapsing(format!("Adjustment {}", i+1), |ui| {
                changed |= ui.add(egui::DragValue::new(&mut a.start).range(0.0..=(a.end-0.01).max(0.0)).speed(0.05).prefix("Start ")).changed();
                changed |= ui.add(egui::DragValue::new(&mut a.end).range(a.start+0.01..=36000.0).speed(0.05).prefix("End ")).changed();
                for (label, value, range) in [("Brightness",&mut a.brightness,-100.0..=100.0),("Contrast",&mut a.contrast,0.0..=200.0),
                    ("Saturation",&mut a.saturation,0.0..=300.0),("Hue",&mut a.hue,-180.0..=180.0),("Blur",&mut a.blur,0.0..=60.0),
                    ("Shake",&mut a.shake,0.0..=100.0),("Flash",&mut a.flash,0.0..=100.0),("Zoom punch",&mut a.punch,0.0..=60.0)] {
                    changed |= ui.add(crate::workspace_ui::compact_slider(value, range, |s| s.text(label))).changed();
                }
                if crate::workspace_ui::button(ui, "Remove adjustment").clicked() { remove = Some(i); }
            });
        }
        if let Some(i) = remove { project.adjustments.remove(i); changed = true; }
    });
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_effect_categories_preserves_settings_and_shows_their_controls() {
        let ctx = egui::Context::default();
        let mut effects = VideoEffects::default();
        let mut frame = |events| {
            let output = ctx.run(egui::RawInput { events, ..Default::default() }, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.set_width(280.0);
                    assert!(!effects.controls(ui));
                });
            });
            output.shapes.into_iter().filter_map(|shape| match shape.shape {
                egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.visual_bounding_rect().center())),
                _ => None,
            }).collect::<std::collections::HashMap<_, _>>()
        };
        frame(vec![]);
        let mut labels = frame(vec![]);
        for (category, field) in [("Film", "Vignette"), ("Frame", "Rotation"), ("Stylize", "Posterize"), ("Grade", "Saturation")] {
            let pos = labels[category];
            for pressed in [true, false] {
                labels = frame(vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton {
                    pos, pressed, button: egui::PointerButton::Primary, modifiers: Default::default(),
                }]);
            }
            assert!(labels.contains_key(field), "{category} should show {field}");
        }
    }

    #[test]
    fn effect_sliders_use_compact_single_rows() {
        let ctx = egui::Context::default();
        let mut effects = VideoEffects::default();
        let output = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.set_width(280.0);
                effects.controls(ui);
            });
        });
        let labels = output.shapes.into_iter().filter_map(|shape| match shape.shape {
            egui::Shape::Text(text) => Some((text.galley.text().to_owned(), text.visual_bounding_rect().center())),
            _ => None,
        }).collect::<std::collections::HashMap<_, _>>();
        let row_pitch = labels["Saturation"].y - labels["Blur"].y;
        assert!(row_pitch > 0.0 && row_pitch < 30.0, "slider rows should stay compact: {row_pitch}");
        assert!(labels["Vibrance"].y - labels["Saturation"].y < 30.0);
    }

    #[test]
    fn engine_colors_match_egui() {
        use egui::{ecolor::Hsva, Color32};
        for i in 0..=400 {
            let (h, s, v) = (i as f32 * 0.0137 - 1.3, (i % 7) as f32 * 0.19 - 0.1, (i % 11) as f32 * 0.1);
            let c = Color32::from(Hsva::new(h, s, v, 1.0));
            assert_eq!(sl_envy_engine::color::from_hsv(h, s, v), [c.r(), c.g(), c.b()], "hsv {h} {s} {v}");
        }
        for hex in ["#6e263d", "#FF2FD0", "#f0a", "#f0a8", "#12345678", "#ff000080", "#0000", "#000", "#fff",
            "#ffffff00", "6e263d", "#12345", "#zzzzzz", "", "#", "#+ff"] {
            assert_eq!(sl_envy_engine::color::from_hex(hex), Color32::from_hex(hex).ok().map(|c| c.to_array()), "{hex}");
        }
        for a in 0..=255u8 {
            let hex = format!("#c83a91{a:02x}");
            assert_eq!(sl_envy_engine::color::from_hex(&hex), Color32::from_hex(&hex).ok().map(|c| c.to_array()), "{hex}");
        }
    }
}
