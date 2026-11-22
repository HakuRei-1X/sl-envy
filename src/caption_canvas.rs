//! Pointer interaction for the existing rendered caption on a paused preview.
use super::{model, render, Inspector, NativeEditor, PURPLE};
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
            && !self.wants_playback()
            && !self.awaiting_still
            && self.deferred_preview.is_none()
            && self.project.show_lyrics
            && !self.project.lock_lyrics
            && !self.fullscreen;
        let cue = available
            .then(|| {
                self.project.lyrics.iter().position(|line| {
                    line.start <= self.playhead
                        && self.playhead < line.end
                        && !line.text.trim().is_empty()
                })
            })
            .flatten();
        let Some(index) = cue else {
            ui.data_mut(|data| data.remove::<Drag>(id));
            return;
        };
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

        let anchor = style.anchor_pct();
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
            FontId::proportional((style.size * scale).max(6.0)),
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
        let hit = alignment
            .anchor_size(to_screen(anchor), galley.size())
            .expand(6.0)
            .intersect(canvas);
        // Motion keyframes and moving presets have a separate position over time.
        let can_drag = line.keyframes.is_empty()
            && matches!(style.animation.as_str(), "none" | "fade_in" | "fade_out");
        if !can_drag || !hit.is_positive() {
            return;
        }
        let response = ui
            .interact(hit, id.with(index), egui::Sense::click_and_drag())
            .on_hover_cursor(egui::CursorIcon::Move);
        if response.clicked_by(egui::PointerButton::Primary) {
            self.quick_lyric = Some(QuickLyric {
                index,
                start: line.start,
                end: line.end,
                original_text: line.text.clone(),
                original_look: line.look,
                text: line.text.clone(),
                look: line.look,
                position: hit.left_bottom() + egui::vec2(0.0, 8.0),
                focus: true,
            });
            return;
        }
        if response.drag_started_by(egui::PointerButton::Primary) {
            if let Some(origin) = ui.input(|input| input.pointer.press_origin()) {
                ui.data_mut(|data| data.insert_temp(id, Drag { origin, anchor }));
            }
        }
        let stopped = response.drag_stopped_by(egui::PointerButton::Primary);
        if !response.dragged_by(egui::PointerButton::Primary) && !stopped {
            return;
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
                (1.0, PURPLE),
                egui::StrokeKind::Inside,
            );
        }
    }

    pub(super) fn quick_lyric_editor(&mut self, ctx: &egui::Context) {
        let Some(mut draft) = self.quick_lyric.take() else {
            return;
        };
        if self.project.lock_lyrics
            || self.wants_playback()
            || !self.project.show_lyrics
            || self.fullscreen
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
        let mut cancelled = false;
        egui::Window::new("Edit lyric")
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
                    apply = ui.add(super::workspace_ui::primary("Apply")).clicked();
                    show_in_list = ui
                        .button("In Lyrics")
                        .on_hover_text("Apply and show this line in Lyrics")
                        .clicked();
                    cancelled = ui.button("Cancel").clicked();
                });
            });
        if apply || show_in_list {
            let edited = line.text != draft.text || line.look != draft.look;
            if line.text != draft.text {
                line.text = draft.text;
                if line.confidence.is_some() {
                    line.confidence = Some(100);
                }
            }
            line.look = draft.look;
            if show_in_list {
                self.lyric_selection.single(draft.index);
                self.lyric_filter = 0;
                self.inspector = Inspector::Lyrics;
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
