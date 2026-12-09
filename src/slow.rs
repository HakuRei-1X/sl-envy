//! Slow-motion controls for the egui editor.
pub use sl_envy_engine::slow::*;
use crate::model::Project;
use eframe::egui;

pub fn controls(ui: &mut egui::Ui, project: &mut Project, playhead: f64) -> bool {
    let mut changed = false;
    crate::workspace_ui::fold(ui, "Local slow motion", false, |ui| {
        if ui.add_enabled(!project.clips.is_empty(), crate::workspace_ui::primary("Velocity ramp at playhead"))
            .on_hover_text("Fast in, slow motion on the hit, fast out. Each part is a range below you can adjust.").clicked() {
            changed |= velocity_ramp(project, playhead);
        }
        let interval = available_interval(project, playhead);
        if ui.add_enabled(interval.is_some(),crate::workspace_ui::action("Add range at playhead")).clicked() {
            if let Some((start,end))=interval {
                project.slows.push(Range { start, end, speed:0.5 });
                project.slows.sort_by(|a,b| a.start.total_cmp(&b.start));
                changed = true;
            }
        }
        for (key,label) in [("frames","Repeat frames"),("blend","Frame blend"),("flow","Optical flow")] {
            changed |= crate::workspace_ui::choice(ui, &mut project.slow_mode,key.into(),label).changed();
        }
        let mut remove = None;
        for (i,range) in project.slows.iter_mut().enumerate() {
            ui.push_id(i,|ui| {
                changed |= ui.add(egui::DragValue::new(&mut range.start).speed(0.05).range(0.0..=(range.end-0.01).max(0.0)).prefix("Start ")).changed();
                changed |= ui.add(egui::DragValue::new(&mut range.end).speed(0.05).range(range.start+0.01..=36000.0).prefix("End ")).changed();
                changed |= ui.add(crate::workspace_ui::compact_slider(&mut range.speed, 0.1..=4.0, |s| s.text("Speed"))).changed();
                if crate::workspace_ui::small_button(ui, "Remove range").clicked() { remove=Some(i); }
            });
        }
        if let Some(i)=remove { project.slows.remove(i); changed=true; }
    });
    changed
}
