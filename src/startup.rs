use eframe::egui::{self, Color32};
use std::time::{Duration, Instant};

// Startup sequence (seconds):
//   0.00-1.10  a single electric-blue dot pulses on near-black
//   1.10-1.85  the dot stretches into a waving ribbon
//   1.85-2.70  the ribbon folds into the letters of "sl-envy", left to right
//   2.70-3.00  the hyphen snaps into place last
//   3.00-3.45  the blue wordmark holds
//   3.45-4.05  its glow fades and the editor comes into view
const PULSE_END: f32 = 1.10;
const RIBBON_END: f32 = 1.85;
const LETTERS_END: f32 = 2.70;
const HYPHEN_END: f32 = 3.00;
const HOLD_END: f32 = 3.45;
const DURATION: f32 = 4.05;

const NIGHT: Color32 = Color32::from_rgb(5, 7, 13);
const BLUE: Color32 = Color32::from_rgb(54, 124, 255);

pub(crate) fn system_animations_enabled() -> bool {
    #[link(name = "user32")]
    extern "system" {
        fn SystemParametersInfoW(action: u32, param: u32, result: *mut i32, flags: u32) -> i32;
    }
    let mut animations = 1;
    const SPI_GETCLIENTAREAANIMATION: u32 = 0x1042;
    unsafe {
        SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &mut animations, 0);
    }
    animations != 0
}

fn ease(value: f32) -> f32 {
    let value = value.clamp(0.0, 1.0);
    value * value * (3.0 - 2.0 * value)
}

fn phase(t: f32, start: f32, end: f32) -> f32 { ((t - start) / (end - start)).clamp(0.0, 1.0) }

/// Ease-out with a small overshoot, used for the hyphen snapping into place.
fn snap(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0) - 1.0;
    1.0 + 2.7 * x.powi(3) + 1.7 * x.powi(2)
}

fn alpha(color: Color32, amount: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), (255.0 * amount.clamp(0.0, 1.0)) as u8)
}

/// Soft glow: stacked translucent discs.
fn glow_dot(painter: &egui::Painter, center: egui::Pos2, radius: f32, strength: f32) {
    for (scale, a) in [(4.2, 0.05), (3.0, 0.08), (2.1, 0.14), (1.45, 0.24)] {
        painter.circle_filled(center, radius * scale, alpha(BLUE, a * strength));
    }
    painter.circle_filled(center, radius, BLUE);
    painter.circle_filled(center, radius * 0.45, alpha(Color32::from_rgb(190, 214, 255), 0.9 * strength));
}

#[derive(Default)]
pub struct Splash {
    started: Option<Instant>,
    skipped_at: Option<f32>,
    finished: bool,
}

impl Splash {
    pub fn show(&mut self, ctx: &egui::Context) -> bool {
        if self.finished {
            return false;
        }
        if self.started.is_none() && !system_animations_enabled() {
            self.finished = true;
            return false;
        }
        let mut t = self.started.get_or_insert_with(Instant::now).elapsed().as_secs_f32();
        // Any click or key press skips straight to the fade-out.
        if self.skipped_at.is_none() && t > 0.2 && t < HOLD_END && ctx.input(|i| i.pointer.any_pressed()
            || i.events.iter().any(|e| matches!(e, egui::Event::Key { pressed: true, .. }))) {
            self.skipped_at = Some(t);
        }
        if let Some(at) = self.skipped_at { t = HOLD_END + (t - at).max(0.0) * 1.6; }
        if t >= DURATION {
            self.finished = true;
            return false;
        }
        let rect = ctx.content_rect();
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("startup_splash")));
        let fade = ease(phase(t, HOLD_END, DURATION));
        let reveal = 1.0 - fade;
        painter.rect_filled(rect, 0, alpha(NIGHT, reveal));
        let center = rect.center();

        // Wordmark layout: "sl", a gap for the hyphen, "envy".
        let size = (rect.width() * 0.07).clamp(40.0, 96.0);
        let font = egui::FontId::proportional(size);
        let letters: Vec<(char, f32)> = "sl envy".chars().map(|c| {
            let w = if c == ' ' { size * 0.42 } else { painter.layout_no_wrap(c.to_string(), font.clone(), BLUE).size().x };
            (c, w)
        }).collect();
        let spacing = size * 0.03;
        let total: f32 = letters.iter().map(|(_, w)| w + spacing).sum::<f32>() - spacing;
        let left = center.x - total / 2.0;
        let mid_y = center.y + size * 0.08;

        if t < PULSE_END {
            let pulse = 0.5 + 0.5 * (t * std::f32::consts::TAU * 1.6).sin();
            let appear = ease(t / 0.25);
            glow_dot(&painter, center, (5.5 + 2.0 * pulse) * appear, 0.6 + 0.4 * pulse);
        } else if t < LETTERS_END {
            // Ribbon: a waving line that stretches out, then is consumed as the letters form.
            let stretch = ease(phase(t, PULSE_END, RIBBON_END));
            let fold = ease(phase(t, RIBBON_END, LETTERS_END));
            let half = total / 2.0 * stretch;
            let x0 = (center.x - half).max(left + total * fold);
            let x1 = center.x + half;
            if x1 > x0 + 1.0 {
                let steps = 64;
                let amplitude = size * 0.16 * (1.0 - fold) * stretch;
                let points: Vec<egui::Pos2> = (0..=steps).map(|i| {
                    let u = i as f32 / steps as f32;
                    let x = x0 + (x1 - x0) * u;
                    let y = mid_y + amplitude * ((x - left) / total * 9.0 - t * 7.0).sin();
                    egui::pos2(x, y)
                }).collect();
                let thickness = (size * 0.10 * (1.0 - 0.5 * stretch)).max(2.0);
                painter.add(egui::Shape::line(points.clone(), egui::Stroke::new(thickness * 3.2, alpha(BLUE, 0.12))));
                painter.add(egui::Shape::line(points, egui::Stroke::new(thickness, BLUE)));
            }
            if t < RIBBON_END { glow_dot(&painter, center, 4.0 * (1.0 - stretch) + 0.01, 0.6); }
        }

        if t >= RIBBON_END {
            let glow = 1.0 - fade;
            let mut x = left;
            let count = letters.iter().filter(|(c, _)| *c != ' ').count() as f32;
            let mut index = 0.0;
            for &(c, w) in &letters {
                if c != ' ' {
                    // Letters fold out of the ribbon, left to right.
                    let start = RIBBON_END + (LETTERS_END - RIBBON_END - 0.25) * index / count;
                    let k = ease(phase(t, start, start + 0.3));
                    if k > 0.0 {
                        let rise = (1.0 - k) * size * 0.25;
                        let probe = painter.layout_no_wrap(c.to_string(), font.clone(), BLUE);
                        let pos = egui::pos2(x, center.y - probe.size().y / 2.0 + rise);
                        for (dx, dy) in [(-2.0, 0.0), (2.0, 0.0), (0.0, -2.0), (0.0, 2.0), (-1.5, -1.5), (1.5, 1.5), (1.5, -1.5), (-1.5, 1.5)] {
                            let halo = painter.layout_no_wrap(c.to_string(), font.clone(), alpha(BLUE, 0.13 * k * glow));
                            painter.galley(pos + egui::vec2(dx, dy), halo, Color32::TRANSPARENT);
                        }
                        let ink = alpha(BLUE.lerp_to_gamma(Color32::from_rgb(120, 168, 255), 0.25 * glow), k * reveal);
                        let glyph = painter.layout_no_wrap(c.to_string(), font.clone(), ink);
                        painter.galley(pos, glyph, Color32::TRANSPARENT);
                    }
                    index += 1.0;
                } else {
                    // The hyphen arrives last, dropping in from above with a snap.
                    let k = phase(t, LETTERS_END, HYPHEN_END);
                    if k > 0.0 {
                        let s = snap(k);
                        let target = egui::pos2(x + w / 2.0, mid_y);
                        let from = target + egui::vec2(size * 0.9, -size * 0.9);
                        let pos = from + (target - from) * s;
                        let bar = egui::Rect::from_center_size(pos, egui::vec2(w * 0.78, (size * 0.085).max(3.0)));
                        painter.rect_filled(bar.expand(3.0), 4, alpha(BLUE, 0.15 * glow));
                        painter.rect_filled(bar, 2, alpha(BLUE, ease(k * 3.0) * reveal));
                    }
                }
                x += w + spacing;
            }
        }
        ctx.request_repaint_after(Duration::from_millis(16));
        // Keep the editor hidden until the wordmark has held; let it show through the fade.
        t < HOLD_END
    }
}
