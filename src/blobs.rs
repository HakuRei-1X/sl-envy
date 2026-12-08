//! Idle program-monitor animation: soft electric-blue metaballs drifting over a
//! near-black field. They stretch toward each other, merge into one shape and
//! pull apart again. Every motion term is periodic in LOOP_SECONDS, so the loop
//! is seamless. Rendered on the CPU at low resolution and scaled up with linear
//! filtering, which keeps the edges soft and costs well under a millisecond.

use eframe::egui::{self, Color32, ColorImage, TextureHandle, TextureOptions};
use std::time::Instant;

const LOOP_SECONDS: f32 = 16.0;
const BACKGROUND: [f32; 3] = [5.0, 7.0, 13.0];
const BLUE: [f32; 3] = [54.0, 124.0, 255.0];
const CORE: [f32; 3] = [150.0, 196.0, 255.0];

pub struct Blobs {
    texture: Option<TextureHandle>,
    started: Instant,
}

impl Default for Blobs {
    fn default() -> Self { Self { texture: None, started: Instant::now() } }
}

struct Ball { x: f32, y: f32, r: f32 }

fn balls(t: f32, aspect: f32) -> Vec<Ball> {
    let s = t / LOOP_SECONDS * std::f32::consts::TAU;
    // 1 = spread out, ~0.12 = merged into one shape at mid-loop.
    let spread = 0.64 + 0.40 * s.cos();
    let drift = 0.12 * s.sin();
    let specs: [(f32, i32, f32, f32); 5] = [
        (0.0, 1, 0.105, 0.0), (1.3, -1, 0.085, 1.7), (2.5, 2, 0.095, 3.1), (3.8, -2, 0.08, 0.9), (5.0, 1, 0.1, 2.4),
    ];
    specs.iter().map(|&(base, turns, r, phase)| {
        let a = base + turns as f32 * s + 0.5 * (s + phase).sin();
        let wobble = 1.0 + 0.18 * (2.0 * s + phase).sin();
        Ball {
            x: 0.5 * aspect + drift * aspect + spread * 0.34 * aspect * a.cos() * wobble,
            y: 0.5 + spread * 0.27 * a.sin() * wobble,
            r: r * (1.0 + 0.12 * (s * 2.0 + phase * 2.0).cos()),
        }
    }).collect()
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl Blobs {
    pub fn paint(&mut self, ui: &egui::Ui, rect: egui::Rect) {
        if !rect.is_positive() { return; }
        let ctx = ui.ctx();
        let still = ctx.style().animation_time <= 0.0;
        let t = if still { LOOP_SECONDS * 0.18 } else { self.started.elapsed().as_secs_f32() % LOOP_SECONDS };
        let aspect = (rect.width() / rect.height()).clamp(0.5, 4.0);
        let height = 112usize;
        let width = ((height as f32 * aspect).round() as usize).clamp(32, 448);
        let balls = balls(t, aspect);
        let mut pixels = Vec::with_capacity(width * height);
        for py in 0..height {
            let y = (py as f32 + 0.5) / height as f32;
            for px in 0..width {
                let x = (px as f32 + 0.5) / width as f32 * aspect;
                let field: f32 = balls.iter().map(|b| {
                    let d2 = (x - b.x).powi(2) + (y - b.y).powi(2);
                    b.r * b.r / (d2 + 1e-4)
                }).sum();
                let body = smoothstep(0.82, 1.08, field);
                let halo = (field * 0.32).min(0.55) * (1.0 - body);
                let core = smoothstep(2.6, 9.0, field) * 0.85;
                let mut rgb = [0.0; 3];
                for c in 0..3 {
                    let lit = BLUE[c] + (CORE[c] - BLUE[c]) * core;
                    rgb[c] = BACKGROUND[c] + (lit - BACKGROUND[c]) * (body * 0.92 + halo * 0.45);
                }
                pixels.push(Color32::from_rgb(rgb[0] as u8, rgb[1] as u8, rgb[2] as u8));
            }
        }
        let image = ColorImage { size: [width, height], source_size: egui::vec2(width as f32, height as f32), pixels };
        match &mut self.texture {
            Some(texture) if texture.size() == [width, height] => texture.set(image, TextureOptions::LINEAR),
            slot => *slot = Some(ctx.load_texture("idle_blobs", image, TextureOptions::LINEAR)),
        }
        if let Some(texture) = &self.texture {
            ui.painter().image(texture.id(), rect, egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)), Color32::WHITE);
        }
        if !still { ctx.request_repaint_after(std::time::Duration::from_millis(16)); }
    }
}
