use super::{model, style_panel, Inspector, NativeEditor, TEXT};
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
        (Self::Main, "Reset to Main"),
    ];

    fn apply<'a>(self, lines: impl IntoIterator<Item = &'a mut model::Lyric>, looks: usize) -> bool {
        if looks == 0 && self != Self::Main {
            return false;
        }
        // Slot zero is the main style. Random mixing skips the previous slot.
        let count = looks + 1;
        let random = RandomState::new();
        let mut previous = count;
        let mut changed = false;
        for (index, line) in lines.into_iter().enumerate() {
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

fn visible_in_filter(line: &model::Lyric, filter: usize) -> bool {
    filter == 0 || (!line.reviewed && line.confidence.is_some_and(|score| {
        score < if filter == 1 { 90 } else { 65 }
    }))
}

impl NativeEditor {
    fn lyric_shading(&mut self, ui: &mut egui::Ui) -> bool {
        use model::LyricFill;
        let selected = self.lyric_selection.active;
        let before = selected.map(|i| self.project.lyric_style(&self.project.lyrics[i]))
            .unwrap_or_else(||self.project.style.clone());
        let mut style = before.clone();
        let mut setup=None;
        crate::workspace_ui::fold(ui, "Shading & foreground", false, |ui| {
            ui.small(if selected.is_some() { "Applies to selected lines" } else { "Project lyric style" });
            ui.horizontal_wrapped(|ui| {
                if ui.selectable_label(style.fill == LyricFill::Solid,"Solid").clicked() { style.fill=LyricFill::Solid; }
                if ui.selectable_label(matches!(style.fill,LyricFill::Gradient(..)),"Gradient").clicked()
                    && !matches!(style.fill,LyricFill::Gradient(..)) {
                    style.fill=LyricFill::Gradient([178,110,255],[103,224,255]);
                }
                if ui.selectable_label(matches!(style.fill,LyricFill::Video(_)),"Video…").clicked() {
                    if let Some(path)=rfd::FileDialog::new().add_filter("Video",&["mp4","mov","mkv","webm","avi"]).pick_file() {
                        style.fill=LyricFill::Video(path);
                    }
                }
            });
            match &mut style.fill {
                LyricFill::Gradient(left,right) => { ui.horizontal(|ui| {
                    ui.label("Left"); ui.color_edit_button_srgb(left); ui.label("Right"); ui.color_edit_button_srgb(right);
                }); }
                LyricFill::Video(path) => { ui.small(path.file_name().unwrap_or_default().to_string_lossy()); }
                LyricFill::Solid => {}
            }
            ui.checkbox(&mut style.outline_enabled,"Outline");
            if style.outline_enabled {
                super::edit_color(ui,"Outline color",&mut style.outline_color,[0;3]);
                ui.add(egui::Slider::new(&mut style.outline,0.0..=30.0).text("Width"));
            }
            ui.checkbox(&mut style.glow,"Soft glow");
            if style.glow {
                super::edit_color(ui,"Glow color",&mut style.glow_color,[165,138,254]);
                ui.add(egui::Slider::new(&mut style.glow_size,0.0..=20.0).text("Radius"));
            }
            ui.checkbox(&mut style.behind_subject,"Behind masked foreground");
            if style.behind_subject {
                ui.small("Use an overlapping foreground clip with a color key, animated outline or AI mask in Video FX.");
                if let Some((i,_))=self.project.clip_at(self.playhead) {
                    if ui.button(format!("Edit subject mask · {}",self.project.clips[i].name)).clicked() {setup=Some(i);}
                }
            }
        });
        let mut diff=model::StyleOverrides::default();
        diff.update_from_edit(&before,&style);
        let mut created=false;
        if let Some(i)=setup {
            let clip=&mut self.project.clips[i];
            if clip.chroma_key.is_none() {
                clip.chroma_key=Some(model::ChromaKey{lyric_depth_only:true,use_color:false,
                    ..Default::default()});
                created=true;
            }
            self.selected_clip=Some(i);
            self.open_inspector(Inspector::VideoFx);
            ui.ctx().data_mut(|d|d.insert_temp(egui::Id::new("open_subject_mask"),true));
        }
        if diff.is_empty() {return created;}
        if selected.is_some() {
            for (i,line) in self.project.lyrics.iter_mut().enumerate() {
                if self.lyric_selection.contains(i) { line.look_overrides.update_from_edit(&before,&style); }
            }
        } else {diff.apply_to(&mut self.project.style);}
        true
    }
    pub(super) fn retain_visible_lyrics(&mut self) {
        let filter = self.lyric_filter;
        let lyrics = &self.project.lyrics;
        self.lyric_selection.retain(|i| lyrics.get(i).is_some_and(|line| visible_in_filter(line, filter)));
    }

    pub(super) fn select_visible_lyrics(&mut self) {
        let filter = self.lyric_filter;
        self.lyric_selection.all(self.project.lyrics.iter().enumerate()
            .filter_map(|(i, line)| visible_in_filter(line, filter).then_some(i)));
    }

    pub(super) fn pick_lyric(&mut self, ctx: &egui::Context, index: usize) {
        let mods = ctx.input(|input| input.modifiers);
        self.lyric_selection
            .pick(index, mods.command || mods.ctrl, mods.shift);
        self.retain_visible_lyrics();
        self.lyric_scroll_to = self.lyric_selection.active;
    }

    pub(super) fn lyric_panel(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) -> bool {
        let mut changed = false;
        let locked = self.project.lock_lyrics;
        if locked {
            ui.label("Lyrics are locked. Unlock them in Tracks to edit.");
        }
        let open = self.project.lyrics.is_empty();
        crate::workspace_ui::fold(ui, "Generate from audio", open, |ui| self.lyric_generation_controls(ui, ctx));
        self.retain_visible_lyrics();
        if !locked && self.lyric_selection.len() > 0 {
            ui.horizontal_wrapped(|ui| {
                let frame = 1.0 / self.project.fps.max(1.0);
                for (label, seconds) in [("-1 frame",-frame),("+1 frame",frame)] {
                    if crate::workspace_ui::button(ui,label).clicked() {
                        changed |= self.lyric_selection.shift(&mut self.project.lyrics,seconds);
                    }
                }
                if crate::workspace_ui::button(ui, "−0.1 s").clicked() {
                    changed |= self.lyric_selection.shift(&mut self.project.lyrics, -0.1);
                }
                if crate::workspace_ui::button(ui, "+0.1 s").clicked() {
                    changed |= self.lyric_selection.shift(&mut self.project.lyrics, 0.1);
                }
            });
        }
        let mut play = None;
        changed |= ui.add_enabled_ui(!locked, |ui| self.lyric_shading(ui)).inner;
        let mut accept = None;
        if let Some(index) = self.lyric_selection.active {
            let line = &mut self.project.lyrics[index];
            if self.lyric_scroll_to.take().is_some() {
                ui.scroll_to_cursor_animation(Some(egui::Align::Min), egui::style::ScrollAnimation::none());
            }
            if let Some(score) = line.confidence {
                ui.small(format!("Confidence {score}%{}", if line.reviewed { " · Reviewed" } else { "" }));
            }
            ui.push_id(("active_lyric", index), |ui| {
                if locked {
                    ui.label(&line.text);
                    ui.small(format!("{:.2} – {:.2} s", line.start, line.end));
                    return;
                }
                if ui
                    .add(
                        egui::TextEdit::multiline(&mut line.text)
                            .desired_rows(2)
                            .hint_text("Lyric text"),
                    )
                    .changed()
                {
                    line.reviewed = false;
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
                    if crate::workspace_ui::small_button(ui, "Play line").clicked() {
                        play = Some((line.start, line.end));
                    }
                    if crate::workspace_ui::small_button(ui, "Accept & next").clicked() {
                        accept = Some(index);
                    }
                });
            });
            ui.separator();
        }
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(!locked, crate::workspace_ui::action("Add line"))
                .clicked()
            {
                self.lyric_selection.single(self.project.lyrics.len());
                self.lyric_filter = 0;
                self.project.lyrics.push(model::Lyric {
                    start: self.playhead,
                    end: self.playhead + 1.0,
                    text: String::new(),
                    color: None,
                    confidence: None, reviewed: false,
                    keyframes: vec![],
                    look: None,
                    look_overrides: Default::default(),
                });
                changed = true;
            }
            if ui
                .add_enabled(!locked, crate::workspace_ui::action("Load .srt"))
                .clicked()
            {
                self.import_lyrics(ctx);
            }
            if ui
                .add_enabled(
                    !self.project.lyrics.is_empty(),
                    crate::workspace_ui::action("Save .srt"),
                )
                .clicked()
            {
                self.export_srt();
            }
        });
        if self.project.lyrics.is_empty() {
            ui.small("Generate from audio, load subtitles, or add your first line.");
            return changed;
        }
        let options = ["All lines", "Medium and Low", "Low only"];
        egui::ComboBox::from_label("Show")
            .icon(crate::workspace_ui::chevron).selected_text(options[self.lyric_filter])
            .show_ui(ui, |ui| {
                for (index, name) in options.iter().enumerate() {
                    crate::workspace_ui::choice(ui, &mut self.lyric_filter, index, *name);
                }
            });
        self.retain_visible_lyrics();
        let find_id = ui.id().with("find_lyrics");
        let mut query = ui.data(|d| d.get_temp::<String>(find_id)).unwrap_or_default();
        ui.add(egui::TextEdit::singleline(&mut query).hint_text("Find words in lyrics"));
        let needle = query.trim().to_lowercase();
        if !needle.is_empty() {
            let matches: Vec<_> = self.project.lyrics.iter().enumerate().filter_map(|(i,l)|
                (visible_in_filter(l,self.lyric_filter) && l.text.to_lowercase().contains(&needle)).then_some(i)).collect();
            ui.horizontal_wrapped(|ui| {
                ui.small(format!("{} matches", matches.len()));
                if !matches.is_empty() {
                    if crate::workspace_ui::button(ui,"Next match").clicked() {
                        let next = matches.iter().copied().find(|&i| self.lyric_selection.active.is_none_or(|cur| i>cur)).unwrap_or(matches[0]);
                        self.lyric_selection.single(next);
                        self.lyric_scroll_to = Some(next);
                        self.seek(ctx,self.project.lyrics[next].start);
                    }
                    if crate::workspace_ui::button(ui,"Select matches").clicked() { self.lyric_selection.all(matches.iter().copied()); }
                }
            });
        }
        ui.data_mut(|d| d.insert_temp(find_id,query));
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
                    .icon(crate::workspace_ui::chevron).selected_text(label)
                    .show_ui(ui, |ui| {
                        for (value, label) in MixLooks::OPTIONS {
                            crate::workspace_ui::choice(ui, &mut mode, value, label);
                        }
                    });
                let looks = self.project.text_looks.len();
                if ui
                    .add_enabled(
                        looks > 0 || mode == MixLooks::Main,
                        crate::workspace_ui::action(if self.lyric_filter == 0 { "Mix looks" } else { "Mix visible looks" }),
                    )
                    .on_disabled_hover_text("Create a look in Style first")
                    .clicked()
                {
                    let filter = self.lyric_filter;
                    batch_changed |= mode.apply(self.project.lyrics.iter_mut()
                        .filter(|line| visible_in_filter(line, filter)), looks);
                }
            });
            ui.data_mut(|data| data.insert_temp(mix_id, mode));
        }
        let count = self.lyric_selection.len();
        ui.horizontal_wrapped(|ui| {
            let label = if self.lyric_filter == 0 { "Select all".to_owned() } else {
                let count = self.project.lyrics.iter().filter(|line| visible_in_filter(line, self.lyric_filter)).count();
                format!("Select {count} visible lines")
            };
            if crate::workspace_ui::small_button(ui, label).clicked() {
                self.select_visible_lyrics();
            }
            if ui
                .add_enabled(count > 0, crate::workspace_ui::action("Clear"))
                .clicked()
            {
                self.lyric_selection.clear();
            }
            ui.label(format!("{} selected", self.lyric_selection.len()));
        });
        if !locked && self.lyric_selection.len() > 0 {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(self.lyric_selection.len() > 1, crate::workspace_ui::action("Merge"))
                    .clicked()
                {
                    self.lyric_selection.merge(&mut self.project.lyrics);
                    batch_changed = true;
                }
                if crate::workspace_ui::button(ui, "Delete selected").clicked() {
                    self.lyric_selection.delete(&mut self.project.lyrics);
                    batch_changed = true;
                }
            });
            if !self.project.text_looks.is_empty() {
                let assignment = crate::workspace_ui::menu_button(ui, "Assign look to selection", |ui| {
                        if crate::workspace_ui::button(ui, "Main style").clicked() {
                            ui.close();
                            return Some(None);
                        }
                        for (index, look) in self.project.text_looks.iter().enumerate() {
                            if crate::workspace_ui::button(ui, &look.name).clicked() {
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
        if !locked {
            crate::workspace_ui::fold(ui, "Correct lyric timing", false, |ui| {
                let offset_id = ui.id().with("timing_offset");
                let mut offset = ui.data(|data|data.get_temp::<f64>(offset_id)).unwrap_or(0.0);
                ui.add(egui::DragValue::new(&mut offset).range(-30.0..=30.0)
                    .speed(0.01).suffix(" s"));
                ui.small("Negative = earlier · Positive = later");
                ui.data_mut(|data|data.insert_temp(offset_id,offset));
                ui.horizontal_wrapped(|ui| {
                    if ui.add_enabled(self.lyric_selection.len()>0 && offset.abs()>0.0001,
                        crate::workspace_ui::action("Shift selected")).clicked() {
                        changed |= self.lyric_selection.shift(&mut self.project.lyrics,offset);
                    }
                    if ui.add_enabled(offset.abs()>0.0001,crate::workspace_ui::action("Shift all lyrics")).clicked() {
                        let mut all = crate::lyric_selection::Selection::default();
                        all.all(0..self.project.lyrics.len());
                        changed |= all.shift(&mut self.project.lyrics,offset);
                    }
                });
                if let Some(active) = self.lyric_selection.active {
                    if crate::workspace_ui::button(ui,"Align selected start to playhead").clicked() {
                        let delta = self.playhead-self.project.lyrics[active].start;
                        changed |= self.lyric_selection.shift(&mut self.project.lyrics,delta);
                    }
                }
            });
        }
        let mut jump = None;

        let mut shown = 0;
        for (index, line) in self.project.lyrics.iter_mut().enumerate() {
            if !visible_in_filter(line, self.lyric_filter) {
                continue;
            }
            shown += 1;
            ui.push_id(index, |ui| {
                ui.separator();
                let selected = self.lyric_selection.contains(index);
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add(crate::workspace_ui::option_button(
                            selected,
                            format!("{:.2} – {:.2} s", line.start, line.end),
                        ))
                        .on_hover_text("Ctrl-click to toggle. Shift-click to select a range.")
                        .clicked()
                    {
                        jump = Some((index, line.start));
                    }
                    if let Some(score) = line.confidence {
                        ui.label(RichText::new(format!("{score}%")).small().color(TEXT));
                    }
                    if line.reviewed { ui.small("Reviewed"); }
                    ui.add_enabled_ui(!locked, |ui| {
                        changed |= style_panel::look_picker(
                            ui,
                            "lyric_look",
                            &mut line.look,
                            &self.project.text_looks,
                        );
                    });
                });
                if ui
                    .add(
                        crate::workspace_ui::action(if line.text.is_empty() {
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
        if let Some((start, end)) = play {
            let end = end.min(self.project.duration());
            if start < end {
                self.pause();
                self.playhead = start;
                self.lyric_review_end = Some(end);
                self.start_playback(ctx);
            }
        }
        if let Some(index) = accept {
            self.project.lyrics[index].reviewed = true;
            changed = true;
            self.pause();
            let filter = self.lyric_filter;
            let next = self.project.lyrics.iter().enumerate()
                .skip(index + 1)
                .chain(self.project.lyrics.iter().enumerate().take(index))
                .find(|(_, line)| !line.reviewed && visible_in_filter(line, filter));
            if let Some((next, line)) = next {
                let start = line.start;
                self.lyric_selection.single(next);
                self.lyric_scroll_to = Some(next);
                self.seek(ctx, start);
            } else if filter != 0 {
                self.lyric_selection.clear();
            }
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
    fn old_projects_keep_confidence_and_start_unreviewed() {
        let mut line: model::Lyric = serde_json::from_str(r#"{"start":1,"end":2,"text":"Raw","confidence":42}"#).unwrap();
        assert!(visible_in_filter(&line, 2));
        line.text = "Corrected".into();
        assert!(visible_in_filter(&line, 2));
        line.reviewed = true;
        let line: model::Lyric = serde_json::from_str(&serde_json::to_string(&line).unwrap()).unwrap();
        assert_eq!(line.confidence, Some(42));
        assert!(!visible_in_filter(&line, 2));
        assert!(visible_in_filter(&line, 0));
    }

    #[test]
    fn mix_looks_cycles_with_main_and_preserves_overrides_until_reset() {
        let line = model::Lyric {
            start: 0.0,
            end: 1.0,
            text: "Test".into(),
            color: Some("#ffeeaa".into()),
            confidence: Some(75), reviewed: false,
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
