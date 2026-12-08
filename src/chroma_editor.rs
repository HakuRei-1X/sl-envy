use super::{model::Project, workspace_ui, NativeEditor};
use eframe::egui;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum KeyView { Source, Matte, Start, End, Trace }

impl KeyView {
    fn edits_mask(self) -> bool { matches!(self, Self::Start | Self::End | Self::Trace) }
}

impl NativeEditor {
    pub(super) fn chroma_controls(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) -> bool {
        let Some(index) = self.selected_clip.filter(|&index| index < self.project.clips.len()) else {
            ui.small("Select a video clip to use Chroma Key.");
            return false;
        };
        let mut changed = self.gameplay_controls(ui, index);
        ui.separator();
        let mut view = self.key_view;
        let clip = &mut self.project.clips[index];
        ui.heading("Foreground isolation");
        ui.group(|ui| {
            ui.small(&clip.name);
            let mut enabled = clip.chroma_key.is_some();
            if ui.checkbox(&mut enabled, "Isolate this clip").changed() {
                clip.chroma_key = enabled.then(Default::default);
                view = None;
                changed = true;
            }
            if let Some(key) = &mut clip.chroma_key {
                changed |= ui.checkbox(&mut key.lyric_depth_only, "Keep original picture · mask lyrics only").changed();
                ui.label("Isolate");
                changed |= ui.checkbox(&mut key.use_color, "Remove a background color").changed();
                if !key.use_color && view == Some((index, KeyView::Source)) { view = None; }
                if key.use_color {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Key color");
                    changed |= ui.color_edit_button_srgb(&mut key.color).changed();
                    for (label, color) in [("Green", [0, 255, 0]), ("Blue", [0, 0, 255])] {
                        if workspace_ui::button(ui, label).clicked() {
                            key.color = color;
                            changed = true;
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Keyer");
                    for (value, label, tip) in [(1u8, "Chroma", "Keys the screen colour in YUV. Best for green and blue screens with uneven lighting."),
                        (0, "RGB", "The original RGB-distance keyer.")] {
                        if ui.add(workspace_ui::option_button(key.algorithm == value, label)).on_hover_text(tip).clicked() && key.algorithm != value {
                            key.algorithm = value;
                            changed = true;
                        }
                    }
                });
                changed |= ui.add(workspace_ui::compact_slider(&mut key.tolerance, 0.001..=1.0, |s| s.text("Tolerance"))).changed();
                changed |= ui.add(workspace_ui::compact_slider(&mut key.softness, 0.0..=1.0, |s| s.text("Edge softness"))).changed();
                if key.color[1].max(key.color[2]) > key.color[0] && key.color[1] != key.color[2] {
                    changed |= ui.add(workspace_ui::compact_slider(&mut key.spill, 0.0..=1.0, |s| s.text("Spill suppression"))).changed();
                }
                ui.label(egui::RichText::new("Matte refinement").size(11.0).color(crate::TEXT_DIM));
                changed |= ui.add(workspace_ui::compact_slider(&mut key.choke, 0.0..=12.0, |s| s.text("Choke (px)").step_by(1.0))).changed();
                changed |= ui.add(workspace_ui::compact_slider(&mut key.feather, 0.0..=20.0, |s| s.text("Feather (px)"))).changed();
                if workspace_ui::small_button(ui, "Auto-tune for screen")
                    .on_hover_text("Sensible starting values for a green or blue screen").clicked() {
                    key.algorithm = 1;
                    key.tolerance = 0.22;
                    key.softness = 0.10;
                    key.spill = 0.6;
                    key.choke = 1.0;
                    key.feather = 1.2;
                    changed = true;
                }
                }
                let mut mask_enabled = key.mask.is_some();
                if ui.checkbox(&mut mask_enabled, "Limit foreground with a mask").changed() {
                    key.mask = mask_enabled.then(Default::default);
                    view = None;
                    changed = true;
                }
                if let Some(mask) = &mut key.mask {
                    ui.small("For gameplay or a character on a busy background, trace the silhouette in the monitor.");
                    ui.horizontal_wrapped(|ui| {
                        if workspace_ui::button(ui, "Draw start bounds").clicked() { view = Some((index, KeyView::Start)); }
                        if workspace_ui::button(ui, "Trace outline").clicked() { view = Some((index, KeyView::Trace)); }
                        if !mask.outline.is_empty() && workspace_ui::button(ui, "Use rectangle").clicked() {
                            mask.outline.clear();
                            view = None;
                            changed = true;
                        }
                    });
                    changed |= mask_bounds(ui, "Start bounds", &mut mask.start);
                    let mut animated = mask.end.is_some();
                    if ui.checkbox(&mut animated, "Animate to end bounds").changed() {
                        mask.end = animated.then_some(mask.start);
                        if !animated && view == Some((index, KeyView::End)) { view = None; }
                        changed = true;
                    }
                    if let Some(end) = &mut mask.end {
                        if workspace_ui::button(ui, "Draw end bounds").clicked() { view = Some((index, KeyView::End)); }
                        changed |= mask_bounds(ui, "End bounds", end);
                    }
                    if let Some((_, mode)) = view.filter(|(_, mode)| mode.edits_mask()) {
                        if mode == KeyView::Trace {
                            ui.small("Click around the subject on its first frame. Finishing replaces the start bounds and clears the end bounds.");
                            ui.horizontal_wrapped(|ui| {
                                if ui.add_enabled(!self.mask_points.is_empty(), egui::Button::new("Undo point")).clicked() { self.mask_points.pop(); }
                                if ui.add_enabled(self.mask_points.len() >= 3, egui::Button::new("Finish outline")).clicked() {
                                    if let Some((bounds, outline)) = normalize_outline(&self.mask_points) {
                                        mask.start = bounds;
                                        mask.outline = outline;
                                        mask.end = None;
                                        view = None;
                                        changed = true;
                                    }
                                }
                            });
                        } else {
                            ui.small("Drag from one corner to the opposite corner in the program monitor.");
                        }
                        if workspace_ui::button(ui, "Cancel drawing").clicked() { view = None; }
                    }
                    let mut feather = mask.feather * 100.0;
                    if ui.add(workspace_ui::compact_slider(&mut feather, 0.0..=20.0, |s| s.text("Feather").suffix("%"))).changed() {
                        mask.feather = feather / 100.0;
                        changed = true;
                    }
                }
                ui.separator();
                ui.label("Check the matte");
                ui.horizontal_wrapped(|ui| {
                    for (mode, label) in [(None, "Composite"), (Some(KeyView::Source), "Pick color"), (Some(KeyView::Matte), "Matte")] {
                        let target = mode.map(|mode| (index, mode));
                        if ui.add_enabled(mode != Some(KeyView::Source) || key.use_color,
                            workspace_ui::option_button(view == target, label)).clicked() { view = target; }
                    }
                });
                ui.small("White stays visible. Black shows the video underneath.");
                ui.separator();
                ui.label("Layer over another video");
                ui.small("Overlap this clip with a background on a lower video track. V1 is the front track.");
            }
        });
        if view != self.key_view {
            self.mask_points.clear();
            self.pause();
            self.key_view = view;
            if view.is_some() {
                let start = self.project.clip_starts().nth(index).unwrap();
                let end = start + self.project.clips[index].duration();
                match view.map(|(_, mode)| mode) {
                    Some(KeyView::End) => self.playhead = (end - 1.0 / self.project.fps.max(1.0)).max(start),
                    Some(KeyView::Start | KeyView::Trace) => self.playhead = start,
                    _ if !(start..end).contains(&self.playhead) => self.playhead = start,
                    _ => {}
                }
            }
            self.request_frame(ctx);
        }
        changed
    }

    pub(super) fn key_preview_project(&mut self) -> Option<Project> {
        self.key_pixels = None;
        let (index, mode) = self.key_view?;
        let mut clip = self.project.clips.get(index)?.clone();
        let start = self.project.clip_starts().nth(index)?;
        if !(start..start + clip.duration()).contains(&self.preview_time()) {
            self.key_view = None;
            return None;
        }
        clip.timeline_start = Some(start);
        if mode != KeyView::Matte { clip.chroma_key = None; clip.fade_in = 0.0; clip.fade_out = 0.0; }
        else { clip.chroma_key.as_mut()?.matte_preview = true; }
        Some(Project { clips: vec![clip], fps: self.project.fps, slows: self.project.slows.clone(),
            slow_mode: self.project.slow_mode.clone(), motion_blur: self.project.motion_blur,
            motion_samples: self.project.motion_samples, shutter_angle: self.project.shutter_angle,
            smooth_shutter: self.project.smooth_shutter, export_width: self.project.export_width,
            export_height: self.project.export_height, ..Project::default() })
    }

    pub(super) fn key_monitor_input(&mut self, ui: &egui::Ui, screen: egui::Rect, stage: egui::Rect) -> bool {
        let Some((index, mode)) = self.key_view else { return false; };
        if mode == KeyView::Matte { return true; }
        let visible = screen.intersect(stage).intersect(ui.clip_rect());
        if mode.edits_mask() {
            let Some(mask) = self.project.clips.get_mut(index)
                .and_then(|clip| clip.chroma_key.as_mut()).and_then(|key| key.mask.as_mut()) else { return true; };
            if self.still_target.is_some() || self.key_pixels.is_none() { return true; }
            let trace = mode == KeyView::Trace;
            let sense = if trace { egui::Sense::click() } else { egui::Sense::drag() };
            let response = ui.interact(visible, ui.id().with("foreground_mask"), sense)
                .on_hover_cursor(egui::CursorIcon::Crosshair);
            let point = |pos: egui::Pos2| {
                let pos = visible.clamp(pos);
                [((pos.x - screen.left()) / screen.width()) as f64, ((pos.y - screen.top()) / screen.height()) as f64]
            };
            let position = |p: [f64; 2]| screen.min + screen.size() * egui::vec2(p[0] as f32, p[1] as f32);
            let painter = ui.painter_at(visible);
            let stroke = egui::Stroke::new(2.0_f32, egui::Color32::YELLOW);
            if trace {
                if response.clicked() {
                    if let Some(pos) = response.interact_pointer_pos() { self.mask_points.push(point(pos)); }
                }
                for pair in self.mask_points.windows(2) {
                    painter.line_segment([position(pair[0]), position(pair[1])], stroke);
                }
                for &p in &self.mask_points { painter.circle_filled(position(p), 3.0, stroke.color); }
                if let (Some(&last), Some(pos)) = (self.mask_points.last(), response.hover_pos()) {
                    painter.line_segment([position(last), pos], stroke);
                }
            } else {
                if response.drag_started() {
                    self.mask_points.clear();
                    if let Some(pos) = ui.input(|i| i.pointer.press_origin()) { self.mask_points.push(point(pos)); }
                }
                let drag = self.mask_points.first().zip(response.interact_pointer_pos()).map(|(&a, pos)| {
                    let b = point(pos);
                    [a[0].min(b[0]), a[1].min(b[1]), a[0].max(b[0]), a[1].max(b[1])]
                });
                let bounds = if mode == KeyView::End { mask.end.as_mut() } else { Some(&mut mask.start) };
                if let Some(bounds) = bounds {
                    let [l,t,r,b] = drag.unwrap_or(*bounds);
                    let rect = egui::Rect::from_two_pos(position([l,t]), position([r,b]));
                    painter.rect_stroke(rect, 0, stroke, egui::StrokeKind::Inside);
                    if mask.outline.len() >= 3 {
                        let vertices = mask.outline.iter().map(|&[x, y]| {
                            rect.min + rect.size() * egui::vec2(x as f32, y as f32)
                        }).collect();
                        painter.add(egui::Shape::closed_line(vertices, stroke));
                    }
                    if response.drag_stopped() {
                        self.mask_points.clear();
                        if drag.is_some() && rect.width().min(rect.height()) >= 2.0 {
                            *bounds = [l,t,r,b];
                            self.key_view = None;
                            self.modified(ui.ctx());
                        }
                    }
                }
            }
            return true;
        }
        let response = ui.interact(visible, ui.id().with("chroma_sampler"), egui::Sense::click())
            .on_hover_cursor(egui::CursorIcon::Crosshair).on_hover_text("Click the background to sample its color.");
        if response.clicked() && self.still_target.is_none() {
            if let (Some(pos), Some(image), Some(key)) = (response.interact_pointer_pos(), &self.key_pixels,
                self.project.clips.get_mut(index).and_then(|clip| clip.chroma_key.as_mut()))
            {
                let x = (((pos.x - screen.left()) / screen.width()) * image.size[0] as f32) as usize;
                let y = (((pos.y - screen.top()) / screen.height()) * image.size[1] as f32) as usize;
                let pixel = image.pixels[y.min(image.size[1] - 1) * image.size[0] + x.min(image.size[0] - 1)];
                key.color = [pixel.r(), pixel.g(), pixel.b()];
                self.key_view = None;
                self.modified(ui.ctx());
            }
        }
        true
    }
}

fn mask_bounds(ui: &mut egui::Ui, label: &str, bounds: &mut [f64; 4]) -> bool {
    let mut changed = false;
    ui.collapsing(label, |ui| {
        for (i, name) in ["Left", "Top", "Right", "Bottom"].into_iter().enumerate() {
            let mut percent = bounds[i] * 100.0;
            if ui.add(workspace_ui::compact_slider(&mut percent, 0.0..=100.0, |s| s.text(name).suffix("%"))).changed() {
                bounds[i] = percent / 100.0;
                changed = true;
            }
        }
    });
    changed
}

fn normalize_outline(points: &[[f64; 2]]) -> Option<([f64; 4], Vec<[f64; 2]>)> {
    let mut bounds = [1.0_f64, 1.0_f64, 0.0_f64, 0.0_f64];
    for &[x, y] in points {
        bounds = [bounds[0].min(x), bounds[1].min(y), bounds[2].max(x), bounds[3].max(y)];
    }
    let [left, top, right, bottom] = bounds;
    if points.len() < 3 || left >= right || top >= bottom { return None; }
    let outline = points.iter().map(|[x, y]| [(x-left)/(right-left), (y-top)/(bottom-top)]).collect();
    Some((bounds, outline))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drawing_backwards_clamps_to_the_visible_monitor_and_preserves_start() {
        let ctx = egui::Context::default();
        let mut editor = NativeEditor::new(&ctx);
        editor.project = serde_json::from_value(serde_json::json!({
            "clips": [{"path":"mask-test", "name":"clip", "source_start":0.0, "source_end":0.0,
                "fps":30.0, "height":100, "width":200, "has_audio":false,
                "chroma_key":{"mask":{"end":[0.0,0.0,1.0,1.0]}}}]
        })).unwrap();
        editor.key_view = Some((0, KeyView::End));
        editor.key_pixels = Some(std::sync::Arc::new(egui::ColorImage::filled([2,2], egui::Color32::WHITE)));
        let screen = egui::Rect::from_min_size(egui::pos2(20.0, 20.0), egui::vec2(200.0, 100.0));
        let stage = screen.with_min_x(40.0);
        let mut frame = |events| {
            let _ = ctx.run(egui::RawInput {events, ..Default::default()}, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| { editor.key_monitor_input(ui, screen, stage); });
            });
        };
        let from = egui::pos2(180.0, 95.0);
        let to = egui::pos2(25.0, 45.0);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default()
        };
        frame(vec![]);
        frame(vec![egui::Event::PointerMoved(from), button(from, true)]);
        frame(vec![egui::Event::PointerMoved(to)]);
        frame(vec![button(to, false)]);
        assert!(editor.key_view.is_none());
        let mask = editor.project.clips[0].chroma_key.as_ref().unwrap().mask.as_ref().unwrap();
        assert_eq!(mask.start, [0.15, 0.15, 0.85, 0.85]);
        for (value, target) in mask.end.unwrap().into_iter().zip([0.1,0.25,0.8,0.75]) {
            assert!((value - target).abs() < 1e-6);
        }
    }

    #[test]
    fn traced_vertices_are_relative_to_their_animated_bounds() {
        let (bounds, vertices) = normalize_outline(&[[0.25,0.25],[0.5,0.75],[0.75,0.25]]).unwrap();
        assert_eq!(bounds, [0.25,0.25,0.75,0.75]);
        assert_eq!(vertices, [[0.0,0.0],[0.5,1.0],[1.0,0.0]]);
        assert!(normalize_outline(&[[0.0,0.0],[0.0,0.3],[0.0,0.8]]).is_none());
    }
}
