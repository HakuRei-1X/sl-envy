//! Recovery browsing and file operations stay off the editor thread.
use crate::{model::Project,storage,workspace_ui};
use eframe::egui;
use std::{collections::BTreeMap,fs,path::{Path,PathBuf},sync::mpsc::{self,Receiver},time::SystemTime};

struct Entry {
    path: PathBuf,
    name: String,
    modified: SystemTime,
    bytes: u64,
}

enum Action { Refresh, Rename(PathBuf,String), Remove(PathBuf) }

fn checked_path(directory: &Path,path: &Path) -> Result<PathBuf,String> {
    let directory=directory.canonicalize().map_err(|e|e.to_string())?;
    let path=path.canonicalize().map_err(|e|e.to_string())?;
    if path.parent()!=Some(directory.as_path()) || path.extension().is_none_or(|ext|ext!="json") {
        return Err("Only JSON drafts in the recovery folder can be changed.".into());
    }
    Ok(path)
}

fn update(directory: &Path,labels_path: &Path,action: Action) -> Result<Vec<Entry>,String> {
    let mut labels:BTreeMap<String,String>=match fs::read(labels_path) {
        Ok(data)=>serde_json::from_slice(&data).map_err(|e|format!("Could not read draft labels: {e}"))?,
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>BTreeMap::new(),
        Err(e)=>return Err(e.to_string()),
    };
    match action {
        Action::Refresh=>{},
        Action::Rename(path,name)=> {
            let path=checked_path(directory,&path)?;
            let key=path.file_name().unwrap().to_string_lossy().into_owned();
            let name=name.trim();
            if name.is_empty() {labels.remove(&key);} else {labels.insert(key,name.to_owned());}
            storage::write_atomic(labels_path,&serde_json::to_vec(&labels).map_err(|e|e.to_string())?)?;
        },
        Action::Remove(path)=> {
            let path=checked_path(directory,&path)?;
            fs::remove_file(&path).map_err(|e|e.to_string())?;
            labels.remove(path.file_name().unwrap().to_string_lossy().as_ref());
            storage::write_atomic(labels_path,&serde_json::to_vec(&labels).map_err(|e|e.to_string())?)?;
        },
    }
    let files=match fs::read_dir(directory) {
        Ok(files)=>files,
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>return Ok(Vec::new()),
        Err(e)=>return Err(e.to_string()),
    };
    let mut entries=Vec::new();
    for file in files {
        let file=file.map_err(|e|e.to_string())?;
        let path=file.path();
        if path.extension().is_none_or(|ext|ext!="json") || !file.file_type().map_err(|e|e.to_string())?.is_file() {continue;}
        let metadata=file.metadata().map_err(|e|e.to_string())?;
        let project=fs::read(&path).ok().and_then(|data|serde_json::from_slice::<Project>(&data).ok());
        let name=labels.get(&file.file_name().to_string_lossy().into_owned()).cloned()
            .or_else(||project.map(|project|project.name))
            .unwrap_or_else(||file.file_name().to_string_lossy().into_owned());
        entries.push(Entry {path,name,modified:metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH),bytes:metadata.len()});
    }
    Ok(entries)
}

#[derive(Default)]
pub struct Manager {
    open: bool,
    entries: Vec<Entry>,
    pending: Option<Receiver<Result<Vec<Entry>,String>>>,
    query: String,
    sort: usize,
    remove: Option<PathBuf>,
    status: String,
}

impl Manager {
    fn run(&mut self,ctx: &egui::Context,action: Action) {
        if self.pending.is_some() {return;}
        let root=storage::data_dir();
        let (tx,rx)=mpsc::channel();
        self.pending=Some(rx);
        let ctx=ctx.clone();
        std::thread::spawn(move || {
            let result=update(&root.join("Recovery"),&root.join("Recovery labels.json"),action);
            let _=tx.send(result);
            ctx.request_repaint();
        });
    }

    pub fn open(&mut self,ctx: &egui::Context) {
        self.open=true;
        self.remove=None;
        self.run(ctx,Action::Refresh);
    }

    pub fn is_open(&self)->bool {self.open}

    pub fn show(&mut self,ctx: &egui::Context,current: Option<&Path>)->Option<PathBuf> {
        if let Some(receiver)=&self.pending {
            match receiver.try_recv() {
                Ok(result)=> {
                    self.pending=None;
                    match result {
                        Ok(entries)=>{self.entries=entries;self.status.clear();},
                        Err(error)=>self.status=error,
                    }
                },
                Err(mpsc::TryRecvError::Disconnected)=>{self.pending=None;self.status="Recovery operation stopped.".into();},
                Err(mpsc::TryRecvError::Empty)=>{},
            }
        }
        if !self.open {return None;}
        self.entries.sort_by(|a,b|match self.sort {
            1=>a.modified.cmp(&b.modified),
            2=>a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            _=>b.modified.cmp(&a.modified),
        });
        let mut open=true;
        let mut action=None;
        let mut selected=None;
        egui::Window::new("Autosaves").open(&mut open).default_width(560.0).show(ctx,|ui| {
            ui.label("Recovery drafts · Names here are labels for organizing autosaves.");
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.query).hint_text("Search drafts"));
                egui::ComboBox::from_id_salt("recovery_sort").selected_text(["Newest first","Oldest first","Name"][self.sort])
                    .icon(workspace_ui::chevron).show_ui(ui,|ui| {
                        for (index,label) in ["Newest first","Oldest first","Name"].iter().enumerate() {
                            workspace_ui::choice(ui,&mut self.sort,index,*label);
                        }
                    });
                if ui.add_enabled(self.pending.is_none(),workspace_ui::action("Refresh")).clicked() {action=Some(Action::Refresh);}
            });
            if self.pending.is_some() {ui.horizontal(|ui| {ui.spinner();ui.label("Updating drafts…");});}
            if !self.status.is_empty() {ui.label(&self.status);}
            let query=self.query.to_lowercase();
            egui::ScrollArea::vertical().max_height(430.0).show(ui,|ui| {
                if self.entries.is_empty() && self.pending.is_none() {ui.label("No recovery drafts.");}
                for entry in &mut self.entries {
                    if !entry.name.to_lowercase().contains(&query) {continue;}
                    ui.push_id(&entry.path,|ui| {
                        ui.group(|ui| {
                            ui.add_enabled(self.pending.is_none(),egui::TextEdit::singleline(&mut entry.name).desired_width(f32::INFINITY));
                            let minutes=entry.modified.elapsed().unwrap_or_default().as_secs()/60;
                            ui.small(format!("{minutes} minutes ago · {:.1} KB · {}",entry.bytes as f64/1024.0,
                                entry.path.file_name().unwrap_or_default().to_string_lossy()));
                            let active=current==Some(entry.path.as_path());
                            ui.add_enabled_ui(self.pending.is_none(),|ui| {
                                ui.horizontal(|ui| {
                                    if workspace_ui::button(ui,"Open").clicked() {selected=Some(entry.path.clone());}
                                    if workspace_ui::button(ui,"Save name").clicked() {action=Some(Action::Rename(entry.path.clone(),entry.name.clone()));}
                                    if ui.add_enabled(!active,workspace_ui::action("Remove"))
                                        .on_disabled_hover_text("This is the current edit’s recovery draft. Save the project first to clear it.").clicked() {
                                        self.remove=Some(entry.path.clone());
                                    }
                                });
                                if self.remove.as_ref()==Some(&entry.path) && !active {
                                    ui.horizontal(|ui| {
                                        ui.label("Remove this recovery draft?");
                                        if workspace_ui::button(ui,"Remove draft").clicked() {action=Some(Action::Remove(entry.path.clone()));self.remove=None;}
                                        if workspace_ui::button(ui,"Keep").clicked() {self.remove=None;}
                                    });
                                }
                            });
                        });
                    });
                }
            });
        });
        self.open=open && selected.is_none();
        if let Some(action)=action {self.run(ctx,action);}
        selected
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn draft_labels_and_removal_cannot_change_saved_projects() {
        let folder=tempfile::tempdir().unwrap();
        let recovery=folder.path().join("Recovery");
        fs::create_dir(&recovery).unwrap();
        let labels=folder.path().join("labels.json");
        let saved=folder.path().join("saved.json");
        let draft=recovery.join("Edit-1.json");
        let bytes=serde_json::to_vec(&Project::default()).unwrap();
        fs::write(&saved,&bytes).unwrap();fs::write(&draft,&bytes).unwrap();
        let entries=update(&recovery,&labels,Action::Rename(draft.clone(),"Music cut".into())).unwrap();
        assert_eq!(entries[0].name,"Music cut");
        assert_eq!(fs::read(&draft).unwrap(),bytes);
        assert!(update(&recovery,&labels,Action::Remove(saved.clone())).is_err());
        assert_eq!(fs::read(&saved).unwrap(),bytes);
        assert!(update(&recovery,&labels,Action::Remove(draft.clone())).unwrap().is_empty());
        assert!(!draft.exists());
        assert!(saved.exists());
    }
}
