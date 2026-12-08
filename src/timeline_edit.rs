
use super::{bar_edit::Item, model::{AudioTrack, CinematicBars}, NativeEditor, Inspector};
use eframe::egui;

#[derive(Clone, Copy)]
pub enum Action { Edit, Split, Copy, Paste, Duplicate, Mute, Detach, Delete, Raise, Lower }

impl NativeEditor {
    pub(super) fn add_cinema(&mut self, ctx: &egui::Context) {
        let start = self.playhead.min(self.project.full_duration());
        let bars = CinematicBars {
            height_pct: 10.0, start,
            end: (start + 3.0).min(self.project.full_duration()).max(start + 0.1),
            ..Default::default()
        };
        if self.project.bars.height_pct <= 0.0 {
            self.project.bars = bars;
            self.selected_cinema = 0;
        } else {
            self.project.cinematic_bars.push(bars);
            self.selected_cinema = self.project.cinematic_bars.len();
        }
        self.open_inspector(Inspector::Image);
        self.modified(ctx);
    }

    fn remove_cinema(&mut self, index: usize) {
        if index == 0 {
            self.project.bars = if self.project.cinematic_bars.is_empty() {
                CinematicBars::default()
            } else {
                self.project.cinematic_bars.remove(0)
            };
        } else {
            self.project.cinematic_bars.remove(index - 1);
        }
        self.selected_cinema = self.selected_cinema.min(self.project.cinematic_bars.len());
    }

    pub(super) fn cinema_controls(&mut self, ui: &mut egui::Ui) -> bool {
        ui.heading("Cinematic bars");
        let mut changed = false;
        self.selected_cinema = self.selected_cinema.min(self.project.cinematic_bars.len());
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt("cinema_selection")
                .selected_text(format!("Range {}", self.selected_cinema + 1))
                .show_ui(ui, |ui| {
                    for index in 0..=self.project.cinematic_bars.len() {
                        ui.selectable_value(&mut self.selected_cinema, index, format!("Range {}", index + 1));
                    }
                });
            if crate::workspace_ui::button(ui, "+ Add range").clicked() {
                let start = self.playhead;
                self.project.cinematic_bars.push(CinematicBars {
                    height_pct: 10.0, start,
                    end: (start + 3.0).min(self.project.full_duration()).max(start + 0.1),
                    ..Default::default()
                });
                self.selected_cinema = self.project.cinematic_bars.len();
                changed = true;
            }
            if crate::workspace_ui::button(ui, "Delete range").clicked() {
                self.remove_cinema(self.selected_cinema);
                changed = true;
            }
        });
        let bars = self.project.cinema_mut(self.selected_cinema).unwrap();
        changed |= ui.add(crate::workspace_ui::compact_slider(&mut bars.height_pct, 0.0..=30.0,
            |s| s.text("Bar height %"))).changed();
        egui::ComboBox::from_label("Movement").selected_text(match bars.mode.as_str() {
            "enter" => "Slide in", "exit" => "Slide out", "enter_exit" => "Slide in + out",
            "close" => "Close to center", "open" => "Open from center", _ => "Static"
        }).show_ui(ui, |ui| {
            for (value, label) in [("static", "Static"), ("enter", "Slide in"),
                ("exit", "Slide out"), ("enter_exit", "Slide in + out"),
                ("close", "Close to center"), ("open", "Open from center")]
            {
                changed |= crate::workspace_ui::choice(ui, &mut bars.mode, value.into(), label).changed();
            }
        });
        changed |= ui.add(egui::DragValue::new(&mut bars.start).speed(0.05)
            .range(0.0..=36000.0).prefix("Start: ").suffix("s")).changed();
        changed |= ui.add(egui::DragValue::new(&mut bars.end).speed(0.05)
            .range(0.0..=36000.0).prefix("End (0 = output end): ").suffix("s")).changed();
        ui.horizontal(|ui| {
            if crate::workspace_ui::button(ui, "Start at playhead").clicked() { bars.start = self.playhead; changed = true; }
            if crate::workspace_ui::button(ui, "End at playhead").clicked() { bars.end = self.playhead; changed = true; }
        });
        changed |= ui.add(crate::workspace_ui::compact_slider(&mut bars.enter_seconds, 0.1..=6.0,
            |s| s.text("Slide-in seconds"))).changed();
        changed |= ui.add(crate::workspace_ui::compact_slider(&mut bars.exit_seconds, 0.1..=6.0,
            |s| s.text("Slide-out seconds"))).changed();
        changed
    }

    pub(super) fn timeline_context_menu(&self, ui: &mut egui::Ui, item: Item, at: f64) -> Option<Action> {
        let mut action = None;
        let (start, end) = item.times(&self.project);
        if ui.add(crate::workspace_ui::menu_entry("Edit settings", "Enter")).clicked() { action = Some(Action::Edit); }
        let margin = if let Item::Clip(i) = item { 0.08 / self.project.clips[i].effective_speed() } else { 0.08 };
        let split = matches!(item, Item::Clip(_) | Item::Audio(_) | Item::Cinema(_))
            && at > start + margin && at < end - margin;
        if ui.add_enabled(split, crate::workspace_ui::menu_entry("Split here", "S")).clicked() { action = Some(Action::Split); }
        if matches!(item, Item::Clip(_)) {
            if ui.add(crate::workspace_ui::menu_entry("Copy", "")).clicked() { action = Some(Action::Copy); }
            if ui.add_enabled(self.copied_clip.is_some(), crate::workspace_ui::menu_entry("Paste at playhead", "")).clicked() {
                action = Some(Action::Paste);
            }
        }
        if matches!(item, Item::Clip(_) | Item::Audio(_) | Item::Cinema(_))
            && ui.add(crate::workspace_ui::menu_entry("Duplicate", "")).clicked() { action = Some(Action::Duplicate); }
        ui.separator();
        let muted = match item {
            Item::Clip(i) => Some(self.project.clips[i].muted),
            Item::Audio(i) => Some(self.project.audio_tracks[i].muted),
            _ => None,
        };
        if let Some(muted) = muted {
            if ui.add(crate::workspace_ui::menu_entry(if muted { "Unmute" } else { "Mute" }, "")).clicked() { action = Some(Action::Mute); }
        }
        if let Item::Clip(i) = item {
            let clip = &self.project.clips[i];
            if ui.add_enabled(clip.has_audio && !clip.muted, crate::workspace_ui::menu_entry("Detach audio", "")).clicked() {
                action = Some(Action::Detach);
            }
            if ui.add_enabled(clip.track > 0, crate::workspace_ui::menu_entry("Move to higher video track", "")).clicked() {
                action = Some(Action::Raise);
            }
            if ui.add_enabled(clip.track < 7, crate::workspace_ui::menu_entry("Move to lower video track", "")).clicked() {
                action = Some(Action::Lower);
            }
        }
        ui.separator();
        let locked = matches!(item, Item::Lyric(_)) && self.project.lock_lyrics;
        if ui.add_enabled(!locked, egui::Button::new(egui::RichText::new("Delete").color(egui::Color32::from_rgb(240, 120, 110)))).clicked() {
            action = Some(Action::Delete);
        }
        if action.is_some() { ui.close(); }
        action
    }

    pub(super) fn apply_timeline_action(&mut self, ctx: &egui::Context, item: Item, at: f64, action: Action) {
        if matches!(action, Action::Edit) {
            let tab = match item {
                Item::Clip(i) => { self.selected_clip = Some(i); Inspector::Edit }
                Item::Audio(i) => { self.selected_audio = Some(i); Inspector::Audio }
                Item::Lyric(i) => { self.pick_lyric(ctx, i); Inspector::Lyrics }
                Item::Image(i) => { self.selected_image = Some(i); Inspector::Image }
                Item::Cinema(i) => { self.selected_cinema = i; Inspector::Image }
                Item::Slow(_) => Inspector::Edit,
                Item::Adjustment(_) => Inspector::VideoFx,
            };
            self.open_inspector(tab);
            return;
        }
        if let (Item::Clip(i), Action::Copy) = (item, action) {
            self.copied_clip = Some(self.project.clips[i].clone());
            self.status = "Video copied. Use Paste at playhead to place it.".into();
            return;
        }
        // Pin existing starts before insertions/removals so other clips keep their positions.
        let starts: Vec<_> = self.project.clip_starts().collect();
        let changes_clip_order = matches!(item, Item::Clip(_))
            && matches!(action, Action::Split | Action::Duplicate | Action::Delete);
        if changes_clip_order || matches!(action, Action::Paste) {
            for (clip, start) in self.project.clips.iter_mut().zip(&starts) { clip.timeline_start = Some(*start); }
        }
        match (item, action) {
            (Item::Clip(i), Action::Split) => { self.project.split_clip_at(i, at); }
            (Item::Clip(i), Action::Duplicate) => {
                let mut clip = self.project.clips[i].clone();
                clip.track = (clip.track + 1).min(7);
                clip.uid = self.project.clips.iter().map(|c| c.uid).max().unwrap_or(0).saturating_add(1);
                clip.timeline_color = None;
                self.project.clips.push(clip);
                self.selected_clip = Some(self.project.clips.len() - 1);
            }
            (_, Action::Paste) => {
                if let Some(mut clip) = self.copied_clip.clone() {
                    clip.timeline_start = Some(self.playhead);
                    clip.uid = self.project.clips.iter().map(|c| c.uid).max().unwrap_or(0).saturating_add(1);
                    clip.timeline_color = None;
                    self.project.clips.push(clip);
                    self.selected_clip = Some(self.project.clips.len() - 1);
                }
            }
            (Item::Clip(i), Action::Mute) => { self.project.clips[i].muted = !self.project.clips[i].muted; }
            (Item::Clip(i), Action::Detach) => {
                let clip = &mut self.project.clips[i];
                self.project.audio_tracks.push(AudioTrack {
                    path: clip.path.clone(), name: clip.name.clone(), start: starts[i],
                    source_start: clip.source_start, length: clip.duration(), speed: clip.effective_speed(),
                    media_duration: clip.media_duration,
                    volume: 1.0, fade_in: clip.fade_in, fade_out: clip.fade_out, ..Default::default()
                });
                clip.muted = true;
                self.project.mix_game_audio = true;
                self.selected_audio = Some(self.project.audio_tracks.len() - 1);
            }
            (Item::Clip(i), Action::Raise) => { self.project.clips[i].track = self.project.clips[i].track.saturating_sub(1); }
            (Item::Clip(i), Action::Lower) => { self.project.clips[i].track = (self.project.clips[i].track + 1).min(7); }
            (Item::Clip(i), Action::Delete) => { self.project.clips.remove(i); self.selected_clip = None; }
            (Item::Audio(i), Action::Mute) => { self.project.audio_tracks[i].muted = !self.project.audio_tracks[i].muted; }
            (Item::Audio(i), Action::Duplicate) => { self.project.audio_tracks.push(self.project.audio_tracks[i].clone()); }
            (Item::Audio(i), Action::Split) => {
                let (start, end) = item.times(&self.project);
                let track = &mut self.project.audio_tracks[i];
                let mut right = track.clone();
                track.length = at - start;
                track.fade_out = 0.0;
                right.start = at;
                right.source_start += (at - start) * right.effective_speed();
                right.length = end - at;
                right.fade_in = 0.0;
                right.timeline_color = None;
                self.project.audio_tracks.push(right);
            }
            (Item::Audio(i), Action::Delete) => { self.project.audio_tracks.remove(i); self.selected_audio = None; }
            (Item::Cinema(i), Action::Duplicate) => {
                let bars = self.project.cinema_layers().nth(i).unwrap().clone();
                self.project.cinematic_bars.push(bars);
                self.selected_cinema = self.project.cinematic_bars.len();
            }
            (Item::Cinema(i), Action::Split) => {
                let (_, end) = item.times(&self.project);
                let mut right = self.project.cinema_layers().nth(i).unwrap().clone();
                self.project.cinema_mut(i).unwrap().end = at;
                right.start = at;
                right.end = end;
                self.project.cinematic_bars.push(right);
            }
            (Item::Cinema(i), Action::Delete) => self.remove_cinema(i),
            (Item::Lyric(i), Action::Delete) => { self.project.lyrics.remove(i); self.lyric_selection.clear(); }
            (Item::Image(i), Action::Delete) => { self.project.images.remove(i); self.selected_image = None; }
            (Item::Slow(i), Action::Delete) => { self.project.slows.remove(i); }
            (Item::Adjustment(i), Action::Delete) => { self.project.adjustments.remove(i); }
            _ => return,
        }
        self.project.assign_media_colors();
        self.playhead = self.playhead.min(self.project.duration());
        self.modified(ctx);
    }
}

