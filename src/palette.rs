use super::{Inspector,NativeEditor,NAV};
use eframe::egui::{self,RichText};

#[derive(Clone,Copy)]
enum Action { Tab(Inspector), Video, Audio, Save, Open, Medal, Undo, Redo, Split, Fit, Focus, Inspector, Keys }

impl NativeEditor {
    pub(super) fn command_menu(&mut self,ctx:&egui::Context) {
        let mut choices=vec![
            ("Open video","Import footage for the canvas",Action::Video),
            ("Add audio","Add a song or audio track",Action::Audio),
        ];
        for &(_,items) in NAV {for &(tab,name,detail) in items {choices.push((name,detail,Action::Tab(tab)));}}
        choices.extend([
            ("Save project","Save the current edit",Action::Save),("Open project","Load a native project",Action::Open),
            ("Show Medal clips","Browse your game recordings",Action::Medal),
            ("Undo edit","Restore the previous state",Action::Undo),("Redo edit","Reapply the last change",Action::Redo),
            ("Split at playhead","Cut the active clip",Action::Split),("Fit timeline","Show the whole edit",Action::Fit),
            ("Focus preview","Toggle distraction-free canvas",Action::Focus),("Toggle inspector","Show or hide the side panel",Action::Inspector),
            ("Keyboard shortcuts","See editor key commands",Action::Keys),
        ]);
        let mut chosen=None;
        let modal=egui::Modal::new("command_palette".into()).show(ctx,|ui|{
            ui.set_width((ctx.content_rect().width()-56.0).clamp(240.0,540.0));
            ui.heading("Search actions");
            let field=ui.add(egui::TextEdit::singleline(&mut self.action_query).desired_width(f32::INFINITY).hint_text("Find a tool or action…"));
            field.request_focus();
            if field.changed(){self.action_index=0;}
            let query=self.action_query.trim().to_lowercase();
            choices.retain(|(name,desc,action)| {
                let available=match action {Action::Undo=>self.history.can_undo(),Action::Redo=>self.history.can_redo(),Action::Split=>!self.project.clips.is_empty(),_=>true};
                available && format!("{name} {desc}").to_lowercase().contains(&query)
            });
            let last=choices.len().saturating_sub(1);
            let direction=ui.input(|i|i.key_pressed(egui::Key::ArrowDown) as i32-i.key_pressed(egui::Key::ArrowUp) as i32);
            self.action_index=self.action_index.saturating_add_signed(direction as isize).min(last);
            if ui.input(|i|i.key_pressed(egui::Key::Enter)){chosen=choices.get(self.action_index).map(|c|c.2);}
            if choices.is_empty(){ui.label("No matching actions");}
            egui::ScrollArea::vertical().max_height((ctx.content_rect().height()*0.45).min(400.0)).show(ui,|ui|{
                for (i,&(name,description,action)) in choices.iter().enumerate(){
                    let label=format!("{name}   ·   {description}");
                    let row=ui.add_sized([ui.available_width(),30.0],egui::Button::new(label).selected(i==self.action_index));
                    if i==self.action_index && direction!=0 {row.scroll_to_me(None);}
                    if row.clicked(){chosen=Some(action);}
                }
            });
            ui.label(RichText::new("↑ ↓ Select     Enter Open     Esc Close").small());
        });
        if modal.should_close() || chosen.is_some(){self.show_actions=false;}
        if let Some(action)=chosen {
            match action {
                Action::Tab(tab)=>{self.inspector=tab;self.show_inspector=true;self.focus_preview=false;}
                Action::Video=>self.import_video(),Action::Audio=>self.import_audio_tracks(ctx),
                Action::Save=>self.save_project(),Action::Open=>self.open_project(ctx),Action::Medal=>self.library.open=true,
                Action::Undo=>self.undo(ctx,false),Action::Redo=>self.undo(ctx,true),
                Action::Split=>{if self.project.split_at(self.playhead){self.modified(ctx);}},
                Action::Fit=>self.timeline_view.fit(),Action::Focus=>self.focus_preview=!self.focus_preview,
                Action::Inspector=>{self.focus_preview=false;self.show_inspector=!self.show_inspector;},
                Action::Keys=>self.show_keys=true,
            }
        }
    }

    pub(super) fn shortcuts_window(&mut self,ctx:&egui::Context){
        let result=egui::Modal::new("keyboard_shortcuts".into()).show(ctx,|ui|{
            ui.heading("Keyboard shortcuts");
            egui::Grid::new("key_table").spacing([26.0,7.0]).show(ui,|ui|{
                for (key,label) in [("Space","Play / pause"),("← / →","Seek 0.1 seconds"),("Shift + ← / →","Seek one second"),
                    ("Home / End","Jump to start / end"),("S","Split at playhead"),("+ / − / 0","Zoom in / out / fit"),
                    ("Ctrl + S","Save project"),("Ctrl + Z / Y","Undo / redo"),("Ctrl + K","Search actions"),("Alt + P","Focus preview"),("?","Keyboard shortcuts")] {
                    ui.monospace(key);ui.label(label);ui.end_row();
                }
            });
            ui.button("Close").clicked()
        });
        if result.inner || result.should_close(){self.show_keys=false;}
    }
}
