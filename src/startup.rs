use eframe::egui::{self, Color32, ColorImage, TextureHandle, TextureOptions};
use std::time::{Duration, Instant};

// Startup sequence (seconds), blob-only, no wordmark:
//   0.00-0.45  a single electric-blue dot pops in on near-black
//   0.45-2.35  gooey lobes stretch out of the dot in an X, twist, and are pulled
//              back in (twice), like liquid being kneaded
//   2.35-2.90  the dot swells and floods the screen blue; a grid of dark
//              polka dots blooms across the flood
//   2.90-3.70  the blue sheet breaks into a halftone grid of dots that shrink
//              away, revealing the editor underneath
const POP_END: f32 = 0.45;
const GOO_END: f32 = 2.35;
const FLOOD_END: f32 = 2.90;
const DURATION: f32 = 3.70;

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

fn ease_in(value: f32) -> f32 { value.clamp(0.0, 1.0).powi(3) }

fn phase(t: f32, start: f32, end: f32) -> f32 { ((t - start) / (end - start)).clamp(0.0, 1.0) }

/// Overshooting pop used when the dot first appears.
fn pop(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0) - 1.0;
    1.0 + 2.7 * x.powi(3) + 1.7 * x.powi(2)
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[derive(Default)]
pub struct Splash {
    started: Option<Instant>,
    skipped_at: Option<f32>,
    finished: bool,
    goo: Option<TextureHandle>,
}

impl Splash {
    /// Renders the central metaball (one core plus four lobes) into a small texture.
    fn paint_goo(&mut self, ctx: &egui::Context, painter: &egui::Painter, center: egui::Pos2, unit: f32, t: f32) {
        const N: usize = 96;
        let k = phase(t, POP_END, GOO_END);
        // Two knead cycles: lobes reach out, twist a quarter turn, retract.
        let cycle = (k * 2.0).fract();
        let reach = (cycle * std::f32::consts::PI).sin().powf(0.8) * if k >= 1.0 { 0.0 } else { 1.0 };
        let twist = std::f32::consts::FRAC_PI_4 + ease(k) * std::f32::consts::PI;
        let core_r = 0.16 * pop(phase(t, 0.0, POP_END)).max(0.0);
        let breathe = 1.0 + 0.06 * (t * 9.0).sin() * (1.0 - k);
        let mut balls = vec![(0.0_f32, 0.0_f32, core_r * breathe * (1.0 - 0.18 * reach))];
        for i in 0..4 {
            let a = twist + i as f32 * std::f32::consts::FRAC_PI_2;
            let d = 0.36 * reach;
            balls.push((a.cos() * d, a.sin() * d, 0.085 * (0.25 + 0.75 * reach)));
        }
        let mut pixels = Vec::with_capacity(N * N);
        for py in 0..N {
            let y = (py as f32 + 0.5) / N as f32 - 0.5;
            for px in 0..N {
                let x = (px as f32 + 0.5) / N as f32 - 0.5;
                let field: f32 = balls.iter().map(|&(bx, by, r)| r * r / ((x - bx).powi(2) + (y - by).powi(2) + 1e-5)).sum();
                let a = smoothstep(0.9, 1.1, field);
                let glow = (field * 0.18).min(0.35) * (1.0 - a);
                // Fade to nothing before the texture edge so no square outline shows.
                let edge = 1.0 - smoothstep(0.40, 0.49, x.abs().max(y.abs()));
                let alpha = (a + glow).min(1.0) * edge;
                pixels.push(Color32::from_rgba_unmultiplied(BLUE.r(), BLUE.g(), BLUE.b(), (alpha * 255.0) as u8));
            }
        }
        let image = ColorImage { size: [N, N], source_size: egui::vec2(N as f32, N as f32), pixels };
        match &mut self.goo {
            Some(texture) => texture.set(image, TextureOptions::LINEAR),
            slot => *slot = Some(ctx.load_texture("startup_goo", image, TextureOptions::LINEAR)),
        }
        if let Some(texture) = &self.goo {
            let rect = egui::Rect::from_center_size(center, egui::Vec2::splat(unit));
            painter.image(texture.id(), rect, egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)), Color32::WHITE);
        }
    }

    pub fn show(&mut self, ctx: &egui::Context) -> bool {
        if self.finished {
            return false;
        }
        if self.started.is_none() && !system_animations_enabled() {
            self.finished = true;
            return false;
        }
        let mut t = self.started.get_or_insert_with(Instant::now).elapsed().as_secs_f32();
        // Any click or key press jumps to the flood and reveal.
        if self.skipped_at.is_none() && t > 0.2 && t < GOO_END && ctx.input(|i| i.pointer.any_pressed()
            || i.events.iter().any(|e| matches!(e, egui::Event::Key { pressed: true, .. }))) {
            self.skipped_at = Some(t);
        }
        if let Some(at) = self.skipped_at { t = GOO_END + (t - at).max(0.0); }
        if t >= DURATION {
            self.finished = true;
            self.goo = None;
            return false;
        }
        let rect = ctx.content_rect();
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("startup_splash")));
        let center = rect.center();
        let unit = rect.width().min(rect.height()) * 0.42;
        let diagonal = rect.size().length() * 0.5;
        let cell = (rect.width().max(rect.height()) / 18.0).max(24.0);

        if t < FLOOD_END {
            painter.rect_filled(rect, 0, NIGHT);
        }
        if t < GOO_END {
            self.paint_goo(ctx, &painter, center, unit, t);
        } else if t < FLOOD_END {
            // The dot swells until it floods the window.
            let f = ease_in(phase(t, GOO_END, FLOOD_END));
            let radius = unit * 0.16 + (diagonal * 1.05 - unit * 0.16) * f;
            painter.circle_filled(center, radius, BLUE);
            // Dark polka dots bloom inside the flood, rippling out from the centre.
            let cols = (rect.width() / cell).ceil() as i32 + 1;
            let rows = (rect.height() / cell).ceil() as i32 + 1;
            for row in 0..rows {
                for col in 0..cols {
                    let offset = if row % 2 == 0 { 0.0 } else { cell * 0.5 };
                    let p = egui::pos2(rect.left() + col as f32 * cell + offset, rect.top() + row as f32 * cell);
                    let d = (p - center).length();
                    if d > radius - cell * 0.4 { continue; }
                    let local = ((radius - d) / (cell * 3.0)).clamp(0.0, 1.0);
                    painter.circle_filled(p, cell * 0.16 * ease(local), NIGHT);
                }
            }
        } else {
            // Halftone reveal: the blue sheet becomes a grid of dots that shrink away,
            // starting at the centre, so the editor shows through the gaps.
            let r = phase(t, FLOOD_END, DURATION);
            let cols = (rect.width() / cell).ceil() as i32 + 1;
            let rows = (rect.height() / cell).ceil() as i32 + 1;
            for row in 0..rows {
                for col in 0..cols {
                    let offset = if row % 2 == 0 { 0.0 } else { cell * 0.5 };
                    let p = egui::pos2(rect.left() + col as f32 * cell + offset, rect.top() + row as f32 * cell);
                    let delay = (p - center).length() / diagonal * 0.45;
                    let local = ((r - delay) / 0.55).clamp(0.0, 1.0);
                    let size = cell * 0.78 * (1.0 - ease(local));
                    if size > 0.3 {
                        painter.circle_filled(p, size, BLUE);
                        painter.circle_filled(p, (cell * 0.16).min(size * 0.5) * (1.0 - local), NIGHT);
                    }
                }
            }
        }
        ctx.request_repaint_after(Duration::from_millis(16));
        // Keep the editor hidden until the reveal starts.
        t < FLOOD_END
    }
}
