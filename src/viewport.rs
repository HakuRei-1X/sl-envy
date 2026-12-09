use eframe::egui::{self, Color32};
use std::time::{Duration, Instant};

pub struct TimelineView {
    zoom: f64,
    left: f64,
    pub(crate) follow: bool,
    pub snap: bool,
    hold_until: Instant,
}

impl Default for TimelineView {
    fn default() -> Self {
        Self { zoom: 1.0, left: 0.0, follow: true, snap: true, hold_until: Instant::now() }
    }
}

impl TimelineView {
    pub fn fit(&mut self){self.zoom_at(1.0,0.0);}

    fn set_left(&mut self, left: f64) {
        self.left = left.clamp(0.0, (1.0 - 1.0 / self.zoom).max(0.0));
    }

    fn hold(&mut self) { self.hold_until = Instant::now() + Duration::from_millis(1800); }

    fn zoom_at(&mut self, zoom: f64, anchor: f64) {
        let screen = ((anchor - self.left) * self.zoom).clamp(0.0, 1.0);
        self.zoom = zoom.clamp(0.8, 60.0);
        self.set_left(anchor - screen / self.zoom);
        self.hold();
    }

    /// Snap and Follow toggles. The reference places them (after the Spacing slider) before the zoom group.
    pub fn snap_control(&mut self, ui: &mut egui::Ui) {
        crate::workspace_ui::toggle(ui, &mut self.snap, "Snap").on_hover_text("Snap timeline items to nearby edges and 30-second marks. Hold Alt while dragging to bypass.");
    }

    pub fn follow_control(&mut self, ui: &mut egui::Ui) {
        crate::workspace_ui::toggle(ui, &mut self.follow, "Follow").on_hover_text("Keep the playhead in view while playing.");
    }

    pub fn controls(&mut self, ui: &mut egui::Ui, playhead: f64) {
        ui.small("Zoom");
        let mut zoom = self.zoom;
        if crate::workspace_ui::small_button(ui, "−").clicked() { zoom /= 1.5; }
        ui.scope(|ui| {
            ui.spacing_mut().slider_width = 64.0;
            ui.add(crate::workspace_ui::compact_slider(&mut zoom, 0.8..=60.0, |s| s.logarithmic(true).show_value(false)))
                .on_hover_text(format!("Timeline zoom ({zoom:.1}×)"));
        });
        if crate::workspace_ui::small_button(ui, "+").clicked() { zoom *= 1.5; }
        if crate::workspace_ui::small_button(ui, "Fit").clicked() { zoom = 1.0; }
        if !ui.ctx().wants_keyboard_input() {
            ui.input(|i| {
                if i.modifiers.command || i.modifiers.alt { return; }
                if i.key_pressed(egui::Key::Equals) || i.key_pressed(egui::Key::Plus) { zoom *= 1.4; }
                if i.key_pressed(egui::Key::Minus) { zoom /= 1.4; }
                if i.key_pressed(egui::Key::Num0) { zoom = 1.0; }
            });
        }
        if zoom != self.zoom {
            let anchor = if (self.left..self.left + 1.0/self.zoom).contains(&playhead) {
                playhead
            } else { self.left + 0.5/self.zoom };
            self.zoom_at(zoom, anchor);
        }
    }

    pub fn overview(&mut self, ui: &mut egui::Ui, playhead: f64, project:&crate::model::Project, strips: &crate::filmstrip::Filmstrips, frame: Option<&egui::TextureHandle>) -> (Color32, Option<(f64, bool)>) {
        let duration = project.full_duration().max(0.001);
        let at = (playhead * duration).min((duration - 0.000001).max(0.0));
        let active = project.clip_at(at).filter(|_| project.show_video);
        let active_color = active.and_then(|(i, _)| project.clips[i].timeline_color)
            .or_else(|| (project.show_audio && !project.mute_audio).then(|| project.audio_tracks.iter().rev().find(|track|
                !track.muted && track.range(duration).is_some_and(|(a,b)| a <= at && at < b)
            ).and_then(|track| track.timeline_color)).flatten())
            .or(project.song_color.filter(|_| project.song.is_some() && project.show_audio && !project.mute_audio));
        let color = active_color.map_or(Color32::from_gray(160), |rgb| media_color(Some(rgb)));
        let [r,g,b] = [color.r(),color.g(),color.b()];
        let blend = |key, v:u8| ui.ctx().animate_value_with_time(ui.id().with(key), v as f32, 0.35).round() as u8;
        let color = Color32::from_rgb(blend("overview_red",r),blend("overview_green",g),blend("overview_blue",b));
        let (live, _) = ui.allocate_exact_size(egui::vec2(60.0, 34.0), egui::Sense::hover());
        ui.painter().rect_filled(live, 2, Color32::BLACK);
        if let Some(frame) = frame {
            let factor = (live.width() / frame.size_vec2().x).min(live.height() / frame.size_vec2().y);
            ui.painter().image(frame.id(), egui::Rect::from_center_size(live.center(),frame.size_vec2()*factor),
                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0,1.0)),Color32::WHITE);
        }
        ui.painter().rect_stroke(live, 2, (2.0,color), egui::StrokeKind::Inside);
        let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 34.0), egui::Sense::click_and_drag());
        let x = |t: f64| rect.left() + rect.width() * t as f32;
        if self.zoom > 1.0 && response.is_pointer_button_down_on() {
            if let Some(pos) = response.interact_pointer_pos() {
                let fraction = (pos.x - rect.left()) as f64 / rect.width().max(1.0) as f64;
                let offset_id = response.id.with("grab");
                let offset = ui.data_mut(|data| *data.get_temp_mut_or_insert_with(offset_id, || {
                    if (self.left..=self.left + 1.0/self.zoom).contains(&fraction) { fraction-self.left } else { 0.5/self.zoom }
                }));
                self.set_left(fraction-offset);
                self.hold();
            }
        } else { ui.data_mut(|data| data.remove::<f64>(response.id.with("grab"))); }
        ui.painter().rect_filled(rect, 2.0, crate::BG);
        let window = egui::Rect::from_x_y_ranges(x(self.left)..=x((self.left+1.0/self.zoom).min(1.0)), rect.y_range());
        for (i,t) in project.paint_order().into_iter().filter(|_| project.show_video) {
            let c = &project.clips[i];
            let piece=egui::Rect::from_x_y_ranges(x(t/duration)..=x((t+c.duration())/duration),rect.shrink(3.0).y_range());
            ui.painter().rect_filled(piece,1,crate::BORDER);
            strips.paint(ui.painter(), c, piece, 220);
            let band = egui::Rect::from_min_max(egui::pos2(piece.left(),piece.bottom()-3.0),piece.max);
            ui.painter().rect_filled(band, 0, media_color(c.timeline_color));
            ui.painter().vline(piece.left(),piece.y_range(),(1.0,Color32::from_gray(40)));
        }
        if project.show_audio && !project.mute_audio {
            let band = rect.bottom()-4.0..=rect.bottom()-1.0;
            if project.song.is_some() {
                ui.painter().rect_filled(egui::Rect::from_x_y_ranges(rect.x_range(), band.clone()), 0, media_color(project.song_color));
            }
            for track in project.audio_tracks.iter().filter(|track| !track.muted) {
                if let Some((start, end)) = track.range(duration) {
                    let piece = egui::Rect::from_x_y_ranges(x(start/duration)..=x(end/duration), band.clone());
                    ui.painter().rect_filled(piece, 0, media_color(track.timeline_color));
                }
            }
        }
        ui.painter().rect_filled(window,2.0,Color32::from_rgba_unmultiplied(255,255,255,30));
        ui.painter().rect_stroke(window,2.0,(1.0,Color32::from_gray(170)),egui::StrokeKind::Inside);
        ui.painter().vline(x(playhead), rect.y_range(), (4.0, Color32::BLACK));
        ui.painter().vline(x(playhead), rect.y_range(), (2.0, Color32::WHITE));
        ui.painter().circle_filled(egui::pos2(x(playhead),rect.center().y),4.0,color);
        let seek = (self.zoom <= 1.0 && (response.dragged() || response.clicked()))
            .then(|| response.interact_pointer_pos()).flatten()
            .map(|pos| (((pos.x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 1.0) as f64, response.dragged()));
        (color, seek)
    }

    pub fn canvas(&mut self, ui: &egui::Ui, visible: egui::Rect, playhead: f64, playing: bool) -> egui::Rect {
        let width = visible.width().max(1.0) as f64;
        if let Some(pos) = ui.input(|i| i.pointer.hover_pos()).filter(|p| visible.contains(*p)) {
            let (command, shift, wheel) = ui.input(|i| (i.modifiers.command, i.modifiers.shift, i.raw_scroll_delta));
            if command && wheel.y != 0.0 {
                let anchor = self.left + (pos.x-visible.left()) as f64 / width / self.zoom;
                self.zoom_at(self.zoom*(wheel.y as f64*0.0025).exp(), anchor);
            } else if (shift && wheel.y != 0.0) || wheel.x != 0.0 {
                let delta = if wheel.x != 0.0 { wheel.x } else { wheel.y };
                self.set_left(self.left-delta as f64/width/self.zoom);
                self.hold();
            }
        }
        if playing && self.follow && self.zoom > 1.0 && Instant::now() >= self.hold_until {
            let x = (playhead-self.left)*self.zoom*width;
            if x < 0.0 || x > width-24.0 { self.set_left(playhead-0.22/self.zoom); }
        }
        let full_width = width*self.zoom;
        egui::Rect::from_min_size(visible.min-egui::vec2((self.left*full_width) as f32,0.0),
            egui::vec2(full_width as f32,visible.height()))
    }
}

pub fn media_color(rgb: Option<[u8; 3]>) -> Color32 {
    match rgb {
        Some([red, green, blue]) if red > green && blue > green => {
            // Keep stored clip colors intact while displaying violet clip tags in blue.
            let blue_green = green.midpoint(red);
            Color32::from_rgb(green, blue_green, red.max(blue))
        }
        Some([red, green, blue]) => Color32::from_rgb(red, green, blue),
        None => Color32::from_gray(170),
    }
}

pub fn graph_texture(p: &egui::Painter, canvas: egui::Rect, visible: egui::Rect, duration: f64,
    project: &crate::model::Project, strips: &crate::filmstrip::Filmstrips, active: Color32) {
    if visible.width() <= 0.0 || canvas.width() <= 0.0 { return; }
    let step = 24.0;
    let origin = visible.left() - (visible.left()-canvas.left()).rem_euclid(step);
    let count = ((visible.right()-origin)/step).ceil() as usize + 1;
    let mut colors = vec![Color32::from_gray(170); count];
    let dx = canvas.width() as f64 / duration.max(0.001);
    if project.show_video {
        for (i,start) in project.paint_order() {
            let c = &project.clips[i];
            let column = |t:f64| ((canvas.left() as f64 + t*dx - origin as f64)/step as f64).ceil().clamp(0.0,count as f64) as usize;
            let first = column(start);
            for (k, color) in colors[first..column(start+c.duration())].iter_mut().enumerate() {
                let t = (origin + (first+k) as f32*step - canvas.left()) as f64/dx;
                let footage = strips.color_at(c,c.source_start+(t-start)*c.effective_speed());
                *color = media_color(c.timeline_color).lerp_to_gamma(footage, 0.38);
            }
        }
    }
    let mut mesh = egui::Mesh::default();
    for (i,color) in colors.into_iter().enumerate() {
        let x = origin + i as f32 * step;
        let base = mesh.vertices.len() as u32;
        let color = color.lerp_to_gamma(active, 0.35);
        let tint = crate::BG.lerp_to_gamma(color,0.19);
        mesh.colored_vertex(egui::pos2(x,visible.top()),tint);
        mesh.colored_vertex(egui::pos2(x,visible.bottom()),crate::BG.lerp_to_gamma(color,0.09));
        if i > 0 {
            mesh.add_triangle(base-2,base,base-1);
            mesh.add_triangle(base-1,base,base+1);
        }
    }
    p.add(mesh);
    for i in 0..count { p.vline(origin+i as f32*step,visible.y_range(),(1.0,Color32::from_white_alpha(17))); }
    for i in 0..=(visible.height()/step) as usize {
        p.hline(visible.x_range(),visible.top()+i as f32*step,(1.0,Color32::from_white_alpha(17)));
    }
}

pub fn ruler(ui: &egui::Ui, canvas: egui::Rect, visible: egui::Rect, duration: f64) -> f64 {
    let pixels = canvas.width().max(1.0) as f64 / duration;
    let goal = 84.0/pixels;
    let power = 10_f64.powf(goal.log10().floor());
    let major = [1.0,2.0,5.0,10.0].into_iter().map(|n| n*power).find(|n| *n>=goal).unwrap_or(10.0*power).max(0.05);
    let divisions = if (major/power-2.0).abs()<1e-8 { 4 } else { 5 };
    let minor = major/divisions as f64;
    let painter = ui.painter_at(visible);
    let first = ((visible.left()-canvas.left()) as f64/pixels/minor).floor() as i64;
    let last = ((visible.right()-canvas.left()) as f64/pixels/minor).ceil() as i64;
    for tick in first.max(0)..=last {
        let t = tick as f64 * minor;
        if t >= duration { break; }
        let x = canvas.left()+(pixels*t) as f32;
        let major_tick = tick%divisions==0;
        painter.vline(x, visible.y_range(), (1.0, Color32::from_gray(if major_tick {44} else {28})));
        if major_tick {
            let places = if major<0.1 {2} else if major<1.0 {1} else {0};
            let units = 10_i64.pow(places);
            let value = (t*units as f64).round() as i64;
            let mut label = format!("{:02}:{:02}",value/units/60,value/units%60);
            if places>0 { label.push_str(&format!(".{:0width$}",value%units,width=places as usize)); }
            painter.text(egui::pos2(x+2.0,canvas.top()),egui::Align2::LEFT_TOP,label,egui::FontId::monospace(10.0),Color32::WHITE);
        }
    }
    major
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn zoom_keeps_anchor_and_fit_restores_origin() {
        let mut view = TimelineView::default();
        view.zoom_at(4.0,0.4);
        assert!(((0.4-view.left)*view.zoom-0.4).abs()<1e-10);
        view.set_left(1.0);
        assert_eq!(view.left,0.75);
        view.zoom_at(1.0,0.8);
        assert_eq!(view.left,0.0);
        view.zoom_at(0.1, 0.5);
        assert_eq!(view.zoom, 0.8);
        assert_eq!(view.left, 0.0);
    }
}
