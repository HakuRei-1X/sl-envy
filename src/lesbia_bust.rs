use eframe::egui::{self, Color32, Pos2, Rect};
use std::{collections::HashMap, sync::OnceLock, time::Duration};

// BST2 vertex and triangle data from the supplied LesbiaBust.mesh, trimmed below the neck.
const DATA: &[u8] = include_bytes!("../assets/LesbiaBust.mesh");
type Point3 = [f32; 3];

struct Face {
    vertices: [usize; 3],
    normal: Point3,
    dots: Vec<SurfaceDot>,
    neighbors: [Option<(usize, bool)>; 3],
}

struct SurfaceDot {
    weights: [f32; 2],
    ripple_phase: f32,
    density_rank: f32,
    drift: Drift,
}

#[derive(Clone, Copy)]
struct Drift {
    phase: f32,
    speed: f32,
    distance: f32,
}

impl Drift {
    fn from_seed(seed: u32) -> Self {
        Self {
            phase: noise(seed),
            speed: 0.30 + 0.45 * noise(seed.wrapping_add(1)),
            distance: 0.48 + 0.52 * noise(seed.wrapping_add(2)),
        }
    }

    fn offset_and_alpha(self, time: f64, travel: f32) -> (egui::Vec2, f32) {
        let progress = (time * f64::from(self.speed) + f64::from(self.phase)).fract() as f32;
        let offset = egui::vec2(-0.70, -0.72) * ((progress - 0.5) * travel * self.distance);
        let edge = (progress.min(1.0 - progress) / 0.21).min(1.0);
        (offset, edge * edge * (3.0 - 2.0 * edge))
    }
}

fn noise(mut seed: u32) -> f32 {
    seed ^= seed >> 16;
    seed = seed.wrapping_mul(0x7feb_352d);
    seed ^= seed >> 15;
    seed = seed.wrapping_mul(0x846c_a68b);
    ((seed ^ (seed >> 16)) >> 8) as f32 / 16_777_216.0
}

fn ripple_phase([x, y, z]: Point3) -> f32 {
    1.1 * x - 1.2 * y + 0.38 * z + 0.10 * (4.0 * y + 2.0 * x).sin()
}

struct BustMesh {
    vertices: Vec<Point3>,
    faces: Vec<Face>,
}

fn mesh() -> &'static BustMesh {
    static MESH: OnceLock<BustMesh> = OnceLock::new();
    MESH.get_or_init(|| {
        let mut words = DATA
            .chunks_exact(4)
            .map(|word| u32::from_le_bytes(word.try_into().unwrap()));
        assert_eq!(words.next(), Some(0x32545342));
        let vertices = words.next().unwrap() as usize;
        let faces = words.next().unwrap() as usize;
        let vertices: Vec<_> = (0..vertices)
            .map(|_| std::array::from_fn(|_| f32::from_bits(words.next().unwrap())))
            .collect();
        let mut faces: Vec<_> = (0..faces)
            .filter_map(|face| {
                let indices = std::array::from_fn(|_| words.next().unwrap() as usize);
                let [a, b, c] = indices.map(|index| vertices[index]);
                let [ux, uy, uz] = std::array::from_fn(|i| b[i] - a[i]);
                let [vx, vy, vz] = std::array::from_fn(|i| c[i] - a[i]);
                let normal = [uy * vz - uz * vy, uz * vx - ux * vz, ux * vy - uy * vx];
                let length = normal.iter().map(|n| n * n).sum::<f32>().sqrt();
                if length < 1.0e-7 {
                    return None;
                }
                // Area-based sampling keeps fine facial triangles from forming dense clumps.
                let seed = (face as u32 + 1) * 89;
                let count = (length * 860.0 + noise(seed)).floor() as u32;
                let dots = (0..count).map(|index| {
                    let seed = seed + 7 * index + 1;
                    let root = noise(seed).sqrt();
                    let weights = [root * (1.0 - noise(seed + 1)), root * noise(seed + 1)];
                    let point = std::array::from_fn(|i| a[i] + (b[i] - a[i]) * weights[0] + (c[i] - a[i]) * weights[1]);
                    SurfaceDot { weights, ripple_phase: ripple_phase(point), density_rank: noise(seed + 5),
                        drift: Drift::from_seed(seed + 2) }
                }).collect();
                Some(Face {
                    vertices: indices,
                    normal: normal.map(|n| n / length),
                    dots,
                    neighbors: [None; 3],
                })
            })
            .collect();
        let mut edges: HashMap<(usize, usize), (usize, usize)> = HashMap::new();
        for face in 0..faces.len() {
            let corners = faces[face].vertices;
            for edge in 0..3 {
                let (a, b) = (corners[edge], corners[(edge + 1) % 3]);
                if let Some((other, other_edge)) = edges.remove(&(a.min(b), a.max(b))) {
                    let alignment: f32 = faces[face].normal.into_iter().zip(faces[other].normal)
                        .map(|(a, b)| a * b).sum();
                    let crease = alignment < 0.78;
                    faces[face].neighbors[edge] = Some((other, crease));
                    faces[other].neighbors[other_edge] = Some((face, crease));
                } else {
                    edges.insert((a.min(b), a.max(b)), (face, edge));
                }
            }
        }
        BustMesh { vertices, faces }
    })
}

pub(crate) struct LesbiaBust {
    yaw: f32,
    cursor: Option<Pos2>,
    cursor_strength: f32,
    wave: f32,
    dot_time: f64,
    last_frame: Option<f64>,
    pitch: f32,
    spin: f32,
    accent: Option<Color32>,
    pub(crate) fade: f32,
    pub(crate) pace: f32,
}

impl Default for LesbiaBust {
    fn default() -> Self {
        Self {
            yaw: 0.0,
            cursor: None,
            cursor_strength: 0.0,
            wave: 0.42,
            dot_time: 0.0,
            last_frame: None,
            pitch: -0.024,
            spin: 18.0,
            accent: None,
            fade: 1.0,
            pace: 1.0,
        }
    }
}

impl LesbiaBust {
    pub(crate) fn splash() -> Self {
        Self {
            pitch: -0.26,
            spin: 30.0,
            pace: 0.45,
            accent: None,
            ..Default::default()
        }
    }

    pub(crate) fn pause(&mut self) {
        self.last_frame = None;
    }

    pub(crate) fn paint(&mut self, ui: &egui::Ui, area: Rect, pointer: Option<Pos2>) {
        let animate = crate::workspace_ui::ambient_motion_enabled(ui.ctx());
        self.draw(ui.ctx(), ui.painter(), area, pointer, animate);
    }

    pub(crate) fn draw(&mut self, ctx: &egui::Context, painter: &egui::Painter, area: Rect,
        pointer: Option<Pos2>, animate: bool) {
        if area.width().min(area.height()) < 28.0 || !painter.clip_rect().intersects(area) {
            self.pause();
            return;
        }
        if animate {
            let now = ctx.input(|input| input.time);
            let dt = self
                .last_frame
                .replace(now)
                .map_or(0.0, |last| (now - last).clamp(0.0, 0.05)) as f32 * self.pace;
            let ease = 1.0 - (-8.0 * dt).exp();
            if let Some(position) = pointer {
                let previous = self.cursor.unwrap_or(position);
                self.cursor = Some(previous.lerp(position, ease));
                self.cursor_strength += (1.0 - self.cursor_strength) * ease;
            } else {
                self.cursor_strength *= 1.0 - ease;
                if self.cursor_strength < 0.01 {
                    self.cursor = None;
                    self.cursor_strength = 0.0;
                }
            }
            self.yaw = (self.yaw + self.spin * dt).rem_euclid(360.0);
            self.dot_time += f64::from(dt);
            self.wave = (self.wave + dt / 4.8).rem_euclid(1.0);
            ctx.request_repaint_after(Duration::from_millis(16));
        } else {
            self.pause();
            self.cursor = None;
            self.cursor_strength = 0.0;
        }

        let (sin_y, cos_y) = self.yaw.to_radians().sin_cos();
        let (sin_x, cos_x) = self.pitch.sin_cos();
        let rotate = |[x, y, z]: Point3| {
            let (x, z) = (cos_y * x + sin_y * z, cos_y * z - sin_y * x);
            [x, cos_x * y - sin_x * z, sin_x * y + cos_x * z]
        };
        let center = area.center();
        let side = area.width().min(area.height());
        let scale = (side - 2.0 * 16.0_f32.min(side * 0.10)) / 2.34;
        let data = mesh();
        let vertices: Vec<_> = data
            .vertices
            .iter()
            .map(|&vertex| {
                let [x, y, _] = rotate(vertex);
                center + egui::vec2(x * scale, -y * scale)
            })
            .collect();
        let normals: Vec<_> = data.faces.iter().map(|face| rotate(face.normal)).collect();
        let mut drawing = egui::Mesh::default();
        let dodge_radius = (side * 0.20).clamp(24.0, 92.0);
        let dodge_distance = (side * 0.012).clamp(2.0, 6.0);
        let radius = (side * 0.0031).clamp(0.98, 1.65);
        let density = (side / 400.0).powi(2).clamp(0.34, 1.0);
        let travel = (side * 0.015).clamp(3.0, 9.0);
        let displace = |point: Pos2| self.cursor.map_or(egui::Vec2::ZERO, |cursor| {
            repel_facet(point, cursor, dodge_radius) * (dodge_distance * self.cursor_strength)
        });
        let mut point = |origin: Pos2, radius: f32, travel: f32, phase: f32, drift: Drift, base: f32| {
            let (offset, fade) = drift.offset_and_alpha(self.dot_time, travel);
            if fade < 0.02 { return; }
            let highlight = ripple(self.wave, phase);
            let alpha = (base + (255.0 - base) * highlight) * fade * self.fade;
            let color = match self.accent {
                Some(accent) => Color32::from_rgb(232, 232, 232).lerp_to_gamma(accent, 0.9 * highlight),
                None => Color32::from_rgb(232, 232, 232).lerp_to_gamma(Color32::WHITE, highlight),
            };
            let shade = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha as u8);
            dot(&mut drawing, origin + offset + displace(origin), radius * (1.0 + 0.12 * highlight), shade);
        };
        for (index, face) in data.faces.iter().enumerate() {
            let [nx, ny, depth] = normals[index];
            if depth <= 0.0 { continue; }
            let [a, b, c] = face.vertices.map(|vertex| vertices[vertex]);
            let light = (-0.50 * nx + 0.53 * ny + 0.68 * depth).clamp(0.0, 1.0);
            let base = 82.0 + 137.0 * light * light;
            for sample in &face.dots {
                if sample.density_rank >= density { continue; }
                let [u, v] = sample.weights;
                let origin = a + (b - a) * u + (c - a) * v;
                point(origin, radius, travel, sample.ripple_phase, sample.drift, base);
            }
            for (edge, neighbor) in face.neighbors.iter().enumerate() {
                let contour = neighbor.is_none_or(|(other, _)| normals[other][2] <= 0.0);
                if !contour && !neighbor.is_some_and(|(other, crease)| crease && other > index) {
                    continue;
                }
                let u = face.vertices[edge];
                let v = face.vertices[(edge + 1) % 3];
                let (from, to) = (vertices[u], vertices[v]);
                let spacing = if contour { 2.5 } else { 3.6 };
                let ink = if contour { 146.0 } else { 103.0 + 39.0 * light };
                let count = (from.distance(to) / (radius * spacing)).round().clamp(1.0, 25.0) as u32;
                for n in 0..count {
                    let t = (n as f32 + 0.5) / count as f32;
                    let surface = std::array::from_fn(|i| egui::lerp(data.vertices[u][i]..=data.vertices[v][i], t));
                    let drift = Drift::from_seed((index * 113 + edge * 31 + n as usize) as u32);
                    point(from.lerp(to, t), radius * 0.86, travel * 0.33, ripple_phase(surface), drift, ink);
                }
            }
        }
        painter.with_clip_rect(area).add(drawing);
    }
}

fn ripple(wave: f32, phase: f32) -> f32 {
    let age = (wave - phase).rem_euclid(1.0);
    let smooth = |x: f32| x * x * (3.0 - 2.0 * x);
    smooth((age / 0.025).min(1.0)) * smooth((1.0 - (age - 0.035).max(0.0) / 0.12).max(0.0))
}

fn dot(mesh: &mut egui::Mesh, center: Pos2, radius: f32, color: Color32) {
    const RING: [[f32; 2]; 6] = [
        [1.0, 0.0], [0.5, 0.866], [-0.5, 0.866],
        [-1.0, 0.0], [-0.5, -0.866], [0.5, -0.866],
    ];
    let base = mesh.vertices.len() as u32;
    mesh.colored_vertex(center, color);
    for [x, y] in RING {
        mesh.colored_vertex(center + egui::vec2(x, y) * radius, Color32::TRANSPARENT);
    }
    for i in 0..6 {
        mesh.add_triangle(base, base + 1 + i, base + 1 + (i + 1) % 6);
    }
}

fn repel_facet(center: Pos2, cursor: Pos2, radius: f32) -> egui::Vec2 {
    let away = center - cursor;
    let distance = away.length();
    let amount = (1.0 - distance / radius).clamp(0.0, 1.0);
    let falloff = amount * amount * (3.0 - 2.0 * amount);
    away * (falloff / distance.max(3.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "profiles empty preview paint and egui tessellation"]
    fn empty_preview_frame_profile() {
        use std::time::Instant;
        let samples = std::env::var_os("SL_ENVY_BUST_SAMPLES_DIR").map(std::path::PathBuf::from);
        for (name, width, height) in [("Normal", 650.0, 440.0), ("Focus", 1300.0, 620.0)] {
            let ctx = egui::Context::default();
            ctx.data_mut(|data| data.insert_temp(egui::Id::new("ambient_motion"), true));
            let mut bust = LesbiaBust::default();
            let bounds = Rect::from_min_size(Pos2::ZERO, egui::vec2(width + 16.0, height + 16.0));
            let mut times = Vec::new();
            let mut vertices = 0;
            for frame in 0..660 {
                let started = Instant::now();
                let output = ctx.run(egui::RawInput {
                    time: Some(f64::from(frame) / 30.0),
                    screen_rect: Some(bounds),
                    ..Default::default()
                }, |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let area = Rect::from_min_size(ui.min_rect().min, egui::vec2(width, height));
                        bust.paint(ui, area, None);
                    });
                });
                if let Some(directory) = samples.as_ref().filter(|_| matches!(frame, 0 | 60 | 140 | 300 | 520)) {
                    use std::io::Write;
                    let mut file = std::io::BufWriter::new(std::fs::File::create(
                        directory.join(format!("{name}-{frame}.csv"))).unwrap());
                    for shape in &output.shapes {
                        if let egui::Shape::Mesh(mesh) = &shape.shape {
                            for dot in mesh.vertices.chunks_exact(7) {
                                let center = &dot[0];
                                let radius = dot[1].pos.x - center.pos.x;
                                let [r,g,b,a] = center.color.to_srgba_unmultiplied();
                                writeln!(file, "{},{},{radius},{r},{g},{b},{a}", center.pos.x, center.pos.y).unwrap();
                            }
                        }
                    }
                }
                let mesh = ctx.tessellate(output.shapes, output.pixels_per_point);
                if frame >= 60 && !(samples.is_some() && matches!(frame, 60 | 140 | 300 | 520)) {
                    vertices += mesh.iter().map(|primitive| match &primitive.primitive {
                        egui::epaint::Primitive::Mesh(mesh) => mesh.vertices.len(),
                        _ => 0,
                    }).sum::<usize>();
                    times.push(started.elapsed().as_secs_f64() * 1000.0);
                }
            }
            times.sort_by(f64::total_cmp);
            println!("{name} {width:.0}x{height:.0}: median {:.3} ms, p95 {:.3} ms, mean vertices {}",
                times[times.len() / 2], times[times.len() * 95 / 100], vertices / times.len());
        }
    }


    #[test]
    fn dots_drift_up_left_and_fade_at_wrap() {
        let drift = Drift { phase: 0.2, speed: 0.5, distance: 0.8 };
        let (start, _) = drift.offset_and_alpha(0.1, 8.0);
        let (end, _) = drift.offset_and_alpha(0.8, 8.0);
        assert!(end.x < start.x && end.y < start.y);
        assert!(drift.offset_and_alpha(1.599, 8.0).1 < 0.001);
        assert!(drift.offset_and_alpha(1.601, 8.0).1 < 0.001);
        assert_ne!(Drift::from_seed(7).speed, Drift::from_seed(8).speed);
    }

    #[test]
    fn cursor_displacement_is_circular_and_local() {
        let cursor = Pos2::new(100.0, 100.0);
        let right = repel_facet(cursor + egui::vec2(14.0, 0.0), cursor, 40.0);
        let up = repel_facet(cursor + egui::vec2(0.0, -14.0), cursor, 40.0);
        assert!(right.x > 0.0 && right.y == 0.0);
        assert!((right.length() - up.length()).abs() < f32::EPSILON);
        assert_eq!(repel_facet(cursor, cursor, 40.0), egui::Vec2::ZERO);
        assert_eq!(
            repel_facet(cursor + egui::vec2(40.0, 0.0), cursor, 40.0),
            egui::Vec2::ZERO
        );
    }

    #[test]
    fn embedded_bust_keeps_its_reference_geometry_and_continuous_ripple() {
        let bust = mesh();
        assert_eq!(bust.vertices.len(), 1762);
        assert!(bust.faces.len() > 2000 && bust.faces.len() < 3500);
        let dots: usize = bust.faces.iter().map(|face| face.dots.len()).sum();
        assert!((7500..9000).contains(&dots), "{dots} surface dots");
        assert_eq!(ripple(0.0, 0.0), 0.0);
        assert_eq!(ripple(0.030, 0.0), 1.0);
        assert!((ripple(0.0125, 0.0) - 0.5).abs() < 0.001);
        assert_eq!(ripple(0.16, 0.0), 0.0);
        for (index, face) in bust.faces.iter().enumerate() {
            for (other, crease) in face.neighbors.into_iter().flatten() {
                assert!(bust.faces[other].neighbors.contains(&Some((index, crease))));
            }
        }
    }
}
