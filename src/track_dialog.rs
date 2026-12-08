//! In-app track settings are staged in memory and committed only on Apply.
use crate::{model::Project, workspace_ui};
use eframe::egui;

#[derive(Clone, PartialEq)]
pub struct Settings {
    show_video: bool, show_audio: bool, show_lyrics: bool, lock_lyrics: bool,
    show_images: bool, show_adjustments: bool, mute_video: bool, mute_audio: bool,
    lane_height: u16,
}

impl Settings {
    pub fn current(p: &Project, height: f32) -> Self {
        Self {
            show_video:p.show_video,show_audio:p.show_audio,show_lyrics:p.show_lyrics,
            lock_lyrics:p.lock_lyrics,show_images:p.show_images,show_adjustments:p.show_adjustments,
            mute_video:p.mute_video,mute_audio:p.mute_audio,lane_height:height.round() as u16,
        }
    }

    pub fn apply(&self, project: &mut Project, height: &mut f32) -> bool {
        let changed = *self != Self::current(project,*height);
        *height = self.lane_height.clamp(112,280) as f32;
        project.show_video = self.show_video;
        project.show_audio = self.show_audio;
        project.show_lyrics = self.show_lyrics;
        project.lock_lyrics = self.lock_lyrics;
        project.show_images = self.show_images;
        project.show_adjustments = self.show_adjustments;
        project.mute_video = self.mute_video;
        project.mute_audio = self.mute_audio;
        changed
    }
}

#[derive(Default)]
pub struct Dialog {
    staged: Option<Settings>,
    pub generation: u64,
    pub original: Option<Settings>,
}

impl Dialog {
    pub fn is_open(&self) -> bool { self.staged.is_some() }

    pub fn open(&mut self, settings: Settings, generation: u64) {
        if self.is_open() { return; }
        self.original = Some(settings.clone());
        self.staged = Some(settings);
        self.generation = generation;
    }

    pub fn show(&mut self, ctx: &egui::Context) -> Option<Settings> {
        let staged = self.staged.as_mut()?;
        let mut open = true;
        let mut apply = false;
        let mut cancel = ctx.input_mut(|input|input.consume_key(egui::Modifiers::NONE,egui::Key::Escape));
        egui::Window::new("Tracks").id(egui::Id::new("tracks_settings"))
            .open(&mut open).collapsible(false).resizable(false).show(ctx,|ui| {
                egui::Grid::new("track_settings").spacing([22.0,10.0]).show(ui,|ui| {
                    ui.label("Track"); ui.label("Show"); ui.label("Mute"); ui.end_row();
                    for (label,shown,mute) in [
                        ("Video",&mut staged.show_video,Some(&mut staged.mute_video)),
                        ("Audio",&mut staged.show_audio,Some(&mut staged.mute_audio)),
                        ("Lyrics",&mut staged.show_lyrics,None),
                        ("Images",&mut staged.show_images,None),
                        ("Adjustments",&mut staged.show_adjustments,None),
                    ] {
                        ui.label(label);
                        ui.checkbox(shown,"").on_hover_text(format!("Show {label}"));
                        if let Some(mute) = mute {
                            ui.checkbox(mute,"").on_hover_text(format!("Mute {label}"));
                        } else { ui.label(""); }
                        ui.end_row();
                    }
                });
                ui.separator();
                ui.add(workspace_ui::compact_slider(&mut staged.lane_height,112..=280,
                    |slider| slider.text("Video lane height")));
                ui.checkbox(&mut staged.lock_lyrics,"Lock lyrics");
                ui.separator();
                ui.horizontal(|ui| {
                    apply = workspace_ui::button(ui,"Apply").clicked();
                    cancel |= workspace_ui::button(ui,"Cancel").clicked();
                });
            });
        if apply { return self.staged.take(); }
        if !open || cancel { self.staged = None; }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_opens_without_io_and_stages_changes_until_apply() {
        let ctx = egui::Context::default();
        let mut project = Project::default();
        let mut height = 176.0;
        let mut dialog = Dialog::default();
        dialog.open(Settings::current(&project,height),4);
        dialog.staged.as_mut().unwrap().show_video = false;
        let _ = ctx.run(Default::default(),|ctx| { assert!(dialog.show(ctx).is_none()); });
        assert!(project.show_video);
        let staged = dialog.staged.take().unwrap();
        assert!(staged.apply(&mut project,&mut height));
        assert!(!project.show_video);
    }

    #[test]
    fn height_only_apply_reports_a_change() {
        let mut project = Project::default();
        let mut height = 176.0;
        let mut settings = Settings::current(&project,height);
        settings.lane_height = 224;
        assert!(settings.apply(&mut project,&mut height));
        assert_eq!(height,224.0);
        assert!(!settings.apply(&mut project,&mut height));
    }
}
