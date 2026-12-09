use super::{BG, BORDER, HEADER, PANEL, accent, accent_ink, SEAM, TEXT, TEXT_DIM};
use eframe::egui::{self, Color32, RichText};

mod presets;
pub use presets::style_presets;

/// Flat, edge-to-edge dock. Panels butt against each other and are separated by
/// a dark seam (the panel separator), like a desktop editing suite.
pub fn dock_frame(margin: egui::Margin) -> egui::Frame {
    egui::Frame::new().fill(PANEL).inner_margin(margin)
}

/// Small app mark for the title bar: logo tile plus a tracked wordmark.
pub fn brand_mark(ui: &mut egui::Ui, logo: egui::TextureId) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(98.0, 24.0), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    let icon = egui::Rect::from_min_size(egui::pos2(rect.left(), rect.center().y - 10.0), egui::Vec2::splat(20.0));
    painter.image(logo, icon, egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)), Color32::WHITE);
    let job = egui::text::LayoutJob::single_section("SL-ENVY".into(), egui::TextFormat {
        font_id: egui::FontId::proportional(12.0), extra_letter_spacing: 1.2, color: TEXT, ..Default::default() });
    let galley = painter.layout_job(job);
    let pos = egui::pos2(icon.right() + 8.0, rect.center().y - galley.size().y / 2.0);
    painter.galley(pos, galley.clone(), TEXT);
    painter.circle_filled(egui::pos2(pos.x + galley.size().x + 5.0, rect.center().y + 3.0), 2.0, accent());
    response.on_hover_text("Sl-Envy Studio 0.9.0")
}

/// A menu row with a right-aligned shortcut hint.
pub fn menu_entry<'a>(label: &'a str, shortcut: &'a str) -> egui::Button<'a> {
    egui::Button::new(label).shortcut_text(RichText::new(shortcut).size(11.0).color(TEXT_DIM))
}

pub fn menu_item(ui: &mut egui::Ui, label: &str, shortcut: &str) -> egui::Response {
    ui.add(menu_entry(label, shortcut))
}

/// One page in the bottom page switcher: a drawn glyph over a short label.
pub fn page_tab(ui: &mut egui::Ui, rect: egui::Rect, label: &str, selected: bool) -> egui::Response {
    let response = ui.interact(rect, ui.id().with(("page_tab", label)), egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let hover = ui.ctx().animate_bool_responsive(response.id.with("hover"), response.hovered());
    let chosen = ui.ctx().animate_bool_responsive(response.id.with("chosen"), selected);
    let painter = ui.painter_at(rect);
    if hover > 0.0 { painter.rect_filled(rect.shrink(3.0), 3, fade(Color32::from_white_alpha(10), hover)); }
    let ink = TEXT_DIM.lerp_to_gamma(TEXT, hover).lerp_to_gamma(accent_ink(), chosen);
    let glyph = egui::Rect::from_center_size(egui::pos2(rect.center().x, rect.top() + 15.0), egui::vec2(18.0, 14.0));
    page_glyph(&painter, glyph, label, ink);
    painter.text(egui::pos2(rect.center().x, rect.bottom() - 10.0), egui::Align2::CENTER_CENTER, label,
        egui::FontId::proportional(10.5), ink);
    if chosen > 0.0 {
        let w = 26.0 * chosen;
        painter.rect_filled(egui::Rect::from_center_size(egui::pos2(rect.center().x, rect.top() + 1.5),
            egui::vec2(w, 2.0)), 1, fade(accent_ink(), chosen));
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, selected, label));
    response.on_hover_text(format!("{label} page"))
}

fn page_glyph(painter: &egui::Painter, r: egui::Rect, label: &str, ink: Color32) {
    let s = egui::Stroke::new(1.4_f32, ink);
    let p = |x: f32, y: f32| egui::pos2(r.left() + x * r.width(), r.top() + y * r.height());
    match label {
        "Media" => {
            // Film frame with sprocket holes.
            painter.rect_stroke(r, 2, s, egui::StrokeKind::Inside);
            for y in [0.22, 0.5, 0.78] {
                painter.circle_filled(p(0.14, y), 1.1, ink);
                painter.circle_filled(p(0.86, y), 1.1, ink);
            }
            painter.vline(p(0.28, 0.0).x, r.y_range(), s);
            painter.vline(p(0.72, 0.0).x, r.y_range(), s);
        }
        "Edit" => {
            // Two clips on a track and a playhead.
            painter.rect_stroke(egui::Rect::from_min_max(p(0.0, 0.18), p(0.46, 0.48)), 1, s, egui::StrokeKind::Inside);
            painter.rect_stroke(egui::Rect::from_min_max(p(0.3, 0.6), p(1.0, 0.9)), 1, s, egui::StrokeKind::Inside);
            painter.vline(p(0.62, 0.0).x, r.top() - 1.0..=r.bottom() + 1.0, (1.6, ink));
        }
        "Audio" => {
            for (i, h) in [0.35, 0.8, 0.55, 1.0, 0.45, 0.7, 0.3].into_iter().enumerate() {
                let x = p(0.07 + i as f32 * 0.143, 0.0).x;
                painter.vline(x, (r.center().y - h * r.height() / 2.0)..=(r.center().y + h * r.height() / 2.0), (1.8, ink));
            }
        }
        "Lyrics" => {
            painter.hline(p(0.0, 0.0).x..=p(1.0, 0.0).x, p(0.0, 0.15).y, s);
            painter.hline(p(0.0, 0.0).x..=p(0.72, 0.0).x, p(0.0, 0.5).y, s);
            painter.hline(p(0.0, 0.0).x..=p(0.86, 0.0).x, p(0.0, 0.85).y, s);
            painter.circle_filled(p(0.92, 0.5), 2.0, ink);
        }
        "Look" => {
            // Overlapping colour wheels.
            let rad = r.height() * 0.38;
            painter.circle_stroke(p(0.36, 0.42), rad, s);
            painter.circle_stroke(p(0.64, 0.42), rad, s);
            painter.circle_stroke(p(0.5, 0.68), rad, s);
        }
        _ => {
            // Deliver: arrow rising out of a tray.
            painter.line_segment([p(0.5, 0.72), p(0.5, -0.05)], s);
            painter.line_segment([p(0.28, 0.2), p(0.5, -0.05)], s);
            painter.line_segment([p(0.72, 0.2), p(0.5, -0.05)], s);
            painter.add(egui::Shape::line(vec![p(0.05, 0.5), p(0.05, 1.0), p(0.95, 1.0), p(0.95, 0.5)], s));
        }
    }
}

pub const TRACK_HEADER_WIDTH: f32 = 132.0;

#[derive(Clone, Copy, PartialEq)]
pub enum TrackGlyph { Eye, Speaker, Lock }

/// One row of the timeline's track-header column. `top`/`bottom` are offsets
/// from the top of the track area; toggles carry an id the caller maps back
/// to a project flag, and `on` means hidden / muted / locked.
pub struct TrackHeader {
    pub code: String,
    pub name: String,
    pub top: f32,
    pub bottom: f32,
    pub color: Color32,
    pub toggles: Vec<(TrackGlyph, bool, usize)>,
}

impl TrackHeader {
    pub fn new(code: &str, name: &str, top: f32, bottom: f32, color: Color32) -> Self {
        Self { code: code.into(), name: name.into(), top, bottom, color, toggles: Vec::new() }
    }
    pub fn toggle(mut self, glyph: TrackGlyph, on: bool, id: usize) -> Self {
        self.toggles.push((glyph, on, id));
        self
    }
}

/// Paints the header column plus faint lane bands across the track area, and
/// returns the ids of toggles clicked this frame.
pub fn track_headers(ui: &mut egui::Ui, column: egui::Rect, lanes: egui::Rect, headers: &[TrackHeader]) -> Vec<usize> {
    let mut clicked = Vec::new();
    let painter = ui.painter_at(column.union(lanes));
    painter.rect_filled(column, 0, HEADER);
    // Ruler corner.
    let corner = egui::Rect::from_min_max(column.min, egui::pos2(column.right(), column.top() + 18.0));
    painter.rect_filled(corner, 0, PANEL);
    painter.text(corner.left_center() + egui::vec2(8.0, 0.0), egui::Align2::LEFT_CENTER, "TIMECODE",
        egui::FontId::proportional(9.5), TEXT_DIM);
    for (row, header) in headers.iter().enumerate() {
        let band = egui::Rect::from_min_max(egui::pos2(column.left(), column.top() + header.top),
            egui::pos2(column.right(), column.top() + header.bottom));
        if band.height() < 6.0 { continue; }
        let lane = egui::Rect::from_x_y_ranges(lanes.x_range(), band.y_range());
        if row % 2 == 1 { painter.rect_filled(lane, 0, Color32::from_white_alpha(4)); }
        painter.hline(lane.x_range(), band.bottom() - 0.5, (1.0, Color32::from_black_alpha(90)));
        painter.hline(band.x_range(), band.bottom() - 0.5, (1.0, SEAM));
        painter.rect_filled(egui::Rect::from_min_max(band.min, egui::pos2(band.left() + 3.0, band.bottom() - 1.0)), 0, header.color);
        let y = band.top() + (band.height().min(40.0)) / 2.0;
        painter.text(egui::pos2(band.left() + 10.0, y), egui::Align2::LEFT_CENTER, &header.code,
            egui::FontId::monospace(10.5), header.color);
        let name_left = band.left() + 34.0;
        let name_right = band.right() - 6.0 - header.toggles.len() as f32 * 21.0;
        if name_right - name_left > 14.0 {
            let mut job = egui::text::LayoutJob::simple(header.name.clone(), egui::FontId::proportional(11.5), TEXT, name_right - name_left);
            job.wrap.max_rows = 1;
            job.wrap.break_anywhere = true;
            let galley = painter.layout_job(job);
            painter.galley(egui::pos2(name_left, y - galley.size().y / 2.0), galley, TEXT);
        }
        let mut x = band.right() - 6.0;
        for &(glyph, on, id) in header.toggles.iter().rev() {
            let rect = egui::Rect::from_center_size(egui::pos2(x - 9.0, y), egui::vec2(19.0, 19.0));
            x -= 21.0;
            let response = ui.interact(rect, ui.id().with(("track_toggle", id)), egui::Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(match (glyph, on) {
                    (TrackGlyph::Eye, true) => "Show track", (TrackGlyph::Eye, false) => "Hide track",
                    (TrackGlyph::Speaker, true) => "Unmute track", (TrackGlyph::Speaker, false) => "Mute track",
                    (TrackGlyph::Lock, true) => "Unlock track", (TrackGlyph::Lock, false) => "Lock track",
                });
            let active = match glyph { TrackGlyph::Lock => accent_ink(), _ => Color32::from_rgb(232, 150, 70) };
            let fill = if on { active.gamma_multiply(0.22) } else if response.hovered() { Color32::from_white_alpha(14) } else { Color32::TRANSPARENT };
            painter.rect_filled(rect, 3, fill);
            let ink = if on { active } else if response.hovered() { TEXT } else { TEXT_DIM };
            track_glyph(&painter, rect.shrink(4.0), glyph, on, ink);
            if response.clicked() { clicked.push(id); }
        }
    }
    painter.vline(column.right() - 0.5, column.y_range(), (1.0, SEAM));
    clicked
}

fn track_glyph(painter: &egui::Painter, r: egui::Rect, glyph: TrackGlyph, on: bool, ink: Color32) {
    let s = egui::Stroke::new(1.3_f32, ink);
    let c = r.center();
    match glyph {
        TrackGlyph::Eye => {
            let pts: Vec<_> = (0..=16).map(|i| {
                let a = i as f32 / 16.0 * std::f32::consts::TAU;
                c + egui::vec2(a.cos() * r.width() / 2.0, a.sin() * r.height() * 0.3)
            }).collect();
            painter.add(egui::Shape::closed_line(pts, s));
            painter.circle_filled(c, 1.8, ink);
            if on { painter.line_segment([r.left_bottom(), r.right_top()], s); }
        }
        TrackGlyph::Speaker => {
            painter.add(egui::Shape::convex_polygon(vec![
                egui::pos2(r.left(), c.y - 2.0), egui::pos2(r.left() + 3.0, c.y - 2.0), egui::pos2(r.left() + 6.5, r.top() + 0.5),
                egui::pos2(r.left() + 6.5, r.bottom() - 0.5), egui::pos2(r.left() + 3.0, c.y + 2.0), egui::pos2(r.left(), c.y + 2.0)],
                ink, egui::Stroke::NONE));
            if on {
                painter.line_segment([egui::pos2(r.right() - 4.5, c.y - 2.5), egui::pos2(r.right(), c.y + 2.5)], s);
                painter.line_segment([egui::pos2(r.right(), c.y - 2.5), egui::pos2(r.right() - 4.5, c.y + 2.5)], s);
            } else {
                for radius in [3.0, 5.5] {
                    let pts: Vec<_> = (-3..=3).map(|i| {
                        let a = i as f32 * 0.22;
                        egui::pos2(r.left() + 6.0 + a.cos() * radius, c.y + a.sin() * radius)
                    }).collect();
                    painter.add(egui::Shape::line(pts, s));
                }
            }
        }
        TrackGlyph::Lock => {
            let body = egui::Rect::from_min_max(egui::pos2(r.left() + 1.0, c.y - 0.5), egui::pos2(r.right() - 1.0, r.bottom()));
            painter.rect_filled(body, 1, ink);
            let lift = if on { 0.0 } else { 2.5 };
            let pts: Vec<_> = (0..=10).map(|i| {
                let a = std::f32::consts::PI * (1.0 + i as f32 / 10.0);
                egui::pos2(c.x + a.cos() * 3.2 + if on { 0.0 } else { 1.5 }, c.y - 1.0 - lift + a.sin() * 3.6)
            }).collect();
            painter.add(egui::Shape::line(pts, s));
        }
    }
}

/// Slim title strip across the top of a dock. Returns the strip's inner Ui so
/// callers can place compact tools on the right.
pub fn panel_header<R>(ui: &mut egui::Ui, title: &str,
    tools: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let height = 26.0;
    let clip = ui.clip_rect();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), egui::Sense::hover());
    // Bleed the strip to the dock's edges, past the frame's inner margin.
    let top = if rect.top() - clip.top() < 16.0 { clip.top() } else { rect.top() - 3.0 };
    let strip = egui::Rect::from_min_max(egui::pos2(clip.left(), top),
        egui::pos2(clip.right(), rect.bottom()));
    let painter = ui.painter();
    painter.rect_filled(strip, 0, HEADER);
    painter.hline(strip.x_range(), strip.bottom() - 0.5, (1.0, SEAM));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(egui::vec2(0.0, 1.0)))
        .layout(egui::Layout::left_to_right(egui::Align::Center)));
    child.label(RichText::new(title).size(12.0).strong().color(TEXT));
    let inner = child.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.spacing_mut().interact_size.y = 20.0;
        ui.spacing_mut().button_padding = egui::vec2(7.0, 2.0);
        tools(ui)
    }).inner;
    ui.add_space(4.0);
    inner
}

/// A native-looking edge for the borderless window, painted above every dock but below menus.
pub fn window_border(ctx: &egui::Context) {
    let maximized = ctx.input(|input| input.viewport().maximized.unwrap_or(false));
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::new("native_window_border"),
    ));
    painter.rect_stroke(
        ctx.content_rect().shrink(0.75),
        if maximized { 0 } else { 8 },
        (1.25, Color32::from_gray(104)),
        egui::StrokeKind::Inside,
    );
}

/// Compact application identity with a one-shot reveal and a quiet hover accent().
pub fn brand_lockup(ui: &mut egui::Ui, logo: egui::TextureId, compact: bool) -> egui::Response {
    let icon_size = if compact { 26.0 } else { 30.0 };
    let name_size = if compact { 13.0 } else { 14.0 };
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(icon_size + 102.0, icon_size + 5.0),
        egui::Sense::hover(),
    );
    if !ui.is_rect_visible(rect) { return response; }

    let ctx = ui.ctx();
    let hover = ctx.animate_bool_responsive(response.id.with("hover"), response.hovered());
    let reveal_id = response.id.with("reveal_started");
    let now = ctx.input(|input| input.time);
    let started = ctx.data(|data| data.get_temp::<f64>(reveal_id)).unwrap_or_else(|| {
        ctx.data_mut(|data| data.insert_temp(reveal_id, now));
        now
    });
    let motion = ctx.style().animation_time > 0.0;
    let reveal = if motion {
        (((now - started) / 0.42).clamp(0.0, 1.0)) as f32
    } else {
        1.0
    };
    let reveal = 1.0 - (1.0 - reveal).powi(3);
    if reveal < 1.0 {
        ctx.request_repaint_after(std::time::Duration::from_millis(16));
    }

    let painter = ui.painter_at(rect);
    let offset = egui::vec2(0.0, 4.0 * (1.0 - reveal));
    let icon = egui::Rect::from_center_size(
        egui::pos2(rect.left() + icon_size / 2.0, rect.center().y) + offset,
        egui::Vec2::splat(icon_size),
    );
    let ink = fade(Color32::WHITE, reveal);
    painter.image(logo, icon, egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)), ink);
    painter.rect_stroke(
        icon,
        6,
        (0.8, fade(Color32::from_gray(72).lerp_to_gamma(Color32::WHITE, 0.55 * hover), reveal)),
        egui::StrokeKind::Inside,
    );

    let name_pos = egui::pos2(icon.right() + 9.0, rect.center().y - 8.0) + offset;
    // A little tracking distinguishes the wordmark from ordinary toolbar labels.
    let tracked = egui::text::LayoutJob::single_section(
        "SL-ENVY".into(),
        egui::TextFormat {
            font_id: egui::FontId::proportional(name_size),
            extra_letter_spacing: 0.7,
            color: ink,
            ..Default::default()
        },
    );
    let tracked = painter.layout_job(tracked);
    painter.galley(name_pos, tracked.clone(), ink);
    painter.text(
        egui::pos2(name_pos.x, rect.center().y + 5.0) + offset,
        egui::Align2::LEFT_TOP,
        "STUDIO 0.9.0",
        egui::FontId::proportional(8.5),
        fade(Color32::from_gray(132).lerp_to_gamma(Color32::from_gray(174), hover), reveal),
    );
    let underline_width = tracked.size().x * hover;
    if underline_width > 0.5 {
        painter.line_segment(
            [egui::pos2(name_pos.x, rect.bottom() - 0.5),
             egui::pos2(name_pos.x + underline_width, rect.bottom() - 0.5)],
            (1.0, fade(Color32::from_gray(190), reveal)),
        );
    }
    response
}

pub fn eyebrow(ui: &mut egui::Ui, text: &str) {
    ui.add_space(3.0);
    let label = ui.label(RichText::new(text).size(11.0).strong().color(TEXT_DIM));
    spotlight(ui, text, label.rect);
}

/// A collapsing fold that Céline can open and point at by its heading.
pub fn fold<R>(ui: &mut egui::Ui, heading: &str, default_open: bool, body: impl FnOnce(&mut egui::Ui) -> R)
    -> egui::CollapsingResponse<R> {
    let id = ui.make_persistent_id(egui::Id::new(heading));
    if spotlit(ui.ctx(), heading) {
        let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, default_open);
        if !state.is_open() { state.set_open(true); state.store(ui.ctx()); }
    }
    let response = egui::CollapsingHeader::new(heading).default_open(default_open).show(ui, body);
    spotlight(ui, heading, response.header_response.rect);
    response
}

const SPOTLIGHT_SECONDS: f64 = 7.0;

/// Céline points at a control: the next time a section, heading or labelled
/// control with this name is drawn it opens, scrolls into view and pulses.
pub fn set_spotlight(ctx: &egui::Context, label: &str) {
    let now = ctx.input(|i| i.time);
    ctx.data_mut(|d| {
        d.insert_temp(egui::Id::new("celine_spotlight"), (label.to_lowercase(), now));
        d.remove_temp::<bool>(egui::Id::new("celine_spotlight_scrolled"));
    });
    ctx.request_repaint();
}

/// True while `label` is the control Céline is pointing at.
pub fn spotlit(ctx: &egui::Context, label: &str) -> bool {
    let now = ctx.input(|i| i.time);
    ctx.data(|d| d.get_temp::<(String, f64)>(egui::Id::new("celine_spotlight")))
        .is_some_and(|(wanted, at)| now - at < SPOTLIGHT_SECONDS && wanted == label.to_lowercase())
}

/// Draws the pulsing outline around a spotlit control and scrolls to it once.
pub fn spotlight(ui: &egui::Ui, label: &str, rect: egui::Rect) {
    if !spotlit(ui.ctx(), label) { return; }
    let scrolled = egui::Id::new("celine_spotlight_scrolled");
    if ui.ctx().data(|d| d.get_temp::<bool>(scrolled)).is_none() {
        ui.scroll_to_rect(rect, Some(egui::Align::Center));
        ui.ctx().data_mut(|d| d.insert_temp(scrolled, true));
    }
    let time = ui.input(|i| i.time) as f32;
    let pulse = 0.55 + 0.45 * (time * 5.0).sin();
    ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("celine_spotlight_paint")))
        .rect_stroke(rect.expand(3.0), 4, (2.0, fade(accent_ink(), pulse)), egui::StrokeKind::Outside);
    ui.ctx().request_repaint();
}

/// Inspector section, Resolve style: a full-width header band with a
/// chevron, the title and an optional on/off switch. Clicking the band folds
/// the body; the open state is remembered per section.
pub fn section<R>(ui: &mut egui::Ui, title: &str, enabled: Option<&mut bool>, default_open: bool,
    body: impl FnOnce(&mut egui::Ui) -> R) -> (bool, Option<R>) {
    let id = ui.make_persistent_id(("inspector_section", title));
    let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, default_open);
    if spotlit(ui.ctx(), title) && !state.is_open() { state.set_open(true); }
    let full = ui.max_rect();
    let (band, header) = ui.allocate_exact_size(egui::vec2(full.width(), 30.0), egui::Sense::click());
    let band = egui::Rect::from_x_y_ranges(full.x_range(), band.y_range());
    let hover = ui.ctx().animate_bool_responsive(header.id.with("hover"), header.hovered());
    let painter = ui.painter();
    painter.rect_filled(band, 0, HEADER.lerp_to_gamma(Color32::from_gray(52), hover * 0.5));
    painter.line_segment([band.left_top(), band.right_top()], (1.0, SEAM));
    let openness = state.openness(ui.ctx());
    let chevron = egui::pos2(band.left() + 14.0, band.center().y);
    let turn = egui::emath::Rot2::from_angle(-std::f32::consts::FRAC_PI_2 * (1.0 - openness));
    let points = [(-4.0, -2.0), (0.0, 2.5), (4.0, -2.0)].map(|(x, y)| chevron + turn * egui::vec2(x, y));
    painter.add(egui::Shape::line(points.to_vec(), (1.5, TEXT_DIM)));
    painter.text(egui::pos2(band.left() + 26.0, band.center().y), egui::Align2::LEFT_CENTER, title,
        egui::FontId::proportional(12.5), TEXT);
    let mut toggled = false;
    if let Some(on) = enabled {
        let track = egui::Rect::from_center_size(egui::pos2(band.right() - 24.0, band.center().y), egui::vec2(28.0, 15.0));
        let switch = ui.interact(track.expand(4.0), id.with("switch"), egui::Sense::click());
        switch.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, *on, title));
        if switch.clicked() { *on = !*on; toggled = true; }
        let t = ui.ctx().animate_bool_responsive(id.with("switch_anim"), *on);
        let painter = ui.painter();
        painter.rect_filled(track, 7.5, Color32::from_gray(62).lerp_to_gamma(accent(), t));
        let knob = egui::pos2(egui::lerp(track.left() + 7.5..=track.right() - 7.5, t), track.center().y);
        painter.circle_filled(knob, 5.5, Color32::WHITE);
    }
    if header.clicked() && !toggled { state.toggle(ui); }
    spotlight(ui, title, band);
    header.on_hover_cursor(egui::CursorIcon::PointingHand);
    let inner = state.show_body_unindented(ui, |ui| {
        ui.add_space(6.0);
        let r = body(ui);
        ui.add_space(6.0);
        r
    });
    (toggled, inner.and_then(|i| Some(i.inner)))
}

pub(crate) fn ambient_motion_enabled(ctx: &egui::Context) -> bool {
    ctx.data(|data| data.get_temp::<bool>(egui::Id::new("ambient_motion")).unwrap_or(false))
}

pub struct FacetButton<'a> {
    button: egui::Button<'a>,
    selected: bool,
    primary: bool,
}

impl<'a> FacetButton<'a> {
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self.button = self.button.selected(selected);
        self
    }

    pub fn frame(self, frame: bool) -> egui::Button<'a> {
        self.button.frame(frame)
    }

    pub fn min_size(mut self, size: egui::Vec2) -> Self {
        self.button = self.button.min_size(size);
        self
    }
}

impl egui::Widget for FacetButton<'_> {
    fn ui(self, ui: &mut egui::Ui) -> egui::Response {
        let slot = ui.painter().add(egui::Shape::Noop);
        let response = self.button.fill(Color32::TRANSPARENT).stroke(egui::Stroke::NONE).ui(ui);
        ui.painter().set(slot, button_face(ui, &response, self.selected, self.primary));
        response
    }
}

pub(crate) fn button_face(ui: &egui::Ui, response: &egui::Response,
    selected: bool, primary: bool) -> egui::Shape {
    let rect = response.rect;
    if !rect.is_positive() || !ui.is_rect_visible(rect) { return egui::Shape::Noop; }
    let enabled = response.enabled();
    // Eased 0..1 factors. egui snaps new widgets straight to their state, so nothing
    // animates on first paint or when Style::animation_time is zero (reduced motion).
    let hover = ui.ctx().animate_bool_responsive(response.id.with("hover"), enabled && response.hovered());
    let press = ui.ctx().animate_bool_responsive(response.id.with("press"), enabled && response.is_pointer_button_down_on());
    let chosen = ui.ctx().animate_bool_responsive(response.id.with("selected"), enabled && selected);
    let (fill, border) = if !enabled {
        (Color32::from_rgb(34, 35, 40), Color32::from_rgb(42, 44, 50))
    } else if primary {
        (accent().lerp_to_gamma(Color32::BLACK, 0.45), accent().lerp_to_gamma(Color32::BLACK, 0.22))
    } else {
        (Color32::from_rgb(44, 46, 53), Color32::from_rgb(56, 59, 67))
    };
    let fill = fill.lerp_to_gamma(Color32::from_rgb(44, 46, 53).lerp_to_gamma(accent(), 0.22), 0.8 * chosen);
    let fill = fill.lerp_to_gamma(Color32::WHITE, 0.07 * hover);
    let fill = fill.lerp_to_gamma(Color32::BLACK, 0.18 * press);
    let border = border.lerp_to_gamma(accent(), 0.55 * chosen).lerp_to_gamma(Color32::from_gray(120), 0.35 * hover);
    let mut shapes = vec![
        egui::Shape::rect_filled(rect, 3, fill),
        egui::Shape::rect_stroke(rect, 3, (1.0, border), egui::StrokeKind::Inside)];
    if response.has_focus() {
        shapes.push(egui::Shape::rect_stroke(rect.expand(1.0), 4,
            (1.5, accent_ink()), egui::StrokeKind::Outside));
    }
    egui::Shape::Vec(shapes)
}

/// Alpha-only fade: keeps the grayscale palette intact while a state eases in or out.
pub(crate) fn fade(color: Color32, amount: f32) -> Color32 {
    let alpha = (f32::from(color.a()) * amount.clamp(0.0, 1.0)).round() as u8;
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
}

pub fn action<'a>(label: impl egui::IntoAtoms<'a>) -> FacetButton<'a> {
    FacetButton { button: egui::Button::new(label), selected: false, primary: false }
}

pub fn timeline_label(painter: &egui::Painter, rect: egui::Rect, label: &str) {
    let bounds = rect.shrink2(egui::vec2(7.0, 2.0)).intersect(painter.clip_rect());
    if bounds.width() < 10.0 || bounds.height() < 10.0 { return; }
    let mut job = egui::text::LayoutJob::simple(label.replace('\n', " "),
        egui::FontId::proportional(12.0), TEXT, bounds.width());
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = painter.layout_job(job);
    painter.with_clip_rect(bounds).galley(
        egui::pos2(bounds.left(), bounds.center().y - galley.size().y / 2.0), galley, TEXT);
}

pub fn timeline_outline(painter: &egui::Painter, rect: egui::Rect, color: Color32, active: bool) {
    let ink = if active { accent_ink() }
        else { color.lerp_to_gamma(Color32::WHITE, 0.34) };
    if rect.width() <= 3.0 {
        painter.vline(rect.center().x, rect.y_range(), (rect.width(), ink));
        return;
    }
    painter.rect_stroke(rect, 4, (3.0, BG), egui::StrokeKind::Inside);
    painter.rect_stroke(rect, 4, (if active { 2.0 } else { 1.35 }, ink), egui::StrokeKind::Inside);
}

pub fn timeline_gap(painter: &egui::Painter, bounds: egui::Rect, seconds: f64, hovered: bool) {
    let visible = painter.clip_rect().intersect(bounds);
    if !visible.is_positive() { return; }
    let painter = painter.with_clip_rect(visible);
    let amber = if hovered { Color32::WHITE } else { Color32::from_gray(200) };
    if bounds.width() <= 3.0 {
        painter.vline(bounds.center().x, visible.y_range(), (bounds.width(), amber));
        return;
    }
    painter.rect_filled(bounds, 3, if hovered { Color32::from_gray(50) } else { Color32::from_gray(32) });
    let pitch = 9.0;
    let slope = 0.64;
    let height = visible.height();
    let mut x = visible.left() - (visible.left() - bounds.left() + slope * (visible.top() - bounds.top())).rem_euclid(pitch);
    while x <= visible.right() + height * slope {
        painter.line_segment([egui::pos2(x, visible.top()), egui::pos2(x - height * slope, visible.bottom())],
            (1.0, Color32::from_rgba_unmultiplied(255, 255, 255, if hovered { 76 } else { 44 })));
        x += pitch;
    }
    painter.rect_stroke(bounds, 3, (2.0, amber), egui::StrokeKind::Inside);
    if visible.width() >= 60.0 {
        let label = painter.layout_no_wrap(format!("Gap · {seconds:.2}s"), egui::FontId::proportional(11.0), amber);
        let badge = egui::Rect::from_center_size(visible.center(), label.size() + egui::vec2(12.0, 5.0));
        if visible.shrink(3.0).contains_rect(badge) {
            painter.rect_filled(badge, 4, Color32::from_gray(24));
            painter.galley(badge.center() - label.size() * 0.5, label, amber);
        }
    }
}

pub fn timeline_item(painter: &egui::Painter, rect: egui::Rect, label: &str,
    color: Color32, selected: bool) {
    let painter = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
    painter.rect_filled(rect, 5, BG.lerp_to_gamma(color, if selected { 0.4 } else { 0.21 }));
    timeline_outline(&painter, rect, color, selected);
    if rect.width() > 7.0 {
        painter.vline(rect.left()+2.5, rect.top()+5.0..=rect.bottom()-5.0, (2.0, color));
    }
    timeline_label(&painter, rect, label);
}

#[derive(Clone, Copy, PartialEq)]
pub enum Caption { Minimize, Maximize, Restore, Close }

pub fn caption_button(ui: &mut egui::Ui, kind: Caption) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(42.0, 28.0), egui::Sense::click());
    let painter = ui.painter_at(rect);
    let hover = ui.ctx().animate_bool_responsive(response.id.with("hover"), response.hovered());
    if hover > 0.0 {
        let fill = if kind == Caption::Close { Color32::from_gray(74) } else { Color32::from_gray(38) };
        painter.rect_filled(rect, 0, fade(fill, hover));
    }
    let c = rect.center();
    let stroke = (1.2_f32, Color32::from_gray(210).lerp_to_gamma(Color32::WHITE, hover));
    match kind {
        Caption::Minimize => { painter.hline(c.x - 5.0..=c.x + 5.0, c.y, stroke); }
        Caption::Maximize => { painter.rect_stroke(egui::Rect::from_center_size(c, egui::vec2(10.0, 10.0)), 0, stroke, egui::StrokeKind::Inside); }
        Caption::Restore => {
            painter.rect_stroke(egui::Rect::from_center_size(c + egui::vec2(2.0, -2.0), egui::vec2(9.0, 9.0)), 0, stroke, egui::StrokeKind::Inside);
            painter.rect_stroke(egui::Rect::from_center_size(c + egui::vec2(-2.0, 2.0), egui::vec2(9.0, 9.0)), 0, stroke, egui::StrokeKind::Inside);
        }
        Caption::Close => {
            painter.line_segment([c + egui::vec2(-5.0, -5.0), c + egui::vec2(5.0, 5.0)], stroke);
            painter.line_segment([c + egui::vec2(5.0, -5.0), c + egui::vec2(-5.0, 5.0)], stroke);
        }
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn button<'a>(ui: &mut egui::Ui, label: impl egui::IntoAtoms<'a>) -> egui::Response {
    ui.add(action(label))
}

pub fn small_button<'a>(ui: &mut egui::Ui, label: impl egui::IntoAtoms<'a>) -> egui::Response {
    let mut button = action(label);
    button.button = button.button.small();
    ui.add(button)
}

pub fn menu_button<'a, R>(ui: &mut egui::Ui, label: impl egui::IntoAtoms<'a>,
    content: impl FnOnce(&mut egui::Ui) -> R) -> egui::InnerResponse<Option<R>> {
    let slot = ui.painter().add(egui::Shape::Noop);
    let button = egui::Button::new(label).fill(Color32::TRANSPARENT).stroke(egui::Stroke::NONE);
    let (response, inner) = if egui::containers::menu::is_in_menu(ui) {
        egui::containers::menu::SubMenuButton::from_button(button).ui(ui, content)
    } else {
        egui::containers::menu::MenuButton::from_button(button).ui(ui, content)
    };
    let result = egui::InnerResponse::new(inner.map(|result| result.inner), response);
    ui.painter().set(slot, button_face(ui, &result.response, result.inner.is_some(), false));
    result
}

pub fn option_button<'a>(selected: bool, label: impl egui::IntoAtoms<'a>) -> FacetButton<'a> {
    action(label).selected(selected).min_size(egui::vec2(30.0,24.0))
}

pub fn choice<'a, T: PartialEq>(ui: &mut egui::Ui, current: &mut T, value: T,
    label: impl egui::IntoAtoms<'a>) -> egui::Response {
    let mut response = ui.add(option_button(*current == value, label));
    if response.clicked() && *current != value {
        *current = value;
        response.mark_changed();
    }
    response
}

pub fn toggle(ui: &mut egui::Ui, current: &mut bool, label: &str) -> egui::Response {
    let text = if *current { format!("{label}       ") } else { label.into() };
    let mut response = ui.add(option_button(*current, text));
    let on = ui.ctx().animate_bool_responsive(response.id.with("on_badge"), *current);
    if on > 0.0 {
        let badge = egui::Rect::from_center_size(
            egui::pos2(response.rect.right()-14.0,response.rect.center().y),egui::vec2(19.0,12.0));
        ui.painter().rect_filled(badge,2,fade(accent(),on));
        ui.painter().text(badge.center(),egui::Align2::CENTER_CENTER,"On",
            egui::FontId::proportional(10.0),fade(Color32::WHITE,on));
    }
    if response.clicked() {
        *current = !*current;
        response.mark_changed();
    }
    response
}

pub fn chevron(ui: &egui::Ui, rect: egui::Rect, visuals: &egui::style::WidgetVisuals, open: bool) {
    let c = rect.center();
    let dy = if open { -2.0 } else { 2.0 };
    ui.painter().add(egui::Shape::line(vec![c + egui::vec2(-4.0, -dy),
        c + egui::vec2(0.0, dy), c + egui::vec2(4.0, -dy)], (1.7, visuals.fg_stroke.color)));
}

pub fn compact_slider<'a, T: egui::emath::Numeric>(
    value: &'a mut T, range: std::ops::RangeInclusive<T>,
    configure: impl for<'b> FnOnce(egui::Slider<'b>) -> egui::Slider<'b> + 'a,
) -> impl egui::Widget + 'a {
    move |ui: &mut egui::Ui| {
        let end = *range.end();
        let was_full = *value == end;
        let rail_width = ui.spacing().slider_width;
        // egui insets the handle's travel by its horizontal radius at both ends.
        let handle_half_width = ui.text_style_height(&egui::TextStyle::Body).max(19.0) / 2.5 * 0.48;
        let response = ui.scope(|ui| {
            ui.spacing_mut().interact_size.y = 19.0;
            ui.spacing_mut().button_padding.y = 2.0;
            ui.spacing_mut().slider_rail_height = 3.0;
            let visuals = ui.visuals_mut();
            visuals.slider_trailing_fill = true;
            visuals.selection.bg_fill = accent();
            visuals.widgets.inactive.bg_fill = Color32::from_gray(40);
            visuals.widgets.inactive.corner_radius = egui::CornerRadius::same(3);
            visuals.widgets.inactive.fg_stroke = egui::Stroke::new(1.5_f32, Color32::from_gray(214));
            visuals.widgets.hovered.bg_fill = Color32::from_gray(150);
            visuals.widgets.active.bg_fill = Color32::from_gray(214);
            ui.add(configure(egui::Slider::new(value, range))
                .handle_shape(egui::style::HandleShape::Rect { aspect_ratio: 0.48 }))
        }).inner;
        let id = response.id.with("maximum_sweep");
        let now = ui.input(|i| i.time);
        let started = ui.data_mut(|d| {
            if *value != end || d.get_temp::<bool>(egui::Id::new("slider_reduce_motion")).unwrap_or(false) {
                d.remove::<f64>(id);
                return None;
            }
            if !was_full && response.changed() { d.insert_temp(id, now); }
            let start = d.get_temp::<f64>(id)?;
            if now - start >= 0.55 { d.remove::<f64>(id); return None; }
            Some(start)
        });
        let y = response.rect.center().y;
        let left = response.rect.left() + handle_half_width;
        let right = response.rect.left() + rail_width - handle_half_width;
        if ui.is_enabled() && *value == end && right > left && ui.is_rect_visible(response.rect) {
            let painter = ui.painter();
            let mut mesh = egui::Mesh::default();
            for (x, color) in [(left, Color32::from_gray(110)), (right, Color32::from_gray(230))] {
                mesh.colored_vertex(egui::pos2(x, y-1.5), color);
                mesh.colored_vertex(egui::pos2(x, y+1.5), color);
            }
            mesh.add_triangle(0, 2, 1);
            mesh.add_triangle(1, 2, 3);
            painter.add(mesh);
            let cap = egui::Rect::from_center_size(egui::pos2(right, y), egui::vec2(handle_half_width*2.0, 14.0));
            painter.rect_filled(cap, 3, Color32::from_gray(222));
            painter.vline(right, y-3.0..=y+3.0, (1.0, Color32::WHITE));

            if let Some(start) = started {
                let t = ((now - start) / 0.55) as f32;
                let x = egui::lerp(left..=right, 1.0 - (1.0-t).powi(3));
                let alpha = (215.0 * (std::f32::consts::PI*t).sin()) as u8;
                let light = Color32::from_rgba_unmultiplied(255, 255, 255, alpha);
                painter.hline((x-18.0).max(left)..=x, y, (2.0, light));
                painter.circle_filled(egui::pos2(x,y), 4.0, Color32::from_rgba_unmultiplied(255, 255, 255, alpha/3));
                painter.rect_stroke(cap.expand(1.0 + 4.0*t), 5, (1.0, light), egui::StrokeKind::Inside);
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(16));
            }
        }
        response
    }
}

pub fn labeled_slider(ui: &mut egui::Ui, label: &str, slider: impl egui::Widget) -> bool {
    let start = ui.cursor().min;
    let changed = labeled_slider_row(ui, label, slider);
    let rect = egui::Rect::from_min_max(start, egui::pos2(ui.max_rect().right(), ui.min_rect().bottom()));
    spotlight(ui, label, rect);
    changed
}

fn labeled_slider_row(ui: &mut egui::Ui, label: &str, slider: impl egui::Widget) -> bool {
    ui.push_id(label, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let label_width = (ui.available_width() * 0.36).clamp(52.0, 86.0);
            let caption = ui.add_sized([label_width, 19.0], egui::Label::new(
                RichText::new(label).size(11.5).color(Color32::from_gray(170))).truncate());
            caption.on_hover_text(label);
            // Leave room for the slider's editable value, but keep the control on one row.
            ui.spacing_mut().slider_width = (ui.available_width() - 58.0).max(32.0);
            ui.add(slider).changed()
        }).inner
    }).inner
}

pub fn primary(text: &str) -> FacetButton<'_> {
    let mut button = action(RichText::new(text).strong().color(TEXT));
    button.primary = true;
    button
}

pub fn capsule(text: &str, selected: bool) -> FacetButton<'_> {
    action(text).selected(selected).min_size(egui::vec2(34.0,24.0))
}

pub fn raised_surface(painter: &egui::Painter, rect: egui::Rect, radius: u8, fill: Color32, edge: Color32, rim: Color32) {
    let radius = radius.min(4);
    painter.rect_filled(rect, radius, fill);
    painter.rect_stroke(rect, radius, (1.0, edge), egui::StrokeKind::Inside);
    if rect.width() > 2.0 * f32::from(radius) {
        let rim_inset = f32::from(radius);
        painter.hline(rect.left() + rim_inset..=rect.right() - rim_inset, rect.top() + 1.0, (1.0, rim));
    }
}

pub fn asset_card(ui: &mut egui::Ui, title: &str, summary: &str, selected: bool,
    thumbnail: impl FnOnce(&egui::Painter, egui::Rect)) -> egui::Response {
    let (bounds, response) = ui.allocate_exact_size(egui::vec2(ui.available_width().max(10.0), 54.0), egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, selected, title));
    let painter = ui.painter_at(bounds);
    let hover = ui.ctx().animate_bool_responsive(response.id.with("hover"), response.hovered());
    let chosen = ui.ctx().animate_bool_responsive(response.id.with("selected"), selected || response.has_focus());
    let fill = PANEL.lerp_to_gamma(HEADER, hover).lerp_to_gamma(PANEL.lerp_to_gamma(accent(), 0.2), chosen);
    let stroke = BORDER.lerp_to_gamma(Color32::from_gray(180), hover).lerp_to_gamma(accent(), chosen * 0.6);
    painter.rect_filled(bounds.shrink2(egui::vec2(0.0, 1.0)), 3,
        if chosen <= 0.0 && hover <= 0.0 { PANEL } else { fill });
    painter.rect_stroke(bounds.shrink2(egui::vec2(0.0, 1.0)), 3,
        (1.0, if chosen > 0.0 { stroke } else { Color32::TRANSPARENT }), egui::StrokeKind::Inside);
    painter.hline(bounds.x_range(), bounds.bottom() - 0.5, (1.0, SEAM));
    if chosen > 0.0 {
        let half = (bounds.height() - 16.0) * 0.5 * chosen;
        painter.rect_filled(egui::Rect::from_min_max(
            egui::pos2(bounds.left() + 1.0, bounds.center().y - half),
            egui::pos2(bounds.left() + 4.0, bounds.center().y + half)), 2, fade(accent(), chosen));
    }
    if selected {
        painter.rect_filled(egui::Rect::from_min_max(egui::pos2(bounds.left() + 1.0, bounds.top() + 8.0),
            egui::pos2(bounds.left() + 4.0, bounds.bottom() - 8.0)), 2, accent());
    }
    let thumb_width = if bounds.width() < 150.0 { 34.0 } else { 48.0 };
    let thumb_height = thumb_width * 0.5625;
    let thumb = egui::Rect::from_min_size(egui::pos2(bounds.left() + 5.0, bounds.center().y - thumb_height / 2.0),
        egui::vec2(thumb_width, thumb_height));
    painter.rect_filled(thumb, 3, BG);
    thumbnail(&painter, thumb);
    let x = thumb.right() + 6.0;
    let text_width = (bounds.right() - x - 5.0).max(1.0);
    for (text, size, color, y) in [(title, 13.0, TEXT, 8.0), (summary, 11.0, TEXT_DIM, 30.0)] {
        let mut layout = egui::text::LayoutJob::simple(text.into(), egui::FontId::proportional(size), color, text_width);
        layout.wrap.max_rows = 1;
        layout.wrap.break_anywhere = true;
        painter.galley(egui::pos2(x, bounds.top() + y), painter.layout_job(layout), color);
    }
    response.on_hover_text(format!("{title}\n{summary}"))
}

/// Bin-view tile: a 16:9 thumbnail with the name and a detail line beneath.
/// Two tiles per row in a normal pool, three when it is wide.
pub fn asset_tile(ui: &mut egui::Ui, title: &str, summary: &str, selected: bool,
    thumbnail: impl FnOnce(&egui::Painter, egui::Rect)) -> egui::Response {
    let full = ui.max_rect().width();
    let gap = ui.spacing().item_spacing.x;
    let columns = if full >= 360.0 { 3.0 } else { 2.0 };
    let width = ((full - gap * (columns - 1.0)) / columns).floor().max(60.0);
    let thumb_height = (width * 9.0 / 16.0).round();
    let (bounds, response) = ui.allocate_exact_size(egui::vec2(width, thumb_height + 36.0), egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, selected, title));
    let painter = ui.painter_at(bounds.expand(3.0));
    let hover = ui.ctx().animate_bool_responsive(response.id.with("hover"), response.hovered());
    let chosen = ui.ctx().animate_bool_responsive(response.id.with("selected"), selected || response.has_focus());
    let thumb = egui::Rect::from_min_size(bounds.min, egui::vec2(width, thumb_height));
    painter.rect_filled(thumb, 3, BG);
    thumbnail(&painter.with_clip_rect(thumb), thumb);
    if hover > 0.0 { painter.rect_filled(thumb, 3, fade(Color32::from_white_alpha(18), hover)); }
    let ring = BORDER.lerp_to_gamma(Color32::from_gray(150), hover * 0.6).lerp_to_gamma(accent_ink(), chosen);
    painter.rect_stroke(thumb, 3, (if chosen > 0.0 { 2.0 } else { 1.0 }, ring), egui::StrokeKind::Outside);
    for (text, size, color, y) in [(title, 12.0, TEXT, 4.0), (summary, 10.5, TEXT_DIM, 20.0)] {
        let mut layout = egui::text::LayoutJob::simple(text.into(), egui::FontId::proportional(size), color, width);
        layout.wrap.max_rows = 1;
        layout.wrap.break_anywhere = true;
        painter.galley(egui::pos2(bounds.left(), thumb.bottom() + y), painter.layout_job(layout), color);
    }
    response.on_hover_text(format!("{title}\n{summary}"))
}

pub fn asset_icon(painter: &egui::Painter, rect: egui::Rect, label: &str) {
    painter.text(rect.center(), egui::Align2::CENTER_CENTER, label, egui::FontId::monospace(10.0), TEXT);
}

pub fn lyric_row_layout(ui: &mut egui::Ui, style: &mut crate::model::Style) -> bool {
    let mut changed = false;
    ui.separator();
    ui.label(RichText::new("Lyric row layout").strong());
    let width = ((ui.available_width() - ui.spacing().item_spacing.x) / 2.0).max(20.0);
    egui::Grid::new("lyric_row_layout").num_columns(2).show(ui, |ui| {
        for (index, (value, label)) in [
            ("normal", "Original"), ("stack3", "3 rows"),
            ("stack2", "2 rows"), ("single", "Single row"),
        ].into_iter().enumerate() {
            if ui.add_sized([width, 38.0], option_button(style.layout == value, label)).clicked()
                && style.layout != value
            {
                style.layout = value.into();
                changed = true;
            }
            if index % 2 == 1 { ui.end_row(); }
        }
    });
    changed
}

pub fn caption_position(ui: &mut egui::Ui, style: &mut crate::model::Style) -> bool {
    use crate::model::{HorizontalPosition::{Left, Center, Right}, VerticalPosition::{Top, Middle, Bottom}};

    let mut changed = false;
    egui::ComboBox::from_label("Horizontal").icon(crate::workspace_ui::chevron).selected_text(match style.horizontal {
        Left => "Left", Center => "Center", Right => "Right",
    }).show_ui(ui, |ui| {
        for (value, label) in [(Left, "Left"), (Center, "Center"), (Right, "Right")] {
            changed |= crate::workspace_ui::choice(ui, &mut style.horizontal, value, label).changed();
        }
    });

    let mut vertical = style.vertical_position();
    egui::ComboBox::from_label("Vertical").icon(crate::workspace_ui::chevron).selected_text(match vertical {
        Top => "Top", Middle => "Middle", Bottom => "Bottom",
    }).show_ui(ui, |ui| {
        for (value, label) in [(Top, "Top"), (Middle, "Middle"), (Bottom, "Bottom")] {
            changed |= crate::workspace_ui::choice(ui, &mut vertical, value, label).changed();
        }
    });
    changed |= ui.add(crate::workspace_ui::compact_slider(&mut style.margin, 0.0..=30.0, |s| s.text("Margin %"))).changed();

    if changed {
        style.vertical = Some(vertical);
        style.center = vertical == Middle;
        style.text_position_pct = None;
    }

    let mut custom = style.text_position_pct.is_some();
    if ui.checkbox(&mut custom, "Custom position").changed() {
        style.text_position_pct = custom.then(|| style.anchor_pct());
        changed = true;
    }
    if let Some([x, y]) = &mut style.text_position_pct {
        changed |= ui.add(crate::workspace_ui::compact_slider(x, 0.0..=100.0, |s| s.text("X %"))).changed();
        changed |= ui.add(crate::workspace_ui::compact_slider(y, 0.0..=100.0, |s| s.text("Y %"))).changed();
    }
    changed
}

#[cfg(test)]
mod slider_tests {
    use super::*;

    #[test]
    fn borderless_window_has_a_visible_inner_edge() {
        let ctx = egui::Context::default();
        let output = ctx.run(egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))),
            ..Default::default()
        }, |ctx| window_border(ctx));
        let edge = output.shapes.iter().find_map(|entry| match &entry.shape {
            egui::Shape::Rect(rect) if rect.stroke.color == Color32::from_gray(104) => Some(rect),
            _ => None,
        }).expect("window border");
        assert_eq!(edge.stroke.width, 1.25);
        assert!(ctx.content_rect().contains_rect(edge.rect));
    }

    #[test]
    fn brand_is_compact_and_reduced_motion_skips_its_reveal() {
        let ctx = egui::Context::default();
        ctx.style_mut(|style| style.animation_time = 0.0);
        let mut bounds = egui::Rect::NOTHING;
        let output = ctx.run(egui::RawInput { time: Some(0.0), ..Default::default() }, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                bounds = brand_lockup(ui, egui::TextureId::Managed(0), false).rect;
            });
        });
        assert!(bounds.width() < 140.0 && bounds.height() <= 35.0);
        for label in ["SL-ENVY", "STUDIO 0.9.0"] {
            assert!(output.shapes.iter().any(|entry| matches!(&entry.shape,
                egui::Shape::Text(text) if text.galley.text() == label)), "missing {label}");
        }
    }

    #[test]
    fn timeline_labels_stay_within_short_items() {
        let ctx = egui::Context::default();
        let rect = egui::Rect::from_min_size(egui::pos2(20.0,20.0),egui::vec2(43.0,32.0));
        let output = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                timeline_item(ui.painter(),rect,"Cinematic bars with a long label",accent(),false);
            });
        });
        let text = output.shapes.iter().find(|shape| matches!(shape.shape,egui::Shape::Text(_))).unwrap();
        assert!(rect.contains_rect(text.clip_rect));
        if let egui::Shape::Text(text) = &text.shape {
            assert!(text.galley.size().x <= rect.width());
            assert_eq!(text.galley.rows.len(),1);
        }
    }

    #[test]
    #[ignore = "checks the pre-0.9 layout and button faces; rewrite for the studio layout"]
    fn matte_button_hover_and_click_preserve_toggle_behavior() {
        let ctx = egui::Context::default();
        let mut rect = egui::Rect::NOTHING;
        let mut selected = false;
        let mut frame = |time, events| {
            ctx.run(egui::RawInput { time: Some(time), events, ..Default::default() }, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    rect = toggle(ui, &mut selected, "Snap").rect;
                });
            })
        };
        let idle = frame(0.0, vec![]);
        let pos = egui::pos2(25.0, 22.0);
        frame(0.016, vec![egui::Event::PointerMoved(pos)]);
        // Hover now eases in, so sample it once the animation has settled.
        let hovered = frame(0.5, vec![]);
        let border_painted = |output: &egui::FullOutput, border: Color32| output.shapes.iter()
            .any(|entry| matches!(&entry.shape, egui::Shape::Vec(parts) if parts.iter()
                .any(|part| matches!(part, egui::Shape::Rect(rect) if rect.stroke.color == border))));
        let normal_border = Color32::from_gray(92);
        let hover_border = normal_border.lerp_to_gamma(Color32::WHITE, 0.6);
        assert!(border_painted(&idle, normal_border));
        assert!(border_painted(&hovered, hover_border));
        let press = |pressed| egui::Event::PointerButton {
            pos, pressed, button: egui::PointerButton::Primary, modifiers: Default::default(),
        };
        frame(0.5, vec![press(true)]);
        frame(0.516, vec![press(false)]);
        drop(frame);
        assert!(selected);
        assert!(rect.contains(pos));
    }

    #[test]
    #[ignore = "checks the pre-0.9 layout and button faces; rewrite for the studio layout"]
    fn button_keyboard_focus_and_activation_respect_enabled_state() {
        let ctx = egui::Context::default();
        let mut click_count = 0;
        let mut frame = |key: Option<egui::Key>, enabled| {
            ctx.run(egui::RawInput {
                events: key.into_iter().map(|key| egui::Event::Key {
                    key, physical_key: None, pressed: true, repeat: false, modifiers: Default::default(),
                }).collect(),
                ..Default::default()
            }, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let response = ui.add_enabled(enabled, primary("Play"));
                    click_count += usize::from(response.clicked());
                });
            })
        };
        frame(None::<egui::Key>, true);
        let focused = frame(Some(egui::Key::Tab), true);
        assert!(focused.shapes.iter().any(|entry| matches!(&entry.shape, egui::Shape::Vec(parts) if parts.iter()
            .any(|part| matches!(part, egui::Shape::Rect(rect) if rect.stroke.color == Color32::WHITE)))));
        frame(Some(egui::Key::Enter), true);
        frame(Some(egui::Key::Enter), false);
        assert_eq!(click_count, 1);
    }

    #[test]
    fn full_track_gradient_ends_at_the_handle_with_an_editable_value() {
        for width in [48.0, 160.0] {
            let ctx = egui::Context::default();
            let mut value = 100;
            let output = ctx.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.spacing_mut().slider_width = width;
                    ui.add(compact_slider(&mut value, 0..=100, |s| s.text("Opacity")));
                });
            });
            let tip = output.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Mesh(mesh) if mesh.vertices.len() == 4
                    && mesh.vertices[2].color == Color32::from_gray(230) =>
                        Some(mesh.vertices[2].pos + egui::vec2(0.0, 1.5)),
                _ => None,
            }).unwrap();
            let thumb = output.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Rect(r) if r.stroke.color == Color32::from_gray(214)
                    && r.rect.height() > r.rect.width() => Some(r.rect.center()),
                _ => None,
            }).unwrap();
            assert!(tip.distance(thumb) < 1.0, "gradient {tip:?}, thumb {thumb:?}");
        }
    }

    #[test]
    #[ignore = "checks the pre-0.9 layout and button faces; rewrite for the studio layout"]
    fn hover_eases_out_unless_motion_is_reduced() {
        for reduced in [false, true] {
            let ctx = egui::Context::default();
            ctx.style_mut(|style| style.animation_time = if reduced { 0.0 } else { 0.13 });
            let mut selected = false;
            let mut frame = |time, events| {
                ctx.run(egui::RawInput { time: Some(time), events, ..Default::default() }, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| { toggle(ui, &mut selected, "Snap"); });
                })
            };
            let border = |output: &egui::FullOutput| output.shapes.iter().find_map(|entry| match &entry.shape {
                egui::Shape::Vec(parts) => parts.iter().find_map(|part| match part {
                    egui::Shape::Rect(rect) if rect.stroke.width > 0.0 => Some(rect.stroke.color),
                    _ => None,
                }),
                _ => None,
            }).unwrap().r();
            let normal = Color32::from_gray(92).r();
            let hover = Color32::from_gray(92).lerp_to_gamma(Color32::WHITE, 0.6).r();
            let pos = egui::pos2(25.0, 22.0);
            let away = egui::Event::PointerMoved(egui::pos2(400.0, 400.0));
            assert_eq!(border(&frame(0.0, vec![])), normal);
            frame(0.016, vec![egui::Event::PointerMoved(pos)]);
            assert_eq!(border(&frame(0.5, vec![])), hover);
            let midway = border(&frame(0.508, vec![away.clone()]));
            if reduced {
                assert_eq!(midway, normal, "reduced motion must not interpolate");
            } else {
                assert!(midway > normal && midway < hover, "expected an eased border, got {midway}");
            }
            assert_eq!(border(&frame(0.9, vec![away])), normal);
        }
    }

    #[test]
    fn maximum_sweep_runs_once_and_respects_reduced_motion() {
        for reduced in [false, true] {
            let ctx = egui::Context::default();
            ctx.data_mut(|d| d.insert_temp(egui::Id::new("slider_reduce_motion"), reduced));
            let mut value = 0;
            let mut frame = |time, events| {
                let mut result = None;
                let _ = ctx.run(egui::RawInput {time: Some(time), events, ..Default::default()}, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let response = ui.add(compact_slider(&mut value, 0..=10, |s| s.show_value(false)));
                        let started = ui.data(|d| d.get_temp::<f64>(response.id.with("maximum_sweep")));
                        result = Some((response.rect, value, started));
                    });
                });
                result.unwrap()
            };
            let (rect, _, started) = frame(0.0, vec![]);
            assert!(started.is_none());
            let pos = egui::pos2(rect.right()-1.0, rect.center().y);
            let button = |pressed| egui::Event::PointerButton {
                pos, pressed, button: egui::PointerButton::Primary, modifiers: Default::default(),
            };
            let (_, at, start) = frame(0.1, vec![egui::Event::PointerMoved(pos), button(true)]);
            assert_eq!(at, 10);
            assert_eq!(start, (!reduced).then_some(0.1));
            assert_eq!(frame(0.2, vec![button(false)]).2, start);
            assert_eq!(frame(0.8, vec![]).2, None);
        }
    }
}
