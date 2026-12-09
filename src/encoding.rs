//! Export destination controls for the egui editor.
pub use sl_envy_engine::encoding::*;
use eframe::egui;

pub trait SettingsUi { fn controls(&mut self, ui: &mut egui::Ui, duration: f64); }

impl SettingsUi for Settings {
    fn controls(&mut self, ui:&mut egui::Ui, duration:f64) {
        let platforms=[(Platform::Custom,"Custom"),(Platform::TikTok,"TikTok"),(Platform::Android,"TikTok (Android)"),
            (Platform::Reel,"Instagram Reel"),(Platform::Story,"Instagram Story")];
        let current=platforms.iter().find(|(p,_)| *p==self.platform).unwrap().1;
        egui::ComboBox::from_label("Post to").icon(crate::workspace_ui::chevron).selected_text(current).show_ui(ui,|ui|{
            for (p,name) in platforms {
                if crate::workspace_ui::choice(ui, &mut self.platform,p,name).changed() && p!=Platform::Custom {
                    self.quality=Quality::High; self.multiplier=1.0;
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Quality");
            for (q,name) in [(Quality::Fast,"Fast"),(Quality::High,"High"),(Quality::Maximum,"Maximum")] {
                crate::workspace_ui::choice(ui, &mut self.quality,q,name);
            }
        });
        ui.add_enabled_ui(self.platform==Platform::Custom,|ui| {
            ui.horizontal_wrapped(|ui|{
                ui.label("Bitrate");
                for (m,name) in [(1.0,"Auto"),(1.5,"1.5×"),(2.0,"2×"),(3.0,"3×")] {
                    crate::workspace_ui::choice(ui, &mut self.multiplier,m,name);
                }
            });
        });
        if self.platform==Platform::Story && duration>60.5 {ui.label("This edit exceeds the 60-second Story duration.");}
    }

}
