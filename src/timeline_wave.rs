use eframe::egui::{self, epaint::{PathShape, Tessellator}, Color32, Pos2, Shape, Stroke};
use std::sync::Arc;
use std::time::{Duration, Instant};

const CELL_WIDTH: f64 = 15.0;
const CELL_HEIGHT: f64 = 12.0;
const CYCLE_SECONDS: f64 = 4.8;
const HIGHLIGHT_LEVELS: usize = 31;
const OPACITY: f32 = 0.28;

struct Facet {
    vertices: [usize; 4],
    corners: usize,
    tone: usize,
    offset: f64,
    peak: f64,
}

#[derive(Clone, Copy, PartialEq)]
struct WaveFrame {
    rect: egui::Rect,
    tick: u64,
    opacity: f32,
    pixels_per_point: f32,
    accent: Color32,
}

/// The facets take the theme accent: dark tones are the accent dimmed,
/// highlights rise toward its readable (lighter) version.
fn facet_color(accent: Color32, tone: usize) -> Color32 {
    let k = (tone as f32 / 34.0).clamp(0.0, 1.0);
    Color32::from_gray(8).lerp_to_gamma(accent, k * 0.55)
}

fn highlight_color(accent: Color32, level: usize) -> Color32 {
    let k = level as f32 / HIGHLIGHT_LEVELS as f32;
    let ink = crate::accent_ink();
    Color32::from_gray(10).lerp_to_gamma(accent, (k * 1.6).min(1.0)).lerp_to_gamma(ink, ((k - 0.6) / 0.4).clamp(0.0, 1.0))
}

pub(crate) struct TimelineWave {
    dimensions: (usize, usize),
    positions: Vec<(f64, f64)>,
    phases: Vec<f64>,
    animated_positions: Vec<Pos2>,
    facets: Vec<Facet>,
    elapsed: Duration,
    last_frame: Option<Instant>,
    drawing: Option<(WaveFrame, Arc<egui::Mesh>)>,
    pub(crate) pace: f64,
}

impl Default for TimelineWave {
    fn default() -> Self {
        Self {
            dimensions: (0, 0),
            positions: Vec::new(),
            phases: Vec::new(),
            animated_positions: Vec::new(),
            facets: Vec::new(),
            elapsed: Duration::ZERO,
            last_frame: None,
            drawing: None,
            pace: 1.0,
        }
    }
}

pub(crate) fn wave_position(x: f64, y: f64) -> f64 {
    (0.56 * x + 0.94 * y + 9.0 * ((x - y) / 62.0).sin()) / 116.0
}

fn next_random(seed: &mut u32) -> f64 {
    *seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
    f64::from(*seed) / 4294967296.0
}

fn ease(value: f64) -> f64 {
    value * value * (3.0 - 2.0 * value)
}

impl Facet {
    fn highlight(&self, time: f64) -> usize {
        let age = (time - self.offset).rem_euclid(1.0);
        let rise = (age / 0.11).min(1.0);
        let fade = (1.0 - (age - 0.11).max(0.0) / 0.55).max(0.0);
        (HIGHLIGHT_LEVELS as f64 * self.peak * ease(rise) * ease(fade)).round() as usize
    }
}

impl TimelineWave {
    fn ensure_mesh(&mut self, size: egui::Vec2) {
        let columns = (f64::from(size.x) / CELL_WIDTH).ceil() as usize + 5;
        let rows = (f64::from(size.y) / CELL_HEIGHT).ceil() as usize + 5;
        if self.dimensions == (columns, rows) {
            return;
        }
        self.dimensions = (columns, rows);
        self.positions.clear();
        self.phases.clear();
        self.facets.clear();
        let mut seed = 72837;
        for row in 0..rows {
            for column in 0..columns {
                let x = (column as f64 - 2.0 + (next_random(&mut seed) - 0.5) * 0.64) * CELL_WIDTH;
                let y = (row as f64 - 2.0 + (next_random(&mut seed) - 0.5) * 0.54) * CELL_HEIGHT;
                self.positions.push((x, y));
                self.phases.push(wave_position(x, y));
            }
        }
        self.animated_positions
            .resize(self.positions.len(), Pos2::ZERO);

        let mut add_facet = |vertices: [usize; 4], corners, seed: &mut u32| {
            let (mut x, mut y) = (0.0, 0.0);
            for &index in &vertices[..corners] {
                x += self.positions[index].0;
                y += self.positions[index].1;
            }
            x /= corners as f64;
            y /= corners as f64;
            let tone = (9.0 + 13.0 * next_random(seed) + 7.0 * (x / 128.0 - y / 68.0).sin()).round()
                as usize;
            let offset = wave_position(x, y) + (next_random(seed) - 0.5) * 0.07;
            let peak = if next_random(seed) < 0.47 {
                0.78 + 0.22 * next_random(seed)
            } else {
                0.0
            };
            self.facets.push(Facet {
                vertices,
                corners,
                tone,
                offset,
                peak,
            });
        };
        for row in 0..rows - 1 {
            for column in 0..columns - 1 {
                let a = row * columns + column;
                let b = a + 1;
                let c = a + columns;
                let d = c + 1;
                let split = next_random(&mut seed);
                if split < 0.46 {
                    add_facet([a, b, d, 0], 3, &mut seed);
                    add_facet([a, d, c, 0], 3, &mut seed);
                } else if split < 0.92 {
                    add_facet([a, b, c, 0], 3, &mut seed);
                    add_facet([b, d, c, 0], 3, &mut seed);
                } else {
                    add_facet([a, b, d, c], 4, &mut seed);
                }
            }
        }
    }

    pub(crate) fn pause(&mut self) {
        self.last_frame = None;
    }

    pub(crate) fn paint(&mut self, painter: &egui::Painter, area: egui::Rect, animate: bool) {
        self.paint_with_opacity(painter, area, animate, OPACITY);
    }

    pub(crate) fn paint_with_opacity(&mut self, painter: &egui::Painter, area: egui::Rect, animate: bool, opacity: f32) {
        let rect = area.intersect(painter.clip_rect());
        if !rect.is_positive() {
            self.pause();
            return;
        }
        if animate {
            let now = Instant::now();
            if let Some(previous) = self.last_frame.replace(now) {
                self.elapsed += (now - previous).mul_f64(self.pace);
            }
            painter
                .ctx()
                .request_repaint_after(Duration::from_millis(33));
        } else {
            self.pause();
        }
        // Pointer input may repaint between animation frames.
        let frame = WaveFrame {
            rect,
            tick: (self.elapsed.as_secs_f64() * 30.0) as u64,
            opacity,
            pixels_per_point: painter.ctx().pixels_per_point(),
            accent: crate::accent(),
        };
        let painter = painter.with_clip_rect(rect);
        painter.rect_filled(rect, 0, Color32::from_gray(16).gamma_multiply(opacity));
        painter.add(Shape::Mesh(self.drawing(painter.ctx(), frame)));
    }

    fn drawing(&mut self, ctx: &egui::Context, frame: WaveFrame) -> Arc<egui::Mesh> {
        if let Some((cached, mesh)) = &self.drawing {
            if *cached == frame { return Arc::clone(mesh); }
        }
        let WaveFrame { rect, tick, opacity, pixels_per_point, accent } = frame;
        self.ensure_mesh(rect.size());
        let elapsed = tick as f64 / 30.0;
        let time = 0.43 + elapsed % CYCLE_SECONDS / CYCLE_SECONDS;
        for ((point, &(x, y)), &phase) in self
            .animated_positions
            .iter_mut()
            .zip(&self.positions)
            .zip(&self.phases)
        {
            let ripple = ((time - phase) * std::f64::consts::TAU).sin();
            *point = rect.min + egui::vec2((x + 1.2 * ripple) as f32, (y + 2.3 * ripple) as f32);
        }

        let mut mesh = egui::Mesh::default();
        let mut highlights = Vec::new();
        for facet in &self.facets {
            let base = mesh.vertices.len() as u32;
            let color = facet_color(accent, facet.tone).gamma_multiply(opacity);
            for &index in &facet.vertices[..facet.corners] {
                mesh.colored_vertex(self.animated_positions[index], color);
            }
            mesh.add_triangle(base, base + 1, base + 2);
            if facet.corners == 4 {
                mesh.add_triangle(base, base + 2, base + 3);
            }
            let level = facet.highlight(time);
            if level > 0 {
                highlights.push((level, facet));
            }
        }

        let mut tessellator = Tessellator::new(pixels_per_point, ctx.tessellation_options(|opts| *opts), [1, 1], Vec::new());
        tessellator.set_clip_rect(rect);
        let mut path = PathShape::closed_line(Vec::with_capacity(4), Stroke::NONE);
        let mut outline = |facet: &Facet, stroke: Stroke| {
            path.points.clear();
            path.points.extend(facet.vertices[..facet.corners].iter().map(|&index| self.animated_positions[index]));
            path.stroke = stroke.into();
            tessellator.tessellate_path(&path, &mut mesh);
        };
        let seam = Stroke::new(0.75_f32, Color32::BLACK.gamma_multiply(opacity));
        for facet in &self.facets {
            outline(facet, seam);
        }
        highlights.sort_unstable_by_key(|(level, _)| *level);
        for (level, facet) in highlights {
            outline(facet, Stroke::new(1.2_f32, highlight_color(accent, level).gamma_multiply(opacity)));
        }
        let mesh = Arc::new(mesh);
        self.drawing = Some((frame, Arc::clone(&mesh)));
        mesh
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consecutive_paints_reuse_geometry_until_the_ripple_moves() {
        let mut wave = TimelineWave::default();
        let ctx = egui::Context::default();
        let mut frame = WaveFrame {
            rect: egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 200.0)),
            tick: 0,
            opacity: 0.16,
            pixels_per_point: 1.0,
            accent: Color32::from_rgb(110, 38, 61),
        };
        let first = wave.drawing(&ctx, frame);
        assert!(first.is_valid());
        assert!(Arc::ptr_eq(&first, &wave.drawing(&ctx, frame)));
        frame.tick = 1;
        let next = wave.drawing(&ctx, frame);
        assert_ne!(first.vertices[0].pos, next.vertices[0].pos);
    }

    #[test]
    fn highlights_rise_fade_and_repeat_at_the_reference_phase() {
        let facet = Facet {
            vertices: [0; 4],
            corners: 3,
            tone: 10,
            offset: 0.4,
            peak: 1.0,
        };
        assert_eq!(facet.highlight(0.4), 0);
        assert_eq!(facet.highlight(0.51), HIGHLIGHT_LEVELS);
        assert_eq!(facet.highlight(0.785), 16);
        assert_eq!(facet.highlight(1.06), 0);
        assert_eq!(facet.highlight(1.51), HIGHLIGHT_LEVELS);
    }
}
