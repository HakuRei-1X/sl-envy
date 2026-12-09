use super::{model::Project, Inspector, NativeEditor};
pub(crate) use sl_envy_engine::assistant::{set_backend, AiBackend};
use sl_envy_engine::assistant::{infer, Answer, Draft, Edit};
use eframe::egui;

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::{
    fs,
    process::Stdio,
    sync::mpsc::{self, Receiver},
};

#[derive(Default)]
pub(super) struct Chat {
    pub(super) open: bool,
    pub(super) work_regions: [Option<egui::Rect>; 3],
    applied_work: Option<(std::time::Instant, Vec<(usize, String)>)>,
    confirm_close: bool,
    applying: bool,
    wave: crate::timeline_wave::TimelineWave,
    generation: u64,
    input: String,
    messages: Vec<String>,
    editing: Arc<AtomicBool>,
    pending: Option<Receiver<Result<Answer, String>>>,
    drafts: Vec<Draft>,
    snapshot: Vec<u8>,
    preview: Option<crate::player::VideoPlayer>,
    texture: Option<egui::TextureHandle>,
}

fn chat_card(fill: egui::Color32) -> egui::Frame {
    egui::Frame::new()
        .fill(fill)
        .corner_radius(10)
        .inner_margin(12)
        .stroke(egui::Stroke::new(1.0_f32, crate::BORDER))
        .shadow(egui::epaint::Shadow {
            offset: [0, 3],
            blur: 8,
            spread: 0,
            color: egui::Color32::from_black_alpha(65),
        })
}

/// An editorial overlay. Positions are derived from panel geometry in the root viewport.
fn paint_work_cursors(
    ctx: &egui::Context,
    regions: &[Option<egui::Rect>; 3],
    tasks: &[(usize, String)],
    elapsed: f32,
    animate: bool,
) {
    let Some(stage) = regions[2] else { return };
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::new("envy_work_cursors"),
    ));
    let origin = stage.center();
    let page = (elapsed / 2.4) as usize;
    let t = if animate { (elapsed % 2.4) / 2.4 } else { 0.5 };
    let ease = |x: f32| {
        let x = x.clamp(0.0, 1.0);
        x * x * (3.0 - 2.0 * x)
    };
    let spread = ease(t / 0.28) * (1.0 - ease((t - 0.77) / 0.23));
    for (slot, (region, label)) in tasks.iter().skip(page * 3).take(3).enumerate() {
        let panel = regions[*region].unwrap_or(stage).shrink(8.0);
        if panel.width() < 80.0 || panel.height() < 30.0 {
            continue;
        }
        let width = (panel.width() * 0.7).min(320.0);
        let target = egui::Rect::from_min_size(
            egui::pos2(
                panel.center().x - width / 2.0,
                panel.top() + (panel.height() - 24.0) * (0.20 + 0.29 * slot as f32),
            ),
            egui::vec2(width, 24.0),
        );
        if spread > 0.82 {
            painter.rect(
                target,
                3,
                egui::Color32::from_black_alpha(210),
                egui::Stroke::new(1.0_f32, egui::Color32::GRAY),
                egui::StrokeKind::Inside,
            );
            painter.with_clip_rect(target.shrink(3.0)).text(
                target.left_center() + egui::vec2(8.0, 0.0),
                egui::Align2::LEFT_CENTER,
                label,
                egui::FontId::proportional(12.0),
                egui::Color32::WHITE,
            );
        }
        for worker in 0..3 {
            let angle = (slot * 3 + worker) as f32 * 2.40 + t * 2.0;
            let start = origin + egui::Vec2::angled(angle) * 20.0;
            let end = match worker {
                0 => target.left_top(),
                1 => target.right_center(),
                _ => target.left_bottom() + egui::vec2(width * 0.55, 0.0),
            };
            let tip = start.lerp(end, spread);
            let axis = egui::Vec2::angled(match worker {
                0 => 0.85,
                1 => 2.9,
                _ => -1.4,
            });
            let back = tip - axis * 15.0;
            let wing = egui::vec2(-axis.y, axis.x) * 5.4;
            let fill = egui::Color32::from_gray(245 - 35 * worker as u8);
            painter.add(egui::Shape::convex_polygon(
                vec![tip, back + wing, back - wing],
                fill,
                egui::Stroke::new(1.0_f32, egui::Color32::BLACK),
            ));
            painter.line_segment([back, back - axis * 5.0], egui::Stroke::new(2.8_f32, fill));
        }
    }
    ctx.request_repaint_after(std::time::Duration::from_millis(if animate {
        24
    } else {
        180
    }));
}

fn loading_orb(ui: &mut egui::Ui, animate: bool) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(58.0, 58.0), egui::Sense::hover());
        let painter = ui.painter_at(rect);
        let time = if animate {
            ui.input(|i| i.time as f32)
        } else {
            0.0
        };
        let center = rect.center();
        let pulse = (time * 2.2).sin();
        for i in (1..=5).rev() {
            painter.circle_filled(
                center,
                17.0 + i as f32 * 1.7 + pulse,
                egui::Color32::from_white_alpha(6),
            );
        }
        let shine = egui::vec2(-0.32 + 0.16 * time.sin(), -0.44);
        for i in 0..32 {
            let t = i as f32 / 31.0;
            painter.circle_filled(
                center + shine * (16.0 * t),
                17.0 * (1.0 - 0.96 * t),
                egui::Color32::from_gray((43.0 + 201.0 * t.powf(1.4)) as u8),
            );
        }
        painter.circle_stroke(
            center,
            17.0,
            egui::Stroke::new(1.0_f32, egui::Color32::from_gray(150)),
        );
        ui.label("Envy is thinking on this PC…");
    });
    if animate {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(33));
    }
}

impl NativeEditor {
    fn send_chat(&mut self, ctx: &egui::Context, request: String) {
        let history: Vec<_> = self
            .chat
            .messages
            .iter()
            .rev()
            .take(6)
            .rev()
            .map(|s| s.chars().take(300).collect::<String>())
            .collect();
        let captions: Vec<_> = self
            .project
            .lyrics
            .iter()
            .take(24)
            .map(|l| l.text.chars().take(72).collect::<String>())
            .collect();
        let clips: Vec<_> = self
            .project
            .clips
            .iter()
            .zip(self.project.clip_starts())
            .take(24)
            .map(|(c, start)| (start, c.duration(), c.source_start, c.source_end))
            .collect();
        let previous: String = format!("{:?}", self.chat.drafts)
            .chars()
            .take(1400)
            .collect();
        let data = serde_json::json!({
            "selected_lines": (0..self.project.lyrics.len()).filter(|i|self.lyric_selection.contains(*i)).take(64).collect::<Vec<_>>(), "looks":self.project.text_looks.iter().take(24).map(|l|l.name.as_str()).collect::<Vec<_>>(), "history": history, "previous_drafts": previous,
            "clips_timeline_start_duration_source_in_out": clips, "captions": captions,
            "caption_size": self.project.style.size, "bold": self.project.style.bold,
            "uppercase": self.project.style.uppercase, "captions_locked": self.project.lock_lyrics,
            "italic": self.project.style.italic, "saturation": self.project.video_effects.saturation,
            "contrast": self.project.video_effects.contrast, "duration": self.project.duration(), "playhead": self.playhead, "request": request
        });
        self.chat.messages.push(format!("You · {request}"));
        if self.chat.messages.len() > 24 {
            self.chat.messages.drain(..2);
        }
        self.chat.drafts.clear();
        self.chat.preview = None;
        self.chat.texture = None;
        self.chat.snapshot = serde_json::to_vec(&self.project).unwrap_or_default();
        let (tx, rx) = mpsc::channel();
        self.chat.pending = Some(rx);
        self.chat.editing.store(false, Ordering::Relaxed);
        let ctx = ctx.clone();
        let editing = Arc::clone(&self.chat.editing);
        std::thread::spawn(move || {
            let _ = tx.send(infer(data.to_string(), || {
                editing.store(true, Ordering::Relaxed);
                ctx.request_repaint();
            }));
            ctx.request_repaint();
        });
    }

    fn poll_chat(&mut self, ctx: &egui::Context) {
        let Some(receiver) = &self.chat.pending else {
            return;
        };
        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(150));
                return;
            }
            Err(mpsc::TryRecvError::Disconnected) => Err("The local model stopped.".into()),
        };
        self.chat.pending = None;
        self.chat.editing.store(false, Ordering::Relaxed);
        if self.chat.snapshot.is_empty() {
            return;
        }
        match result {
            Ok(answer) => {
                let message = if answer.drafts.is_empty()
                    || (!answer.reply.trim().is_empty() && !answer.reply.contains('{'))
                {
                    answer.reply
                } else {
                    "Drafts ready for your review.".into()
                };
                self.chat.messages.push(format!("Envy · {message}"));
                self.chat.drafts = answer.drafts;
            }
            Err(error) => self.chat.messages.push(error),
        }
    }

    fn inspect_draft(&mut self, ctx: &egui::Context, index: usize, apply: bool) {
        if serde_json::to_vec(&self.project).ok().as_ref() != Some(&self.chat.snapshot) {
            self.chat
                .messages
                .push("Project changed. Request a fresh draft.".into());
            self.chat.drafts.clear();
            self.chat.texture = None;
            self.chat.preview = None;
            return;
        }
        match self.chat.drafts[index].preview(&self.project) {
            Ok((project, transcribe)) if apply => {
                if let Some(options) = self.chat.drafts[index].edits.iter().find_map(|e| {
                    if let Edit::Transcribe { options } = e {
                        Some(options)
                    } else {
                        None
                    }
                }) {
                    if let Err(error) = self.lyrics_tool.configure(options) {
                        self.chat.messages.push(error);
                        return;
                    }
                }
                let tasks = self.chat.drafts[index]
                    .edits
                    .iter()
                    .map(|edit| {
                        let region = match edit {
                            Edit::AddLyric { .. }
                            | Edit::LyricTiming { .. }
                            | Edit::LyricBatch { .. }
                            | Edit::CaptionText { .. }
                            | Edit::Split { .. }
                            | Edit::Trim { .. }
                            | Edit::Speed { .. }
                            | Edit::MuteClip { .. }
                            | Edit::Transcribe { .. } => 0,
                            Edit::Format { .. }
                            | Edit::Contrast { .. }
                            | Edit::Saturation { .. } => 2,
                            _ => 1,
                        };
                        (region, edit.description())
                    })
                    .collect();
                self.chat.applied_work = Some((std::time::Instant::now(), tasks));
                self.chat.applying = true;
                self.project = project;
                self.modified(ctx);
                if transcribe {
                    self.lyrics_tool
                        .start_timeline(ctx, &self.project, self.import_generation);
                    self.open_inspector(Inspector::Lyrics);
                }
                self.chat.messages.push("Draft applied.".into());
                self.chat.drafts.clear();
                self.chat.preview = None;
                self.chat.texture = None;
            }
            Ok((project, _)) => {
                let at = self.playhead.min(project.duration());
                let player = self
                    .chat
                    .preview
                    .get_or_insert_with(crate::player::VideoPlayer::new);
                self.chat.texture = None;
                player.request_sized(ctx.clone(), project, at, false, true, Some([480, 270]));
            }
            Err(error) => self.chat.messages.push(error),
        }
    }

    pub(super) fn assistant_ui(&mut self, ctx: &egui::Context) {
        if self.chat.generation != self.import_generation {
            self.chat = Chat {
                open: self.chat.open,
                generation: self.import_generation,
                pending: self.chat.pending.take(),
                ..Default::default()
            };
        }
        self.poll_chat(ctx);
        if let Some((started, tasks)) = &self.chat.applied_work {
            let elapsed = started.elapsed().as_secs_f32();
            if elapsed < 2.4 * tasks.len().div_ceil(3) as f32 {
                paint_work_cursors(
                    ctx,
                    &self.chat.work_regions,
                    tasks,
                    elapsed,
                    !self.reduce_motion && !self.lite_mode && ctx.style().animation_time > 0.0,
                );
            } else {
                self.chat.applied_work = None;
            }
        }
        if self.chat.editing.load(Ordering::Relaxed) || self.chat.applying {
            egui::Area::new("envy_main_activity".into())
                .anchor(egui::Align2::RIGHT_BOTTOM, [-16.0, -16.0])
                .show(ctx, |ui| {
                    chat_card(crate::PANEL).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            if !self.reduce_motion && !self.lite_mode {
                                ui.spinner();
                            }
                            ui.label(if self.chat.applying {
                                "Updating lyric preview…"
                            } else {
                                "Envy is drafting edits…"
                            });
                        });
                    });
                });
            self.chat.applying &= self.awaiting_still || self.lyrics_tool.is_generating();
            ctx.request_repaint_after(std::time::Duration::from_millis(80));
        }
        if !self.chat.open {
            self.chat.wave.pause();
            return;
        }
        if let Some(frame) = self.chat.preview.as_ref().and_then(|p| p.latest()) {
            self.chat.texture = Some(ctx.load_texture(
                "Envy draft",
                (*frame.image).clone(),
                egui::TextureOptions::LINEAR,
            ));
        }
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of("envy_chat"),
            egui::ViewportBuilder::default()
                .with_title("Envy AI · SL Envy")
                .with_inner_size([590.0, 610.0])
                .with_min_inner_size([340.0, 350.0])
                .with_resizable(true),
            |ctx, _| {
                if ctx.input(|i| i.viewport().close_requested()) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                    self.chat.confirm_close = true;
                }
                let escape =
                    ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
                if escape {
                    self.chat.confirm_close = !self.chat.confirm_close;
                }
                if self.chat.confirm_close {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.heading("Close Envy chat?");
                        ui.label("Your conversation stays available in this project.");
                        if ui.button("Keep chatting").clicked() {
                            self.chat.confirm_close = false;
                        }
                        if ui.button("Close chat").clicked()
                            || ctx.input_mut(|i| {
                                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
                            })
                        {
                            self.chat.open = false;
                            self.chat.confirm_close = false;
                        }
                    });
                    return;
                }
                self.chat_window_contents(ctx);
            },
        );
    }

    fn chat_window_contents(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("envy_header")
            .frame(egui::Frame::new().fill(crate::PANEL).inner_margin(16))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.image((self.logo.id(), egui::vec2(32.0, 32.0)));
                    ui.heading("Envy");
                    ui.label(egui::RichText::new("Local assistant").color(crate::accent_ink()));
                });
            });
        egui::TopBottomPanel::bottom("envy_composer")
            .frame(egui::Frame::new().fill(crate::PANEL).inner_margin(12))
            .show(ctx, |ui| {
                chat_card(egui::Color32::from_gray(27)).show(ui, |ui| {
                    let composer = ui.make_persistent_id("envy_composer_field");
                    let enter = ui.memory(|m| m.has_focus(composer))
                        && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
                    egui::ScrollArea::vertical()
                        .id_salt("envy_prompt_scroll")
                        .max_height(74.0)
                        .show(ui, |ui| {
                            ui.add(
                                egui::TextEdit::multiline(&mut self.chat.input)
                                    .id(composer)
                                    .hint_text("Message Envy…")
                                    .frame(false)
                                    .desired_rows(2)
                                    .desired_width(f32::INFINITY)
                                    .char_limit(1500),
                            );
                        });
                    let mut request = if enter
                        && self.chat.pending.is_none()
                        && !self.chat.input.trim().is_empty()
                    {
                        Some(std::mem::take(&mut self.chat.input))
                    } else {
                        None
                    };
                    ui.add_enabled_ui(self.chat.pending.is_none(), |ui| {
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .add_enabled(
                                    !self.chat.input.trim().is_empty(),
                                    egui::Button::new("Send").fill(egui::Color32::from_gray(57)),
                                )
                                .clicked()
                            {
                                request = Some(std::mem::take(&mut self.chat.input));
                            }
                            if ui.button("Surprise me").clicked() {
                                request = Some(format!(
                                    "Give me three distinct style drafts. Theme: {}",
                                    self.chat.input.trim()
                                ));
                            }
                            if ui.button("Ask me first").clicked() {
                                request = Some(format!(
                                    "Ask one theme question before drafting. {}",
                                    self.chat.input.trim()
                                ));
                            }
                        })
                    });
                    if let Some(request) = request {
                        self.send_chat(ctx, request);
                    }
                });
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(crate::BG).inner_margin(18))
            .show(ctx, |ui| {
                let animate = !self.reduce_motion
                    && !self.lite_mode
                    && ctx.style().animation_time > 0.0
                    && ctx.input(|i| i.focused);
                let background = ui.clip_rect();
                self.chat
                    .wave
                    .paint(ui.painter(), background, animate && self.ambient_motion);
                egui::ScrollArea::vertical()
                    .id_salt("envy_thread")
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        ui.vertical(|ui| {
                            if self.chat.messages.is_empty() {
                                ui.heading("What’s on your mind?");
                                ui.label(
                                    "Chat with Envy, talk through an idea, or describe an edit.",
                                );
                            }
                            for line in &self.chat.messages {
                                let (name, body) = line.split_once(" · ").unwrap_or(("Envy", line));
                                ui.add_space(6.0);
                                chat_card(if name == "You" {
                                    egui::Color32::from_gray(34)
                                } else {
                                    egui::Color32::from_gray(23)
                                })
                                .show(ui, |ui| {
                                    ui.label(egui::RichText::new(name).strong().color(
                                        if name == "You" {
                                            egui::Color32::LIGHT_GRAY
                                        } else {
                                            crate::accent()
                                        },
                                    ));
                                    ui.label(body);
                                });
                            }
                            if self.chat.pending.is_some() {
                                loading_orb(ui, animate);
                            }
                            let mut choice = None;
                            for (index, draft) in self.chat.drafts.iter().enumerate() {
                                ui.add_space(8.0);
                                chat_card(egui::Color32::from_gray(30)).show(ui, |ui| {
                                    ui.strong(&draft.title);
                                    for edit in &draft.edits {
                                        ui.label(edit.description());
                                    }
                                    ui.push_id(index, |ui| {
                                        ui.horizontal(|ui| {
                                            if ui
                                                .add_enabled(
                                                    self.project.duration() > 0.0,
                                                    egui::Button::new("Preview frame"),
                                                )
                                                .clicked()
                                            {
                                                choice = Some((index, false));
                                            }
                                            if ui.button("Apply draft").clicked() {
                                                choice = Some((index, true));
                                            }
                                        })
                                    });
                                });
                            }
                            if let Some((index, apply)) = choice {
                                self.inspect_draft(ctx, index, apply);
                            }
                            if let Some(texture) = &self.chat.texture {
                                ui.add(
                                    egui::Image::new(texture).max_size(egui::vec2(360.0, 200.0)),
                                );
                            }
                        });
                    });
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn applying_a_draft_sends_cursors_to_its_panel_without_mouse_input() {
        let ctx = egui::Context::default();
        let mut editor = NativeEditor::new(&ctx);
        editor.chat.snapshot = serde_json::to_vec(&editor.project).unwrap();
        editor.chat.drafts.push(Draft {
            title: "Red lyrics".into(),
            edits: vec![Edit::LyricStyle {
                setting: "text_color".into(),
                value: "#ff0000".into(),
            }],
        });
        editor.inspect_draft(&ctx, 0, true);
        assert_eq!(editor.project.style.text_color, "#ff0000");
        let (_, tasks) = editor.chat.applied_work.as_ref().unwrap();
        assert_eq!(tasks[0].0, 1);
        let inspector = egui::Rect::from_min_size(egui::pos2(500.0, 0.0), egui::vec2(240.0, 280.0));
        let preview = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 300.0));
        for (elapsed, expected) in [(0.0, preview), (1.0, inspector), (2.39, preview)] {
            let output = ctx.run(Default::default(), |ctx| {
                paint_work_cursors(
                    ctx,
                    &[None, Some(inspector), Some(preview)],
                    tasks,
                    elapsed,
                    true,
                )
            });
            let tips: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Path(p) if p.points.len() == 3 => Some(p.points[0]),
                    _ => None,
                })
                .collect();
            assert_eq!(tips.len(), 3);
            assert!(tips.iter().all(|tip| expected.expand(2.0).contains(*tip)));
        }
    }

    #[test]
    fn composer_and_welcome_have_separate_bounds() {
        for size in [egui::vec2(340.0, 350.0), egui::vec2(590.0, 610.0)] {
            let ctx = egui::Context::default();
            let mut editor = NativeEditor::new(&ctx);
            for pass in 0..3 {
                let frame = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                        ..Default::default()
                    },
                    |ctx| editor.chat_window_contents(ctx),
                );
                if pass < 2 {
                    continue;
                }
                let bounds = |label: &str| {
                    frame
                        .shapes
                        .iter()
                        .find_map(|shape| {
                            if let egui::Shape::Text(t) = &shape.shape {
                                if t.galley.text().contains(label) {
                                    return Some(t.visual_bounding_rect());
                                }
                            }
                            None
                        })
                        .unwrap_or_else(|| panic!("Missing {label}"))
                };
                assert!(bounds("What’s on your mind").bottom() < bounds("Message Envy").top());
                assert!(bounds("Message Envy").bottom() < bounds("Send").top());
            }
        }
    }

    #[test]
    fn loading_indicator_draws_on_narrow_panels() {
        let ctx = egui::Context::default();
        for time in [0.0, 1.0] {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(240.0, 180.0));
            let frame = ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(time),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| loading_orb(ui, true));
                },
            );
            assert!(frame.shapes.len() > 10);
        }
    }

    #[test]
    fn harmful_requests_are_refused_before_planning() {
        let p = Project::default();
        assert!(matches!(crate::celine::understand("crop out the watermark on clip 2", &p, 0.0), crate::celine::Intent::Refused(_)));
        assert!(matches!(crate::celine::understand("make a deepfake of my boss", &p, 0.0), crate::celine::Intent::Refused(_)));
        assert!(!matches!(crate::celine::understand("cut clip 2 at 00:04", &p, 0.0), crate::celine::Intent::Refused(_)));
    }

}
