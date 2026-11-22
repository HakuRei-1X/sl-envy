use super::{model, style_panel, Inspector, NativeEditor, GRAY, PURPLE};
use eframe::egui::{self, RichText};
use std::hash::{BuildHasher, RandomState};

#[derive(Clone, Copy, Default, PartialEq)]
enum MixLooks {
    #[default]
    Alternate,
    Pairs,
    Random,
    Main,
}

impl MixLooks {
    const OPTIONS: [(Self, &'static str); 4] = [
        (Self::Alternate, "Alternate lines"),
        (Self::Pairs, "Every 2 lines"),
        (Self::Random, "Random"),
        (Self::Main, "Reset all to Main"),
    ];

    fn apply(self, lines: &mut [model::Lyric], looks: usize) -> bool {
        if looks == 0 && self != Self::Main {
            return false;
        }
        // Slot zero is the main style. Random mixing skips the previous slot.
        let count = looks + 1;
        let random = RandomState::new();
        let mut previous = count;
        let mut changed = false;
        for (index, line) in lines.iter_mut().enumerate() {
            let slot = match self {
                Self::Alternate => index % count,
                Self::Pairs => (index / 2) % count,
                Self::Random => {
                    let choices = count - usize::from(previous < count);
                    let draw = (random.hash_one(index) % choices as u64) as usize;
                    draw + usize::from(draw >= previous)
                }
                Self::Main => {
                    changed |= line.color.take().is_some() || !line.look_overrides.is_empty();
                    line.look_overrides = Default::default();
                    0
                }
            };
            previous = slot;
            let look = slot.checked_sub(1);
            changed |= line.look != look;
            line.look = look;
        }
        changed
    }
}

impl NativeEditor {
    pub(super) fn pick_lyric(&mut self, ctx: &egui::Context, index: usize) {
        let mods = ctx.input(|input| input.modifiers);
        self.lyric_selection
            .pick(index, mods.command || mods.ctrl, mods.shift);
    }

    pub(super) fn lyric_panel(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) -> bool {
        let mut changed = false;
        let locked = self.project.lock_lyrics;
        if locked {
            ui.label("Lyrics are locked. Unlock them in Tracks to edit.");
        }
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(!locked, egui::Button::new("Add line"))
                .clicked()
            {
                self.lyric_selection.single(self.project.lyrics.len());
                self.lyric_filter = 0;
                self.project.lyrics.push(model::Lyric {
                    start: self.playhead,
                    end: self.playhead + 1.0,
                    text: String::new(),
                    color: None,
                    confidence: None,
                    keyframes: vec![],
                    look: None,
                    look_overrides: Default::default(),
                });
                changed = true;
            }
            if ui
                .add_enabled(!locked, egui::Button::new("Load .srt"))
                .clicked()
            {
                self.import_lyrics(ctx);
            }
            if ui
                .add_enabled(
                    !self.project.lyrics.is_empty(),
                    egui::Button::new("Save .srt"),
                )
                .clicked()
            {
                self.export_srt();
            }
        });
        if self.project.lyrics.is_empty() {
            ui.label(
                RichText::new("No lyrics yet. Make them in Media or load an .srt.").color(GRAY),
            );
            if ui.button("Make lyrics").clicked() {
                self.inspector = Inspector::Media;
            }
            return changed;
        }
        let options = ["All lines", "Medium and Low", "Low only"];
        egui::ComboBox::from_label("Show")
            .selected_text(options[self.lyric_filter])
            .show_ui(ui, |ui| {
                for (index, name) in options.iter().enumerate() {
                    ui.selectable_value(&mut self.lyric_filter, index, *name);
                }
            });
        let mut batch_changed = false;
        if !locked {
            let mix_id = ui.id().with("lyric_mix_mode");
            let mut mode = ui
                .data(|data| data.get_temp::<MixLooks>(mix_id))
                .unwrap_or_default();
            ui.horizontal_wrapped(|ui| {
                let label = MixLooks::OPTIONS
                    .iter()
                    .find(|(value, _)| *value == mode)
                    .unwrap()
                    .1;
                egui::ComboBox::from_id_salt("mix_looks")
                    .selected_text(label)
                    .show_ui(ui, |ui| {
                        for (value, label) in MixLooks::OPTIONS {
                            ui.selectable_value(&mut mode, value, label);
                        }
                    });
                let looks = self.project.text_looks.len();
                if ui
                    .add_enabled(
                        looks > 0 || mode == MixLooks::Main,
                        egui::Button::new("Mix looks"),
                    )
                    .on_disabled_hover_text("Create a look in Style first")
                    .clicked()
                {
                    batch_changed |= mode.apply(&mut self.project.lyrics, looks);
                }
            });
            ui.data_mut(|data| data.insert_temp(mix_id, mode));
        }
        let count = self.lyric_selection.len();
        ui.horizontal_wrapped(|ui| {
            if ui.small_button("Select all").clicked() {
                self.lyric_selection.all(self.project.lyrics.len());
            }
            if ui
                .add_enabled(count > 0, egui::Button::new("Clear"))
                .clicked()
            {
                self.lyric_selection.clear();
            }
            ui.label(format!("{} selected", self.lyric_selection.len()));
        });
        if !locked && self.lyric_selection.len() > 0 {
            ui.horizontal_wrapped(|ui| {
                if ui.button("−0.1 s").clicked() {
                    batch_changed = self.lyric_selection.shift(&mut self.project.lyrics, -0.1);
                }
                if ui.button("+0.1 s").clicked() {
                    batch_changed = self.lyric_selection.shift(&mut self.project.lyrics, 0.1);
                }
                if ui
                    .add_enabled(self.lyric_selection.len() > 1, egui::Button::new("Merge"))
                    .clicked()
                {
                    self.lyric_selection.merge(&mut self.project.lyrics);
                    batch_changed = true;
                }
                if ui.button("Delete selected").clicked() {
                    self.lyric_selection.delete(&mut self.project.lyrics);
                    batch_changed = true;
                }
            });
            if !self.project.text_looks.is_empty() {
                let assignment = ui
                    .menu_button("Assign look to selection", |ui| {
                        if ui.button("Main style").clicked() {
                            ui.close();
                            return Some(None);
                        }
                        for (index, look) in self.project.text_looks.iter().enumerate() {
                            if ui.button(&look.name).clicked() {
                                ui.close();
                                return Some(Some(index));
                            }
                        }
                        None
                    })
                    .inner
                    .flatten();
                if let Some(look) = assignment {
                    for (index, line) in self.project.lyrics.iter_mut().enumerate() {
                        if self.lyric_selection.contains(index) && line.look != look {
                            line.look = look;
                            batch_changed = true;
                        }
                    }
                }
            }
        }
        if batch_changed {
            self.modified(ctx);
        }
        let mut jump = None;

        let mut shown = 0;
        for (index, line) in self.project.lyrics.iter_mut().enumerate() {
            if self.lyric_filter != 0
                && !line
                    .confidence
                    .is_some_and(|c| c < if self.lyric_filter == 1 { 90 } else { 65 })
            {
                continue;
            }
            shown += 1;
            ui.push_id(index, |ui| {
                ui.separator();
                let selected = self.lyric_selection.contains(index);
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .selectable_label(
                            selected,
                            format!("{:.2} – {:.2} s", line.start, line.end),
                        )
                        .on_hover_text("Ctrl-click to toggle. Shift-click to select a range.")
                        .clicked()
                    {
                        jump = Some((index, line.start));
                    }
                    if let Some(score) = line.confidence {
                        ui.label(RichText::new(format!("{score}%")).small().color(PURPLE));
                    }
                    ui.add_enabled_ui(!locked, |ui| {
                        changed |= style_panel::look_picker(
                            ui,
                            "lyric_look",
                            &mut line.look,
                            &self.project.text_looks,
                        );
                    });
                });
                if !locked && self.lyric_selection.active == Some(index) {
                    if ui
                        .add(
                            egui::TextEdit::multiline(&mut line.text)
                                .desired_rows(2)
                                .hint_text("Lyric text"),
                        )
                        .changed()
                    {
                        if line.confidence.is_some() {
                            line.confidence = Some(100);
                        }
                        changed = true;
                    }
                    ui.horizontal_wrapped(|ui| {
                        changed |= ui
                            .add(
                                egui::DragValue::new(&mut line.start)
                                    .speed(0.01)
                                    .range(0.0..=(line.end - 0.05).max(0.0))
                                    .prefix("Start "),
                            )
                            .changed();
                        changed |= ui
                            .add(
                                egui::DragValue::new(&mut line.end)
                                    .speed(0.01)
                                    .range(line.start + 0.05..=f64::MAX)
                                    .prefix("End "),
                            )
                            .changed();
                    });
                    ui.horizontal_wrapped(|ui| {
                        if ui.small_button("Style & keyframes").clicked() {
                            self.inspector = Inspector::Style;
                        }
                    });
                } else if ui
                    .add(
                        egui::Button::new(if line.text.is_empty() {
                            "Edit line"
                        } else {
                            &line.text
                        })
                        .frame(false),
                    )
                    .clicked()
                {
                    jump = Some((index, line.start));
                }
            });
        }
        if shown == 0 {
            ui.label("No lines match this filter.");
        }
        if let Some((index, t)) = jump {
            self.pick_lyric(ctx, index);
            self.seek(ctx, t);
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mix_looks_cycles_with_main_and_preserves_overrides_until_reset() {
        let line = model::Lyric {
            start: 0.0,
            end: 1.0,
            text: "Test".into(),
            color: Some("#ffeeaa".into()),
            confidence: Some(75),
            keyframes: vec![],
            look: None,
            look_overrides: model::StyleOverrides {
                bold: Some(false),
                ..Default::default()
            },
        };
        let mut lines = vec![line; 7];
        assert!(MixLooks::Alternate.apply(&mut lines, 2));
        let assignments =
            |lines: &[model::Lyric]| lines.iter().map(|line| line.look).collect::<Vec<_>>();
        assert_eq!(
            assignments(&lines),
            [None, Some(0), Some(1), None, Some(0), Some(1), None]
        );
        assert!(MixLooks::Pairs.apply(&mut lines, 2));
        assert_eq!(
            assignments(&lines),
            [None, None, Some(0), Some(0), Some(1), Some(1), None]
        );
        MixLooks::Random.apply(&mut lines, 2);
        assert!(lines.windows(2).all(|pair| pair[0].look != pair[1].look));
        assert!(lines
            .iter()
            .all(|line| line.look_overrides.bold == Some(false)));
        assert!(MixLooks::Main.apply(&mut lines, 2));
        assert!(lines.iter().all(|line| line.look.is_none()
            && line.color.is_none()
            && line.look_overrides.is_empty()));
        assert!(lines.iter().all(|line| line.confidence == Some(75)));
    }
}
