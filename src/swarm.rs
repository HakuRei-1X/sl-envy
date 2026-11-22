//! Native empty-preview ornament, not a video effect and not exported.
//! Hundreds of orbital points respond to cursor speed, scatter for roughly
//! three seconds, then ease back to the sphere while unaffected points orbit.
use eframe::egui::{self, Color32, Pos2, Rect, Stroke, Vec2};
use std::time::Instant;

const COUNT: usize = 520;

struct Particle {
    longitude: f32,
    latitude: f32,
    depth: f32,
    scatter: Vec2,
    velocity: Vec2,
    drift_until: f32,
    radius: f32,
}

pub struct Swarm {
    particles: Vec<Particle>,
    started: Instant,
    last_tick: Instant,
    last_cursor: Option<(Pos2, Instant)>,
}

impl Swarm {
    pub fn new() -> Self {
        let now=Instant::now();
        let points=(0..COUNT).map(|i| {
            let u=(i as f32+0.5)/COUNT as f32;
            let y=1.0-2.0*u;
            let latitude=y.asin();
            let longitude=(i as f32*2.39996323) % std::f32::consts::TAU;
            Particle {longitude, latitude, depth:((i*37%101) as f32)/101.0,
                scatter:Vec2::ZERO, velocity:Vec2::ZERO, drift_until:0.0,
                radius: if i%9==0 {1.45} else {0.85} }
        }).collect();
        Self {particles:points,started:now,last_tick:now,last_cursor:None}
    }

    pub fn paint(&mut self, ui:&egui::Ui, rect:Rect) {
        let now=Instant::now();
        let elapsed=self.started.elapsed().as_secs_f32();
        let dt=now.duration_since(self.last_tick).as_secs_f32().clamp(1.0/240.0,0.06);
        self.last_tick=now;
        let (focused, pointer) = ui.ctx().input(|i| (i.focused, i.pointer.hover_pos()));
        let cursor=pointer.filter(|p|rect.contains(*p));
        let cursor_speed=match (cursor,self.last_cursor) {
            (Some(p),Some((old,stamp)))=> {
                let s=now.duration_since(stamp).as_secs_f32().max(0.004);
                (p.distance(old)/s).min(3200.0)
            },
            _=>0.0,
        };
        self.last_cursor=cursor.map(|p|(p,now));
        let painter=ui.painter_at(rect);
        painter.rect_filled(rect,8.0,Color32::BLACK);
        let center=rect.center()-egui::vec2(0.0,rect.height()*0.14);
        let sphere=(rect.width().min(rect.height())*0.20).clamp(14.0,80.0);
        let mut dots=Vec::with_capacity(self.particles.len());
        for (i,p) in self.particles.iter_mut().enumerate() {
            let rot=elapsed*0.14;
            let long=p.longitude+rot;
            let xx=p.latitude.cos()*long.cos();
            let zz=p.latitude.cos()*long.sin();
            let yy=p.latitude.sin();
            let perspective=1.0+zz*0.18;
            let orbit=Vec2::new(xx*sphere*perspective,yy*sphere*perspective);
            let base=center+orbit;
            let test=base+p.scatter;
            if let Some(mouse)=cursor {
                let distance=mouse.distance(test);
                if distance<98.0 && cursor_speed>120.0 {
                    let away=(test-mouse).normalized();
                    let dir=if away.length_sq()<0.001 {Vec2::new((i as f32*2.2).sin(),(i as f32).cos())} else {away};
                    let strength=((cursor_speed/1400.0).clamp(0.0,1.0) * (1.0-distance/98.0))*310.0;
                    p.velocity+=dir*strength*dt;
                    p.drift_until=elapsed+3.0;
                }
            }
            if elapsed < p.drift_until {
                // Affected dots travel freely and very gradually settle.
                p.scatter+=p.velocity*dt;
                p.velocity*=0.986_f32.powf(dt*60.0);
            } else {
                // Smooth spring-back; orbit never stops underneath scattering.
                p.velocity+=-p.scatter*(dt*2.3);
                p.velocity*=0.90_f32.powf(dt*60.0);
                p.scatter+=p.velocity*dt;
            }
            if p.scatter.length()>sphere*1.1 {
                p.scatter=p.scatter.normalized()*sphere*1.1;
                p.velocity*=0.55;
            }
            let pos=base+p.scatter;
            if rect.contains(pos) {
                let brightness=(156.0+90.0*(zz+1.0)/2.0+p.depth*8.0).clamp(0.0,255.0) as u8;
                dots.push((pos,Color32::from_rgba_unmultiplied(brightness,brightness,brightness,230),p.radius));
            }
        }
        for (pos,color,radius) in dots {painter.circle_filled(pos,radius,color);}
        painter.circle_stroke(center,sphere*0.97,Stroke::new(0.2_f32,Color32::from_rgba_unmultiplied(133,112,185,25)));
        painter.text(center+egui::vec2(0.0,sphere+28.0),egui::Align2::CENTER_CENTER,
            "Preview ready for your next clip",egui::FontId::proportional(15.0),
            Color32::WHITE);
        if rect.height() > 170.0 {
            painter.text(center+egui::vec2(0.0,sphere+45.0),egui::Align2::CENTER_CENTER,
                "Click anywhere to open a video, or drag one into the editor.",egui::FontId::proportional(12.0),Color32::from_gray(154));
        }
        if rect.height() > 215.0 {
            painter.text(center+egui::vec2(0.0,sphere+62.0),egui::Align2::CENTER_CENTER,
                "Lyrics, styling, and timeline tools stay ready while the preview waits.",egui::FontId::proportional(10.0),Color32::from_gray(110));
        }
        if focused {
            let delay = if cursor.is_some() { 16 } else { 33 };
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(delay));
        }
    }
}
