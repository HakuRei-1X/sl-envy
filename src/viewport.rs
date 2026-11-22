use eframe::egui::{self, Color32};
use std::time::{Duration, Instant};

pub struct TimelineView {
    zoom: f64,
    left: f64,
    follow: bool,
    pub snap: bool,
    hold_until: Instant,
}

impl Default for TimelineView {
    fn default() -> Self {
        Self { zoom: 1.0, left: 0.0, follow: true, snap: false, hold_until: Instant::now() }
    }
}

impl TimelineView {
    pub fn fit(&mut self){self.zoom_at(1.0,0.0);}

    fn set_left(&mut self, left: f64) {
        self.left = left.clamp(0.0, 1.0 - 1.0 / self.zoom);
    }

    fn hold(&mut self) { self.hold_until = Instant::now() + Duration::from_millis(1800); }

    fn zoom_at(&mut self, zoom: f64, anchor: f64) {
        let screen = ((anchor - self.left) * self.zoom).clamp(0.0, 1.0);
        self.zoom = zoom.clamp(1.0, 60.0);
        self.set_left(anchor - screen / self.zoom);
        self.hold();
    }

    /// Snap and Follow toggles. The reference places them (after the Spacing slider) before the zoom group.
    pub fn toggles(&mut self, ui: &mut egui::Ui) {
        ui.toggle_value(&mut self.snap, "Snap").on_hover_text("Snap music, lyrics, images and effects to nearby edges. Hold Alt while dragging to bypass.");
        ui.toggle_value(&mut self.follow, "Follow").on_hover_text("Keep the playhead in view while playing.");
    }

    pub fn controls(&mut self, ui: &mut egui::Ui, playhead: f64) {
        let mut zoom = self.zoom;
        if ui.small_button("−").clicked() { zoom /= 1.5; }
        ui.add(egui::Slider::new(&mut zoom, 1.0..=60.0).logarithmic(true).text("Zoom"));
        if ui.small_button("+").clicked() { zoom *= 1.5; }
        if ui.small_button("Fit").clicked() { zoom = 1.0; }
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

    pub fn overview(&mut self, ui: &mut egui::Ui, playhead: f64, project:&crate::model::Project) {
        let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 14.0), egui::Sense::click_and_drag());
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
        ui.painter().rect_filled(rect, 2.0, Color32::from_gray(32));
        let window = egui::Rect::from_x_y_ranges(x(self.left)..=x(self.left+1.0/self.zoom), rect.y_range());
        let duration=project.duration().max(0.1);
        for (c,t) in project.clips.iter().zip(project.clip_starts()){
            let piece=egui::Rect::from_x_y_ranges(x(t/duration)..=x((t+c.duration())/duration),rect.shrink(3.0).y_range());
            ui.painter().rect_filled(piece,1,Color32::from_rgb(93,78,135));
            ui.painter().vline(piece.left(),piece.y_range(),(1.0,Color32::from_gray(40)));
        }
        ui.painter().rect_filled(window,2.0,Color32::from_rgba_unmultiplied(120,100,170,36));
        ui.painter().rect_stroke(window,2.0,(1.0,Color32::from_rgb(119,107,151)),egui::StrokeKind::Inside);
        ui.painter().vline(x(playhead), rect.y_range(), (1.0, Color32::WHITE));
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
            painter.text(egui::pos2(x+2.0,canvas.top()),egui::Align2::LEFT_TOP,label,egui::FontId::monospace(10.0),Color32::LIGHT_GRAY);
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
    }
}
