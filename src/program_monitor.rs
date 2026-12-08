use super::{srt, workspace_ui, NativeEditor, BG, BORDER, PANEL, TEXT};
use eframe::egui::{self, Color32, RichText};

impl NativeEditor {
    pub(super) fn set_fullscreen(&mut self, ctx: &egui::Context, enabled: bool, preview: bool) {
        self.fullscreen = enabled;
        self.fullscreen_preview = enabled && preview;
        self.quick_lyric = None;
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(enabled));
        ctx.request_repaint();
    }

    pub(super) fn fullscreen_keys(&mut self, ctx: &egui::Context) {
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE,egui::Key::F11)) {
            self.set_fullscreen(ctx,!self.fullscreen,false);
        }
        if self.fullscreen && !self.show_actions && !self.show_keys
            && !self.track_dialog.is_open() && !self.recoveries.is_open()
            && self.quick_lyric.is_none()
            && !ctx.wants_keyboard_input()
            && ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE,egui::Key::Escape)) {
            self.set_fullscreen(ctx,false,false);
        }
    }

    pub(super) fn program_monitor(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let duration = self.project.duration();
        if !self.fullscreen_preview {
        ui.horizontal(|ui| {
            workspace_ui::eyebrow(ui, "PROGRAM");
            if ui.available_width() > 330.0 && !self.project.clips.is_empty() {
                ui.label(RichText::new(format!("{}×{}  ·  {:.2} fps", self.project.export_width,
                    self.project.export_height, self.project.fps)).small().color(TEXT));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let label = if self.focus_preview { "Exit focus" } else { "Focus" };
                if ui.add(workspace_ui::capsule(label, self.focus_preview)).on_hover_text("Alt+P").clicked() {
                    self.focus_preview = !self.focus_preview;
                }
                let has_frame_rate = self.playing && self.frame_times.len() > 1;
                if has_frame_rate && ui.available_width() > 94.0 {
                    let elapsed = self.frame_times.back().unwrap().duration_since(*self.frame_times.front().unwrap()).as_secs_f64();
                    let fps = (self.frame_times.len() - 1) as f64 / elapsed.max(0.001);
                    ui.label(RichText::new(format!("Live {fps:.0} fps")).small().color(TEXT));
                }
            });
        });
        }

        let empty = self.frame.is_none() && duration == 0.0;
        let show_status = self.status != "Ready. Add a video to begin.";
        let monitor_transport = self.focus_preview || self.fullscreen_preview || !self.inspector.has_timeline();
        let footer_height = if empty {
            if self.fullscreen_preview { 44.0 } else if show_status { 24.0 } else { 0.0 }
        } else if monitor_transport { 110.0 } else { 65.0 };
        let stage_height = (ui.available_height() - footer_height).max(34.0);
        let (stage, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), stage_height), egui::Sense::hover());
        let p = ui.painter_at(stage);
        workspace_ui::raised_surface(ui.painter(), stage, 13, BG,
            Color32::from_gray(34), Color32::from_gray(40));
        let aspect = if duration > 0.0 {
            self.project.export_width.max(1) as f32 / self.project.export_height.max(1) as f32
        } else { 16.0 / 9.0 };
        let scale = if self.fullscreen_preview { 1.0 } else { self.preview_scale };
        let width = (stage.width() - 4.0).min((stage.height() - 4.0) * aspect).max(1.0) * scale;
        let screen = egui::Rect::from_center_size(stage.center(), egui::vec2(width, width / aspect));
        self.set_preview_panel(ctx, screen);
        p.rect_filled(if empty { stage.shrink(2.0) } else { screen }, 10, Color32::BLACK);
        if let Some(texture) = &self.frame {
            self.preview_bust.pause();
            p.image(texture.id(), screen, egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)), Color32::WHITE);
            if !self.key_monitor_input(ui, screen, stage) { self.caption_canvas(ui, screen); }
        } else if duration > 0.0 {
            self.preview_bust.pause();
            p.text(screen.center(), egui::Align2::CENTER_CENTER, "Video preview", egui::FontId::proportional(14.0), TEXT);
        } else {
            let show_hint = stage.height() >= 65.0;
            let footer_height = if show_hint { 62.0 } else { 36.0 };
            let button_y = stage.bottom() - footer_height;
            let art = stage.shrink(8.0).with_max_y(button_y - 8.0);
            if art.height() >= 82.0 {
                let pointer = ui.input(|input| input.pointer.hover_pos())
                    .filter(|pointer| art.contains(*pointer));
                self.preview_bust.paint(ui, art, pointer);
            } else {
                self.preview_bust.pause();
            }

            let button_width = ((stage.width() - 19.0) / 2.0).clamp(94.0, 118.0);
            let row_width = 2.0 * button_width + 7.0;
            let buttons = egui::Rect::from_center_size(
                egui::pos2(stage.center().x, button_y + 17.0),
                egui::vec2(row_width, 34.0),
            );
            let mut controls = ui.new_child(egui::UiBuilder::new()
                .id_salt("empty_preview_actions").max_rect(buttons)
                .layout(egui::Layout::left_to_right(egui::Align::Center)));
            controls.spacing_mut().item_spacing.x = 7.0;
            if controls.add(workspace_ui::primary("Add video").min_size(egui::vec2(button_width, 34.0))).clicked() {
                self.import_video(ctx);
            }
            if controls.add(workspace_ui::option_button(false, "Open Medal").min_size(egui::vec2(button_width, 34.0))).clicked() {
                self.library.open = true;
                ctx.request_repaint();
            }
            if show_hint {
                p.text(
                    egui::pos2(stage.center().x, stage.bottom() - 12.0),
                    egui::Align2::CENTER_CENTER, "Pick a clip or drag one here to start.",
                    egui::FontId::proportional(12.0), TEXT,
                );
            }
        }

        if !empty {
            ui.scope(|ui| {
                ui.spacing_mut().slider_width = ui.available_width();
                ui.visuals_mut().slider_trailing_fill = true;
                let mut position = self.playhead;
                let seek = ui.add_enabled(duration > 0.0, crate::workspace_ui::compact_slider(&mut position, 0.0..=duration.max(0.001), |s| s
                    .clamping(egui::SliderClamping::Edits).show_value(false)));
                if seek.changed() {
                    if seek.dragged() { self.scrub(ctx, position); } else { self.seek(ctx, position); }
                }
            });
            if monitor_transport { self.transport_bar(ui, ctx, duration); }
        }
        if empty && self.fullscreen_preview && workspace_ui::button(ui,"Exit fullscreen").clicked() {
            self.set_fullscreen(ctx,false,false);
        }
        let status = if self.pending_play { "Preparing preview audio…" }
            else if (self.awaiting_first_frame || self.awaiting_still) && self.frame.is_none() { "Updating preview…" }
            else { &self.status };
        if status.contains("FFmpeg was not found.") {
            ui.label(RichText::new(status).size(11.0).color(TEXT));
        } else if status != "Ready. Add a video to begin." {
            ui.add(egui::Label::new(RichText::new(status).size(11.0).color(TEXT)).truncate()).on_hover_text(status);
        }
    }

    pub(super) fn transport_bar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, duration: f64) {
        let show_duration = ui.available_width() >= 430.0;
        let width_id = ui.id().with(("transport_width", show_duration));
        let capsule_width = ui.data(|data| data.get_temp::<f32>(width_id))
            .unwrap_or(if show_duration { 380.0 } else { 255.0 });
        ui.horizontal(|ui| {
            if ui.available_width() > capsule_width {
                ui.add_space(((ui.available_width() - capsule_width) / 2.0 - ui.spacing().item_spacing.x).max(0.0));
            }
            let capsule = egui::Frame::new().fill(PANEL).stroke((1.0, BORDER)).corner_radius(17)
                .shadow(egui::Shadow { offset: [0, 2], blur: 6, spread: 0, color: Color32::from_black_alpha(140) })
                .inner_margin(egui::Margin::symmetric(8, 2))
                .show(ui, |ui| self.transport_capsule(ui, ctx, duration, show_duration));
            let width = capsule.response.rect.width();
            if (width - capsule_width).abs() > 0.5 {
                ui.data_mut(|data| data.insert_temp(width_id, width));
                ctx.request_repaint();
            }
        });
    }

    fn transport_capsule(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, duration: f64, show_duration: bool) {
        ui.horizontal(|ui| {
            if ui.add_enabled(duration > 0.0, workspace_ui::capsule("‹", false)).on_hover_text("Previous frame").clicked() {
                self.pause();
                self.seek(ctx, self.playhead - 1.0 / self.project.fps.max(1.0));
            }
            let active = self.wants_playback();
            if ui.add_enabled(duration > 0.0, workspace_ui::primary(if active { "Pause" } else { "Play" })
                .selected(active).min_size(egui::vec2(52.0, 23.0))).on_hover_text("Space").clicked()
            {
                self.toggle_playback(ctx);
            }
            let muted = self.audio.muted();
            let mute_label = if muted { "Unmute preview" } else { "Mute preview" };
            let (rect, mute) = ui.allocate_exact_size(egui::vec2(26.0, 23.0), egui::Sense::click());
            mute.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, muted, mute_label));
            if mute.clicked() { self.audio.set_muted(!muted); }
            ui.painter().add(workspace_ui::button_face(ui, &mute, muted, false));
            let ink = if mute.hovered() || mute.has_focus() { super::ACCENT } else { TEXT };
            let center = rect.center();
            let position = |(x, y)| center + egui::vec2(x, y);
            ui.painter().rect_filled(egui::Rect::from_min_max(position((-8., -3.)), position((-4., 3.))), 0.0, ink);
            let cone = [(-4., -3.), (1., -7.), (1., 7.), (-4., 3.)];
            ui.painter().add(egui::Shape::convex_polygon(cone.map(position).to_vec(), ink, egui::Stroke::NONE));
            if muted {
                for ends in [[(4., -3.), (9., 3.)], [(4., 3.), (9., -3.)]] {
                    ui.painter().line_segment(ends.map(position), (1.4, ink));
                }
            } else {
                ui.painter().line_segment([(4., -4.), (7., 0.)].map(position), (1.4, ink));
                ui.painter().line_segment([(7., 0.), (4., 4.)].map(position), (1.4, ink));
            }
            mute.on_hover_text(mute_label);
            if ui.add_enabled(duration > 0.0, workspace_ui::capsule("›", false)).on_hover_text("Next frame").clicked() {
                self.pause();
                self.seek(ctx, self.playhead + 1.0 / self.project.fps.max(1.0));
            }
            let time = srt::timecode(self.playhead);
            let stamp = if show_duration { format!("{time} / {}", srt::timecode(duration)) } else { time.clone() };
            let time_id = ui.id().with("jump_timecode");
            let jump = ui.add_enabled_ui(duration > 0.0, |ui| {
                crate::workspace_ui::menu_button(ui, RichText::new(stamp).monospace().size(11.0).color(TEXT), |ui| {
                    let initial = ui.data(|data| data.get_temp::<String>(time_id));
                    let first = initial.is_none();
                    let mut entry = initial.unwrap_or(time);
                    let edit = ui.add(egui::TextEdit::singleline(&mut entry).desired_width(115.0)
                        .hint_text("1:23.5"));
                    if first { edit.request_focus(); }
                    let target = srt::parse_playhead(&entry).filter(|t| *t <= duration);
                    let enter = ui.input(|input| input.key_pressed(egui::Key::Enter));
                    let go = ui.add_enabled(target.is_some(), crate::workspace_ui::action("Jump")).clicked();
                    if let Some(target) = target.filter(|_| enter || go) {
                        self.seek(ctx, target);
                        ui.close();
                    } else if target.is_none() {
                        ui.small(format!("Enter a time up to {}", srt::short_timecode(duration)));
                    }
                    ui.data_mut(|data| data.insert_temp(time_id, entry));
                }).response
            }).inner;
            if jump.clicked() { ui.data_mut(|data| data.remove::<String>(time_id)); }
            jump.on_hover_text("Jump to timecode");
            crate::workspace_ui::menu_button(ui, "Preview", |ui| {
                if crate::workspace_ui::button(ui, "Jump to start").clicked() { self.seek(ctx, 0.0); ui.close(); }
                if crate::workspace_ui::button(ui, if self.fullscreen { "Exit fullscreen" } else { "Fullscreen" }).clicked() {
                    self.set_fullscreen(ctx,!self.fullscreen,true);
                    ui.close();
                }
                let mut volume = self.audio.volume();
                if ui.add(crate::workspace_ui::compact_slider(&mut volume, 0.0..=1.0, |s| s.text("Preview volume"))).changed() {
                    self.audio.set_volume(volume);
                }
                ui.add(crate::workspace_ui::compact_slider(&mut self.preview_scale, 0.4..=1.0, |s| s.text("Preview scale")));
                if crate::workspace_ui::button(ui, "Reset preview scale").clicked() { self.preview_scale = 1.0; }
                if ui.add_enabled(!self.project.lock_lyrics, crate::workspace_ui::action("Reset caption position")).clicked() {
                    if self.project.reset_text_positions() { self.modified(ctx); }
                    ui.close();
                }
                if crate::workspace_ui::button(ui, "Keyboard shortcuts").clicked() { self.show_keys = true; ui.close(); }
            });
        });
    }
}
