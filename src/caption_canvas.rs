//! Pointer interaction with the caption in the currently displayed preview frame.
use super::{model, render, Inspector, NativeEditor, accent};
use eframe::egui::{self, Align, Align2, FontId, Pos2, Rect, Vec2};

#[derive(Clone, Copy)]
struct Drag {
    origin: Pos2,
    anchor: [f32; 2],
}

pub(super) struct QuickLyric {
    index: usize,
    start: f64,
    end: f64,
    original_text: String,
    original_look: Option<usize>,
    edited_start: f64,
    edited_end: f64,
    text: String,
    look: Option<usize>,
    position: Pos2,
    focus: bool,
}

fn moved_anchor(anchor: [f32; 2], delta: Vec2, canvas: Vec2) -> [f32; 2] {
    let snap = |value: f32| {
        let clamped = value.clamp(0.0, 100.0);
        if (clamped - 50.0).abs() < 1.5 {
            50.0
        } else {
            (clamped * 10.0).round() / 10.0
        }
    };
    [
        snap(anchor[0] + delta.x * 100.0 / canvas.x),
        snap(anchor[1] + delta.y * 100.0 / canvas.y),
    ]
}

impl NativeEditor {
    pub(super) fn caption_canvas(&mut self, ui: &egui::Ui, screen: Rect) {
        let id = ui.id().with("caption_canvas");
        let available = self.quick_lyric.is_none()
            && self.project.show_lyrics
            && !self.project.lock_lyrics;
        if !available {
            ui.data_mut(|data| data.remove::<Drag>(id));
            return;
        }
        let cues: Vec<_> = self.project.lyrics.iter().enumerate().filter_map(|(index,line)|
            (line.start <= self.frame_at && self.frame_at < line.end && !line.text.trim().is_empty())
                .then_some(index)).collect();
        for index in cues.into_iter().rev() {
        let line = &self.project.lyrics[index];
        let style = self.project.lyric_style(line);

        let scale = (screen.width() / self.project.export_width.max(1) as f32)
            .min(screen.height() / self.project.export_height.max(1) as f32);
        let canvas = Rect::from_center_size(
            screen.center(),
            egui::vec2(
                self.project.export_width as f32 * scale,
                self.project.export_height as f32 * scale,
            ),
        );
        if !canvas.is_positive() {
            return;
        }

        let mut anchor = style.anchor_pct();
        let elapsed = (self.frame_at-line.start).max(0.0);
        let duration = (line.end-line.start).max(0.01);
        let enter = f64::from(style.animation_seconds.clamp(0.1,3.0)).min(duration/2.0).max(0.001);
        let phase = (elapsed/enter).clamp(0.0,1.0) as f32;
        let progress = (elapsed/duration).clamp(0.0,1.0) as f32;
        let mut text_scale = 1.0;
        let mut rotation = 0.0_f32;
        if let Some(pose) = crate::keyframe::pose(line,elapsed) {
            anchor = [pose.x_pct,pose.y_pct];
            text_scale = pose.scale_pct/100.0;
            rotation = pose.rotation_deg.to_radians();
        } else {
            match style.animation.as_str() {
                "rise" => anchor[1] += 100.0/9.0*(1.0-phase),
                "slide_left" => anchor[0] += 100.0/6.0*(1.0-phase),
                "slide_right" => anchor[0] -= 100.0/6.0*(1.0-phase),
                "float" => anchor[1] += 100.0/45.0*(1.0-2.0*progress),
                "drift_left" => anchor[0] += 100.0/24.0*(1.0-2.0*progress),
                "drift_right" => anchor[0] -= 100.0/24.0*(1.0-2.0*progress),
                "exit_up" => anchor[1] -= 100.0/9.0*((elapsed-duration+enter)/enter).clamp(0.0,1.0) as f32,
                "pop" => text_scale=0.65+0.35*phase,
                "zoom_out" => text_scale=1.25-0.25*phase,
                _ => {}
            }
        }
        let to_screen = |p: [f32; 2]| {
            canvas.min
                + egui::vec2(
                    canvas.width() * p[0] / 100.0,
                    canvas.height() * p[1] / 100.0,
                )
        };
        let text = if style.uppercase {
            line.text.to_uppercase()
        } else {
            line.text.clone()
        };
        let rows = render::lyric_rows(&text, &style.layout).replace(r"\N", "\n");
        let galley = ui.painter().layout(
            rows,
            FontId::proportional((style.size * scale * text_scale).max(6.0)),
            egui::Color32::WHITE,
            canvas.width() * 0.9,
        );
        let alignment = Align2([
            match style.horizontal {
                model::HorizontalPosition::Left => Align::Min,
                model::HorizontalPosition::Center => Align::Center,
                model::HorizontalPosition::Right => Align::Max,
            },
            match style.vertical_position() {
                model::VerticalPosition::Top => Align::Min,
                model::VerticalPosition::Middle => Align::Center,
                model::VerticalPosition::Bottom => Align::Max,
            },
        ]);
        let bounds = alignment.anchor_size(to_screen(anchor), galley.size());
        let mut hit = Rect::NOTHING;
        for point in [bounds.left_top(),bounds.right_top(),bounds.right_bottom(),bounds.left_bottom()] {
            let delta = point-to_screen(anchor);
            let (sin,cos) = rotation.sin_cos();
            hit.extend_with(to_screen(anchor)+egui::vec2(delta.x*cos-delta.y*sin,delta.x*sin+delta.y*cos));
        }
        let hit = hit
            .expand(6.0)
            .intersect(canvas);
        // Motion keyframes and moving presets have a separate position over time.
        let can_drag = line.keyframes.is_empty()
            && matches!(style.animation.as_str(), "none" | "fade_in" | "fade_out")
            && !self.wants_playback() && !self.awaiting_still && self.deferred_preview.is_none();
        if !hit.is_positive() { continue; }
        let response = ui
            .interact(hit, id.with(index), if can_drag {egui::Sense::click_and_drag()} else {egui::Sense::click()})
            .on_hover_cursor(if can_drag {egui::CursorIcon::Move} else {egui::CursorIcon::PointingHand});
        if response.hovered() {
            ui.painter().rect_stroke(hit,3.0,(1.0,accent().gamma_multiply(0.65)),egui::StrokeKind::Inside);
        }
        if response.clicked() || response.secondary_clicked() {
            let draft = QuickLyric {
                index,
                start: line.start,
                end: line.end,
                edited_start: line.start,
                edited_end: line.end,
                original_text: line.text.clone(),
                original_look: line.look,
                text: line.text.clone(),
                look: line.look,
                position: hit.left_bottom() + egui::vec2(0.0, 8.0),
                focus: true,
            };
            self.pause();
            self.playhead = self.frame_at;
            self.lyric_selection.single(index);
            self.lyric_filter = 0;
            self.lyric_scroll_to = Some(index);
            self.quick_lyric = Some(draft);
            return;
        }
        if !can_drag { continue; }
        if response.drag_started_by(egui::PointerButton::Primary) {
            if let Some(origin) = ui.input(|input| input.pointer.press_origin()) {
                ui.data_mut(|data| data.insert_temp(id, Drag { origin, anchor }));
            }
        }
        let stopped = response.drag_stopped_by(egui::PointerButton::Primary);
        if !response.dragged_by(egui::PointerButton::Primary) && !stopped {
            continue;
        }
        let Some(drag) = ui.data(|data| data.get_temp::<Drag>(id)) else {
            return;
        };
        let Some(pointer) = ui.input(|input| input.pointer.interact_pos()) else {
            return;
        };
        let next = moved_anchor(drag.anchor, pointer - drag.origin, canvas.size());
        if stopped {
            ui.data_mut(|data| data.remove::<Drag>(id));
            if next != drag.anchor {
                let line = &mut self.project.lyrics[index];
                if line.look_overrides.anchor.is_some() {
                    line.look_overrides.anchor = Some(model::TextAnchor::Custom(next));
                } else if let Some(look) =
                    line.look.and_then(|i| self.project.text_looks.get_mut(i))
                {
                    look.settings.anchor = Some(model::TextAnchor::Custom(next));
                } else {
                    self.project.style.text_position_pct = Some(next);
                }
                self.modified(ui.ctx());
            }
        } else {
            ui.painter().rect_stroke(
                hit.translate(to_screen(next) - to_screen(drag.anchor))
                    .intersect(canvas),
                5.0,
                (1.0, crate::accent_ink()),
                egui::StrokeKind::Inside,
            );
        }
        }
    }

    pub(super) fn quick_lyric_editor(&mut self, ctx: &egui::Context) {
        let Some(mut draft) = self.quick_lyric.take() else {
            return;
        };
        if self.project.lock_lyrics
            || self.wants_playback()
            || !self.project.show_lyrics
        {
            return;
        }
        let Some(line) = self.project.lyrics.get_mut(draft.index) else {
            return;
        };
        if line.start != draft.start
            || line.end != draft.end
            || line.text != draft.original_text
            || line.look != draft.original_look
            || draft
                .look
                .is_some_and(|i| i >= self.project.text_looks.len())
        {
            return;
        }

        let mut open = true;
        let mut apply = false;
        let mut show_in_list = false;
        let mut show_style = false;
        let mut cancelled = false;
        egui::Window::new("Lyric settings")
            .id(egui::Id::new("quick_lyric_editor"))
            .open(&mut open)
            .fixed_pos(draft.position)
            .constrain(true)
            .resizable(false)
            .collapsible(false)
            .show(ctx, |ui| {
                ui.set_width(300.0);
                let text = ui.add(
                    egui::TextEdit::multiline(&mut draft.text)
                        .id_salt(("quick_lyric_text", draft.index))
                        .desired_rows(3)
                        .desired_width(f32::INFINITY)
                        .hint_text("Lyric text"),
                );
                if std::mem::take(&mut draft.focus) {
                    text.request_focus();
                }
                super::style_panel::look_picker(
                    ui,
                    "quick_lyric_look",
                    &mut draft.look,
                    &self.project.text_looks,
                );
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut draft.edited_start).range(0.0..=36000.0)
                        .speed(0.01).prefix("Start ").suffix(" s"));
                    ui.add(egui::DragValue::new(&mut draft.edited_end).range(draft.edited_start+0.05..=36000.05)
                        .speed(0.01).prefix("End ").suffix(" s"));
                });
                draft.edited_end = draft.edited_end.max(draft.edited_start+0.05);
                ui.horizontal(|ui| {
                    apply = ui.add(super::workspace_ui::primary("Apply")).clicked();
                    show_in_list = crate::workspace_ui::button(ui, "In Lyrics")
                        .on_hover_text("Apply and show this line in Lyrics")
                        .clicked();
                    show_style = crate::workspace_ui::button(ui,"Style & motion").clicked();
                    cancelled = crate::workspace_ui::button(ui, "Cancel").clicked();
                });
            });
        if apply || show_in_list || show_style {
            let edited = line.text != draft.text || line.look != draft.look
                || line.start != draft.edited_start || line.end != draft.edited_end;
            line.start = draft.edited_start;
            line.end = draft.edited_end;
            if line.text != draft.text {
                line.text = draft.text;
                line.reviewed = false;
            }
            line.look = draft.look;
            if show_in_list || show_style {
                self.lyric_selection.single(draft.index);
                self.lyric_filter = 0;
                self.inspector = if show_style {Inspector::Style} else {Inspector::Lyrics};
                self.editing_look = None;
                if self.fullscreen_preview { self.set_fullscreen(ctx,false,false); }
                self.focus_preview = false;
                self.show_inspector = true;
            }
            if edited {
                self.modified(ctx);
            }
        } else if open && !cancelled {
            self.quick_lyric = Some(draft);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_mouse_buttons_open_settings_for_the_displayed_lyric_during_playback() {
        for button in [egui::PointerButton::Primary,egui::PointerButton::Secondary] {
            let ctx=egui::Context::default();
            let mut editor=NativeEditor::new(&ctx);
            editor.project=serde_json::from_value(serde_json::json!({
                "export_width":400,"export_height":200,
                "style":{"center":true,"size":32,"animation":"float"},
                "lyrics":[{"start":0.0,"end":1.0,"text":"CLICK ME"},
                    {"start":1.0,"end":2.0,"text":"NEXT"}]
            })).unwrap();
            editor.frame_at=0.5;
            editor.playhead=1.5;
            editor.playing=true;
            editor.played_from=1.5;
            let screen=Rect::from_min_size(Pos2::ZERO,egui::vec2(400.0,200.0));
            let pos=screen.center();
            for pressed in [None,Some(true),Some(false)] {
                let mut events=vec![egui::Event::PointerMoved(pos)];
                if let Some(pressed)=pressed {events.push(egui::Event::PointerButton {
                    pos,button,pressed,modifiers:Default::default()
                });}
                let _=ctx.run(egui::RawInput {screen_rect:Some(screen),events,..Default::default()},|ctx| {
                    egui::CentralPanel::default().show(ctx,|ui|editor.caption_canvas(ui,screen));
                });
            }
            assert_eq!(editor.quick_lyric.as_ref().map(|draft|draft.index),Some(0));
            assert_eq!(editor.lyric_selection.active,Some(0));
            assert_eq!(editor.playhead,0.5);
            assert!(!editor.wants_playback());
        }
    }

    #[test]
    fn caption_drag_snaps_and_stays_in_the_picture() {
        let canvas = egui::vec2(400.0, 200.0);
        assert_eq!(
            moved_anchor([40.0, 50.0], egui::vec2(36.0, -150.0), canvas),
            [50.0, 0.0]
        );
        assert_eq!(
            moved_anchor([20.0, 70.0], egui::vec2(-200.0, 13.0), canvas),
            [0.0, 76.5]
        );
    }
}
