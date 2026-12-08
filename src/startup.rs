use eframe::egui::{self, Color32};
use std::time::{Duration, Instant};

const DURATION: f32 = 0.85;
const DISSOLVE: f32 = 0.25;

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

#[derive(Default)]
pub struct Splash {
    started: Option<Instant>,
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
        let elapsed = self.started.get_or_insert_with(Instant::now).elapsed().as_secs_f32();
        if elapsed >= DURATION {
            self.finished = true;
            return false;
        }
        let opacity = 1.0 - ease((elapsed - (DURATION - DISSOLVE)) / DISSOLVE);
        let reveal = ease(elapsed / 0.28);
        let rect = ctx.content_rect();
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Tooltip,
            egui::Id::new("startup_splash"),
        ));
        painter.rect_filled(rect, 0, Color32::from_gray(7).gamma_multiply(opacity));
        let size = (rect.width() * 0.05).clamp(32.0, 64.0);
        painter.text(
            rect.center(), egui::Align2::CENTER_CENTER, "SL-ENVY",
            egui::FontId::proportional(size), Color32::WHITE.gamma_multiply(reveal * opacity),
        );
        ctx.request_repaint_after(Duration::from_millis(16));
        elapsed < DURATION - DISSOLVE
    }
}
