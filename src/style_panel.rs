use super::{edit_color, model, workspace_ui, NativeEditor, GRAY};
use eframe::egui::{self, RichText};

const MAX_TEXT_LOOKS: usize = 6;

pub(super) fn look_picker(
    ui: &mut egui::Ui,
    id: impl std::hash::Hash,
    look: &mut Option<usize>,
    looks: &[model::TextLook],
) -> bool {
    if looks.is_empty() {
        return false;
    }
    let title = look
        .and_then(|index| looks.get(index))
        .map_or("Main style", |look| &look.name);
    let mut changed = false;
    egui::ComboBox::from_id_salt(id)
        .selected_text(title)
        .show_ui(ui, |ui| {
            changed |= ui.selectable_value(look, None, "Main style").changed();
            for (index, entry) in looks.iter().enumerate() {
                changed |= ui
                    .selectable_value(look, Some(index), &entry.name)
                    .changed();
            }
        });
    changed
}

/// The reference's font list. A family that cannot be drawn natively (for example a Google
/// font from an imported project) stays selected and is labelled with its substitute.
fn font_picker(ui: &mut egui::Ui, style: &mut model::Style) -> bool {
    let mut changed = false;
    let label = if crate::fonts::is_available(&style.font) {
        style.font.clone()
    } else {
        format!("{} (drawn as {})", style.font, crate::fonts::FALLBACK_FAMILY)
    };
    ui.horizontal(|ui| {
        ui.label("Font");
        egui::ComboBox::from_id_salt("caption_font")
            .selected_text(label)
            .show_ui(ui, |ui| {
                for family in crate::fonts::SYSTEM_FONTS {
                    changed |= ui
                        .selectable_value(&mut style.font, family.to_owned(), family)
                        .changed();
                }
            });
    });
    changed
}

fn opacity_slider(ui: &mut egui::Ui, value: &mut f32, label: &str) -> bool {
    ui.add(egui::Slider::new(value, 0.0..=100.0).text(label)).changed()
}

fn text_fields(ui: &mut egui::Ui, style: &mut model::Style, shared: bool) -> bool {
    let mut changed = false;
    changed |= font_picker(ui, style);
    ui.horizontal_wrapped(|ui| {
        changed |= ui.checkbox(&mut style.bold, "Bold").changed();
        changed |= ui.checkbox(&mut style.italic, "Italic").changed();
        changed |= ui.checkbox(&mut style.uppercase, "All caps").changed();
    });
    let max_size = style.size.max(320.0);
    changed |= ui
        .add(egui::Slider::new(&mut style.size, 6.0..=max_size).text("Size"))
        .changed();
    let fallback = if style.white_text { [255; 3] } else { [0; 3] };
    changed |= edit_color(ui, "Text color", &mut style.text_color, fallback);
    if shared {
        changed |= opacity_slider(ui, &mut style.text_opacity, "Text opacity %");
        changed |= opacity_slider(ui, &mut style.letter_fill, "Letter fill % (low = see-through)");
        changed |= ui
            .add(egui::Slider::new(&mut style.text_blur, 0.0..=6.0).step_by(0.5).text("Text blur"))
            .changed();
    }

    if shared {
        changed |= ui.checkbox(&mut style.outline_enabled, "Outline").changed();
    }
    if style.outline_enabled {
        changed |= ui
            .add(egui::Slider::new(&mut style.outline, 0.0..=30.0).text("Outline width"))
            .changed();
        changed |= edit_color(ui, "Outline color", &mut style.outline_color, [0; 3]);
        if shared {
            changed |= opacity_slider(ui, &mut style.outline_opacity, "Outline opacity %");
        }
    }
    if shared {
        changed |= ui
            .add(egui::Slider::new(&mut style.shadow, 0.0..=8.0).text("Shadow size"))
            .changed();
        if style.shadow > 0.0 {
            changed |= opacity_slider(ui, &mut style.shadow_opacity, "Shadow opacity %");
        }
        changed |= ui.checkbox(&mut style.glow, "Neon glow").changed();
    }
    if style.glow {
        changed |= edit_color(ui, "Glow color", &mut style.glow_color, [165, 138, 254]);
        if shared {
            changed |= ui
                .add(egui::Slider::new(&mut style.glow_size, 0.0..=20.0).text("Glow size"))
                .changed();
            changed |= opacity_slider(ui, &mut style.glow_opacity, "Glow opacity %");
        }
    }

    changed |= ui
        .collapsing("Position & fade", |ui| {
            let position_changed = workspace_ui::caption_position(ui, style);
            let fade_changed = ui
                .add(egui::Slider::new(&mut style.fade_ms, 0..=2000).text("Fade (ms)"))
                .changed();
            position_changed || fade_changed
        })
        .body_returned
        .unwrap_or(false);
    if !shared {
        changed |= ui
            .collapsing("Animation", |ui| animation_fields(ui, style))
            .body_returned
            .unwrap_or(false);
    }

    if shared {
        changed |= ui
            .collapsing("Background", |ui| {
                let mut changed = false;
                if ui
                    .checkbox(&mut style.caption_card, "Card around the text")
                    .changed()
                {
                    if style.caption_card {
                        style.white_panel = false;
                    }
                    changed = true;
                }
                if ui
                    .checkbox(&mut style.white_panel, "Adjustable panel")
                    .changed()
                {
                    if style.white_panel {
                        style.caption_card = false;
                    }
                    changed = true;
                }
                if style.caption_card || style.white_panel {
                    changed |= edit_color(ui, "Background color", &mut style.panel_color, [255; 3]);
                    changed |= ui
                        .add(
                            egui::Slider::new(&mut style.panel_opacity, 0.0..=100.0)
                                .text("Opacity %"),
                        )
                        .changed();
                }
                if style.white_panel {
                    changed |= ui
                        .add(
                            egui::Slider::new(&mut style.panel_width_pct, 10.0..=100.0)
                                .text("Width %"),
                        )
                        .changed();
                    changed |= ui
                        .add(
                            egui::Slider::new(&mut style.panel_height_pct, 10.0..=100.0)
                                .text("Height %"),
                        )
                        .changed();
                } else if style.caption_card {
                    changed |= ui
                        .add(
                            egui::Slider::new(&mut style.card_padding_pct, 0.5..=8.0)
                                .text("Padding %"),
                        )
                        .changed();
                }
                changed
            })
            .body_returned
            .unwrap_or(false);
    }
    changed
}

pub(super) fn animation_fields(ui: &mut egui::Ui, style: &mut model::Style) -> bool {
    let mut changed = false;
    for (title, options) in [
        (
            "Entrance",
            &[
                ("none", "None"),
                ("fade_in", "Fade in"),
                ("pop", "Impact pop"),
                ("rise", "Rise up"),
                ("slide_left", "Slide from right"),
                ("slide_right", "Slide from left"),
            ][..],
        ),
        (
            "Float and drift",
            &[
                ("float", "Gentle float"),
                ("drift_left", "Drift left"),
                ("drift_right", "Drift right"),
                ("zoom_out", "Zoom settle"),
            ][..],
        ),
        (
            "Exit",
            &[("fade_out", "Fade out"), ("exit_up", "Exit upward")][..],
        ),
    ] {
        ui.collapsing(title, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (value, label) in options {
                    changed |= ui
                        .selectable_value(&mut style.animation, (*value).to_owned(), *label)
                        .changed();
                }
            });
        });
    }
    changed |= ui
        .add(egui::Slider::new(&mut style.animation_seconds, 0.1..=3.0).text("Transition seconds"))
        .changed();
    ui.separator();
    ui.label(RichText::new("Animate each").strong());
    ui.horizontal_wrapped(|ui| {
        for (value, label) in [("none", "Whole line (off)"), ("letter", "Letter by letter"), ("word", "Word by word")] {
            changed |= ui
                .selectable_value(&mut style.reveal, value.to_owned(), label)
                .changed();
        }
    });
    if style.reveal != "none" {
        ui.horizontal_wrapped(|ui| {
            for (value, label) in [("seq", "Left to right"), ("random", "Scrambled")] {
                changed |= ui
                    .selectable_value(&mut style.reveal_order, value.to_owned(), label)
                    .changed();
            }
        });
        changed |= ui
            .add(egui::Slider::new(&mut style.reveal_span, 10.0..=100.0).text("Reveal time (% of line)"))
            .changed();
        changed |= ui
            .add(egui::Slider::new(&mut style.reveal_fade_ms, 50.0..=1000.0).text("Fade per letter / word (ms)"))
            .changed();
        changed |= ui.checkbox(&mut style.reveal_out, "Fade out the same way").changed();
    }
    changed
}

impl NativeEditor {
    pub(super) fn style_panel(&mut self, ui: &mut egui::Ui) -> bool {
        let mut changed = workspace_ui::style_presets(ui, &mut self.project);
        if changed
            || self
                .editing_look
                .is_some_and(|i| i >= self.project.text_looks.len())
        {
            self.editing_look = None;
        }
        ui.separator();
        if let Some(index) = self.editing_look {
            let look = &mut self.project.text_looks[index];
            let mut original = self.project.style.clone();
            look.settings.apply_to(&mut original);
            let mut edited = original.clone();
            if workspace_ui::lyric_row_layout(ui, &mut edited) {
                look.settings.update_from_edit(&original, &edited);
                changed = true;
            }
        } else {
            changed |= workspace_ui::lyric_row_layout(ui, &mut self.project.style);
        }
        ui.separator();
        ui.label(RichText::new("Text look").strong());
        ui.horizontal_wrapped(|ui| {
            ui.label("Editing");
            if self.project.text_looks.is_empty() {
                ui.label("Main style");
            } else {
                look_picker(
                    ui,
                    "editing_text_look",
                    &mut self.editing_look,
                    &self.project.text_looks,
                );
            }
            let can_add = self.project.text_looks.len() < MAX_TEXT_LOOKS;
            if ui
                .add_enabled(can_add, egui::Button::new("+ New look"))
                .on_disabled_hover_text("Up to six extra looks can be created")
                .clicked()
            {
                self.editing_look = Some(self.project.add_text_look());
                changed = true;
            }
            if let Some(index) = self.editing_look {
                if ui
                    .add_enabled(!self.project.lock_lyrics, egui::Button::new("Delete look"))
                    .on_hover_text("Assigned lines return to the main style")
                    .clicked()
                {
                    changed |= self.project.remove_text_look(index);
                    self.editing_look = None;
                }
            }
        });
        if let Some(index) = self.editing_look {
            let look = &mut self.project.text_looks[index];
            let mut original = self.project.style.clone();
            look.settings.apply_to(&mut original);
            let mut edited = original.clone();
            if text_fields(ui, &mut edited, false) {
                look.settings.update_from_edit(&original, &edited);
                changed = true;
            }
        } else {
            changed |= text_fields(ui, &mut self.project.style, true);
        }
        changed | self.timed_lyric_style(ui)
    }

    fn timed_lyric_style(&mut self, ui: &mut egui::Ui) -> bool {
        let mut changed = false;
        ui.separator();
        ui.label(RichText::new("Timed lyrics").strong());
        if self.project.lock_lyrics {
            ui.label("Unlock Lyrics in Tracks to edit lines.");
            return changed;
        }
        if ui.button("+ New lyric line").clicked() {
            self.project.lyrics.push(model::Lyric {
                confidence: None,
                color: None,
                start: self.playhead,
                end: self.playhead + 1.0,
                text: "NEW LYRICS".into(),
                keyframes: Vec::new(),
                look: None,
                look_overrides: Default::default(),
            });
            self.lyric_selection.single(self.project.lyrics.len() - 1);
            changed = true;
        }
        if let Some(i) = self.lyric_selection.active {
            if i < self.project.lyrics.len() {
                changed |= look_picker(
                    ui,
                    "style_active_lyric_look",
                    &mut self.project.lyrics[i].look,
                    &self.project.text_looks,
                );
                let mut style = self.project.lyric_style(&self.project.lyrics[i]);
                let line = &mut self.project.lyrics[i];
                if let Some(color) = &line.color {
                    style.text_color = color.clone();
                }
                let custom = ui.collapsing("Customize this line", |ui| {
                    let mut edited = style.clone();
                    let mut changed = workspace_ui::lyric_row_layout(ui, &mut edited);
                    changed |= text_fields(ui, &mut edited, false);
                    if changed {
                        line.look_overrides.update_from_edit(&style, &edited);
                        if style.text_color != edited.text_color {
                            line.color = None;
                        }
                    }
                    if (line.color.is_some() || !line.look_overrides.is_empty())
                        && ui.button("Reset line style").clicked()
                    {
                        line.look_overrides = Default::default();
                        line.color = None;
                        changed = true;
                    }
                    changed
                });
                changed |= custom.body_returned.unwrap_or(false);
                if let Some(score) = line.confidence {
                    let level = if score >= 90 {
                        "High"
                    } else if score >= 65 {
                        "Medium"
                    } else {
                        "Low"
                    };
                    ui.label(format!("{level} confidence · {score}/100"));
                    if score < 90 && ui.small_button("Mark checked").clicked() {
                        line.confidence = Some(100);
                        changed = true;
                    }
                }
                if ui.text_edit_multiline(&mut line.text).changed() {
                    if line.confidence.is_some_and(|c| c < 90) {
                        line.confidence = Some(100);
                    }
                    changed = true;
                }
                changed |= ui
                    .add(
                        egui::DragValue::new(&mut line.start)
                            .speed(0.02)
                            .prefix("Start: ")
                            .suffix("s"),
                    )
                    .changed();
                changed |= ui
                    .add(
                        egui::DragValue::new(&mut line.end)
                            .speed(0.02)
                            .prefix("End: ")
                            .suffix("s"),
                    )
                    .changed();
                line.start = line.start.max(0.0);
                line.end = line.end.max(line.start + 0.05);
                let [default_x, default_y] = style.anchor_pct();
                ui.separator();
                ui.collapsing(format!("Keyframes ({}) — this lyric only",line.keyframes.len()),|ui| {
                            ui.label(RichText::new("Keyframes override the global animation preset for this line. Their positions are in % of the exported frame.")
                                .small().color(GRAY));
                            let length = (line.end-line.start).max(0.1);
                            ui.horizontal_wrapped(|ui| {
                                if ui.small_button("+ Key at playhead").clicked() {
                                    let time = (self.playhead-line.start).clamp(0.0,length);
                                    let key = if let Some(last) = line.keyframes.last() {
                                        let mut clone = last.clone(); clone.time = time; clone
                                    } else { model::LyricKeyframe {time,x_pct:default_x,y_pct:default_y,..Default::default()} };
                                    line.keyframes.push(key);
                                    line.keyframes.sort_by(|a,b|a.time.total_cmp(&b.time));
                                    changed = true;
                                }
                                if ui.small_button("Slide in").clicked() {
                                    line.keyframes = vec![
                                        model::LyricKeyframe { time:0.0,x_pct:default_x-35.0,y_pct:default_y,
                                            opacity_pct:0.0,easing:"out".into(),..Default::default() },
                                        model::LyricKeyframe {time:0.35_f64.min(length),x_pct:default_x,y_pct:default_y,
                                            ..Default::default()}];
                                    changed = true;
                                }
                                if ui.small_button("Impact zoom").clicked() {
                                    line.keyframes = vec![
                                        model::LyricKeyframe {time:0.0,x_pct:default_x,y_pct:default_y,scale_pct:65.0,
                                            opacity_pct:0.0,easing:"out".into(),..Default::default()},
                                        model::LyricKeyframe {time:0.22_f64.min(length),x_pct:default_x,y_pct:default_y,
                                            ..Default::default()}];
                                    changed = true;
                                }
                                if ui.small_button("Fade out").clicked() {
                                    line.keyframes = vec![
                                        model::LyricKeyframe {time:0.0,x_pct:default_x,y_pct:default_y,
                                            ..Default::default()},
                                        model::LyricKeyframe {time:(length-0.35).max(0.01),x_pct:default_x,y_pct:default_y,
                                            ..Default::default()},
                                        model::LyricKeyframe {time:length,x_pct:default_x,y_pct:default_y,opacity_pct:0.0,
                                            ..Default::default()}];
                                    changed = true;
                                }
                                if !line.keyframes.is_empty() && ui.small_button("Clear motion").clicked() {
                                    line.keyframes.clear(); changed = true;
                                }
                            });
                            let mut delete_key = None;
                            for (ki,key) in line.keyframes.iter_mut().enumerate() {
                                ui.group(|ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(format!("Key {}",ki+1));
                                        if ui.small_button("Remove").clicked() { delete_key=Some(ki); }
                                    });
                                    changed |= ui.add(egui::DragValue::new(&mut key.time)
                                        .speed(0.02).range(0.0..=length).prefix("Time ").suffix("s")).changed();
                                    changed |= ui.add(egui::Slider::new(&mut key.x_pct,-100.0..=200.0)
                                        .text("X %")).changed();
                                    changed |= ui.add(egui::Slider::new(&mut key.y_pct,-100.0..=200.0)
                                        .text("Y %")).changed();
                                    changed |= ui.add(egui::Slider::new(&mut key.scale_pct,1.0..=300.0)
                                        .text("Scale %")).changed();
                                    changed |= ui.add(egui::Slider::new(&mut key.opacity_pct,0.0..=100.0)
                                        .text("Opacity %")).changed();
                                    changed |= ui.add(egui::Slider::new(&mut key.rotation_deg,-360.0..=360.0)
                                        .text("Rotate degrees")).changed();
                                    egui::ComboBox::from_id_salt(("ease",i,ki))
                                        .selected_text(key.easing.as_str())
                                        .show_ui(ui, |ui| {
                                            for (value,label) in [("linear","Linear"),("in","Ease in"),
                                                ("out","Ease out"),("inout","Ease both"),("hold","Hold")]{
                                                changed |= ui.selectable_value(&mut key.easing,value.into(),label).clicked();
                                            }
                                        });
                                });
                            }
                            if let Some(ki) = delete_key { line.keyframes.remove(ki); changed = true; }
                            if changed {line.keyframes.sort_by(|a,b|a.time.total_cmp(&b.time));}
                        });
            }
        }
        changed
    }
}
