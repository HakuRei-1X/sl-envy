//! The Sl-Envy blob: an electric-blue metaball core with four lobes that knead
//! outward in an X and are pulled back in. Used by the startup sequence and,
//! looped, as the idle program-monitor animation on pure black.

use eframe::egui::{self, Color32, ColorImage, TextureHandle, TextureOptions};
use std::time::Instant;

pub const BLUE: Color32 = Color32::from_rgb(54, 124, 255);

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Renders the blob into an `n`×`n` image with a transparent background.
/// `reach` 0..1 is how far the lobes are pulled out, `twist` their angle,
/// `core` the core radius (fraction of the image), `brightness` 0..1.
pub fn goo_image(n: usize, reach: f32, twist: f32, core: f32, brightness: f32) -> ColorImage {
    let mut balls = vec![(0.0_f32, 0.0_f32, core * (1.0 - 0.18 * reach))];
    for i in 0..4 {
        let a = twist + i as f32 * std::f32::consts::FRAC_PI_2;
        let d = 0.36 * reach;
        balls.push((a.cos() * d, a.sin() * d, 0.085 * (0.25 + 0.75 * reach)));
    }
    let aa = 7.0 / n as f32;
    let mut pixels = Vec::with_capacity(n * n);
    for py in 0..n {
        let y = (py as f32 + 0.5) / n as f32 - 0.5;
        for px in 0..n {
            let x = (px as f32 + 0.5) / n as f32 - 0.5;
            let field: f32 = balls.iter().map(|&(bx, by, r)| r * r / ((x - bx).powi(2) + (y - by).powi(2) + 1e-5)).sum();
            // Crisp, about one-pixel anti-aliased edge; no glow, so there is no gradient
            // halo and nothing to reveal the texture's square bounds.
            let alpha = (smoothstep(1.0 - aa, 1.0 + aa, field) * brightness.clamp(0.0, 1.0) * 255.0) as u8;
            pixels.push(Color32::from_rgba_unmultiplied(BLUE.r(), BLUE.g(), BLUE.b(), alpha));
        }
    }
    ColorImage { size: [n, n], source_size: egui::vec2(n as f32, n as f32), pixels }
}

/// Idle program-monitor loop: the startup blob kneading forever on pure black.
pub struct Blobs {
    texture: Option<TextureHandle>,
    started: Instant,
}

impl Default for Blobs {
    fn default() -> Self { Self { texture: None, started: Instant::now() } }
}

const CYCLE: f32 = 3.2;

impl Blobs {
    pub fn paint(&mut self, ui: &egui::Ui, rect: egui::Rect) {
        if !rect.is_positive() { return; }
        let ctx = ui.ctx();
        let still = ctx.style().animation_time <= 0.0;
        let t = if still { CYCLE * 0.35 } else { self.started.elapsed().as_secs_f32() };
        let u = (t / CYCLE).fract();
        // Knead for most of the cycle, then rest as a single gently breathing dot.
        let reach = if u < 0.72 { (u / 0.72 * std::f32::consts::PI).sin().powf(0.8) } else { 0.0 };
        // A quarter turn per cycle: the X is symmetric, so the loop is seamless.
        let twist = std::f32::consts::FRAC_PI_4 + (t / CYCLE) * std::f32::consts::FRAC_PI_2;
        let breathe = 1.0 + 0.05 * (u * std::f32::consts::TAU).sin();
        let size = rect.width().min(rect.height()) * 0.36;
        let n = ((size * ctx.pixels_per_point()).round() as usize).clamp(64, 420);
        let image = goo_image(n, reach, twist, 0.15 * breathe, 0.85);
        match &mut self.texture {
            Some(texture) => texture.set(image, TextureOptions::LINEAR),
            slot => *slot = Some(ctx.load_texture("idle_goo", image, TextureOptions::LINEAR)),
        }
        if let Some(texture) = &self.texture {
            let area = egui::Rect::from_center_size(rect.center() - egui::vec2(0.0, rect.height() * 0.06), egui::Vec2::splat(size));
            ui.painter().image(texture.id(), area, egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)), Color32::WHITE);
        }
        if !still { ctx.request_repaint_after(std::time::Duration::from_millis(16)); }
    }
}
