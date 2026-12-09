//! Sound playback for the egui editor. The player lives in the engine.
pub use sl_envy_engine::audio::*;
use eframe::egui;

pub trait AudioUi {
    fn refresh(&mut self, project: &crate::model::Project, ctx: &egui::Context);
}

impl AudioUi for AudioPreview {
    fn refresh(&mut self, project: &crate::model::Project, ctx: &egui::Context) {
        let ctx = ctx.clone();
        self.refresh_with(project, move || ctx.request_repaint());
    }
}
