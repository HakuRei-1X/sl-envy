use crate::{media, storage};
use eframe::egui;
use std::{collections::{BTreeMap, HashMap}, fs, path::{Path, PathBuf}, sync::mpsc, time::SystemTime};

#[derive(Clone, Copy)]
enum ClipDuration {
    Pending,
    Known(f64),
    Unavailable,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum LengthFilter {
    #[default]
    Any,
    Short,
    Medium,
    Long,
    Extended,
}

impl LengthFilter {
    const OPTIONS: [(Self, &'static str); 5] = [
        (Self::Any, "Any length"),
        (Self::Short, "Under 30 sec"),
        (Self::Medium, "30 sec – 1 min"),
        (Self::Long, "1 – 2 min"),
        (Self::Extended, "Over 2 min"),
    ];

    fn includes(self, duration: ClipDuration) -> bool {
        match (self, duration) {
            (Self::Any, _) => true,
            (Self::Short, ClipDuration::Known(seconds)) => seconds < 30.0,
            (Self::Medium, ClipDuration::Known(seconds)) => (30.0..60.0).contains(&seconds),
            // Match the one-second tolerance in the original app.
            (Self::Long, ClipDuration::Known(seconds)) => (60.0..=121.0).contains(&seconds),
            (Self::Extended, ClipDuration::Known(seconds)) => seconds > 121.0,
            _ => false,
        }
    }
}

struct Recording {
    path: PathBuf,
    name: String,
    name_key: String,
    search_key: String,
    game: String,
    modified: SystemTime,
    bytes: u64,
    duration: ClipDuration,
}

impl Recording {
    fn fingerprint(&self) -> (u64, SystemTime) { (self.bytes, self.modified) }
}

fn recording_age(modified: SystemTime, now: SystemTime) -> String {
    let days = now.duration_since(modified).unwrap_or_default().as_secs() / 86400;
    match days {
        0 => "today".into(),
        1 => "yesterday".into(),
        _ => format!("{days} days ago"),
    }
}

fn duration_label(seconds: f64) -> String {
    let seconds = seconds as u64;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn single_line(painter: &egui::Painter, text: &str, size: f32, color: egui::Color32,
               width: f32) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple(text.into(), egui::FontId::proportional(size), color, width);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    painter.layout_job(job)
}

fn paint_badge(painter: &egui::Painter, photo: egui::Rect, label: &str, right: bool, max_width: f32) {
    let color = egui::Color32::from_gray(230);
    let text = single_line(painter, label, 10.0, color, max_width - 8.0);
    let size = text.size() + egui::vec2(8.0, 4.0);
    let x = if right { photo.right() - size.x - 4.0 } else { photo.left() + 4.0 };
    let rect = egui::Rect::from_min_size(egui::pos2(x, photo.bottom() - size.y - 4.0), size);
    painter.rect_filled(rect, 4.0, egui::Color32::from_black_alpha(180));
    painter.galley(rect.min + egui::vec2(4.0, 2.0), text, color);
}

fn folder_from_input(input: &str) -> Option<PathBuf> {
    let path = input.trim().trim_matches('"');
    if path.is_empty() { return None; }
    let home_relative = path.strip_prefix("~/").or_else(||path.strip_prefix("~\\"))
        .or_else(|| (path == "~").then_some(""));
    if let Some(relative) = home_relative {
        if let Some(home) = std::env::var_os("USERPROFILE").or_else(||std::env::var_os("HOME")) {
            return Some(PathBuf::from(home).join(relative));
        }
    }
    Some(PathBuf::from(path))
}

fn game_for_path(relative: &Path, name: &str) -> String {
    let mut parents = relative.parent().into_iter().flat_map(|path| path.iter())
        .filter_map(|part| part.to_str()).map(str::trim).filter(|part| !part.is_empty());
    if let Some(first) = parents.next() {
        if !["clips", "medal", "videos"].iter().any(|wrapper| first.eq_ignore_ascii_case(wrapper)) {
            return first.into();
        }
        if let Some(game) = parents.next() { return game.into(); }
    }

    // Flat Medal folders may put the game name before a timestamp in the filename.
    let name = ["medaltv", "medal tv"].iter().find_map(|prefix| {
        name.get(..prefix.len()).filter(|start| start.eq_ignore_ascii_case(prefix))
            .map(|_| &name[prefix.len()..])
    }).unwrap_or(name).trim_start_matches([' ', '_', '-']);
    if let Some(year) = name.as_bytes().windows(4).position(|word| {
        (&word[..2] == b"19" || &word[..2] == b"20") && word[2..].iter().all(u8::is_ascii_digit)
    }) {
        let game = name[..year].trim_end_matches([' ', '_', '-']);
        if game.len() > 1 && game.starts_with(|c: char| c.is_ascii_alphabetic())
            && game.chars().all(|c| c.is_ascii_alphanumeric() || " .'&+-".contains(c)) {
            let mut spaced = String::new();
            let mut previous_lower = false;
            for c in game.chars() {
                if previous_lower && c.is_ascii_uppercase() { spaced.push(' '); }
                spaced.push(c);
                previous_lower = c.is_ascii_lowercase();
            }
            return spaced;
        }
    }
    "Other".into()
}

fn scan(root:&Path)->Result<Vec<Recording>,String> {
    let mut list=Vec::new();
    let mut dirs=vec![(root.to_owned(),0)];
    'folders: while let Some((dir,depth))=dirs.pop() {
        let entries=match fs::read_dir(&dir) {
            Ok(entries)=>entries,Err(e) if depth==0=>return Err(format!("Cannot open {}: {e}",dir.display())),Err(_)=>continue,
        };
        for entry in entries.flatten() {
            let Ok(kind)=entry.file_type() else {continue};
            let path=entry.path();
            if kind.is_dir() && depth<6 {dirs.push((path,depth+1));continue;}
            if !kind.is_file() {continue;}
            let ext=path.extension().and_then(|e|e.to_str()).unwrap_or("").to_ascii_lowercase();
            if !matches!(ext.as_str(),"mp4"|"mov"|"mkv"|"webm"|"m4v"|"avi"){continue;}
            let Ok(meta)=entry.metadata() else {continue};
            let rel=path.strip_prefix(root).unwrap_or(&path);
            let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            let game = game_for_path(rel, &name);
            let folder = rel.parent().unwrap_or_else(|| Path::new("")).to_string_lossy();
            let search_key = format!("{name} {folder} {game}").to_lowercase();
            let name_key = name.to_lowercase();
            list.push(Recording {
                path, name, name_key, search_key, game, bytes: meta.len(),
                modified: meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                duration: ClipDuration::Pending,
            });
            if list.len() >= 5000 {
                break 'folders;
            }
        }
    }
    list.sort_by_key(|clip| std::cmp::Reverse(clip.modified));
    Ok(list)
}

fn candidates()->Vec<PathBuf> {
    let mut roots=Vec::new();
    if let Ok(bytes)=fs::read(storage::data_dir().join("medal-folder.json")) {
        if let Ok(p)=serde_json::from_slice::<PathBuf>(&bytes) {roots.push(p);}
    }
    if let Some(home)=std::env::var_os("USERPROFILE").or_else(||std::env::var_os("HOME")) {
        for folder in ["Videos/Medal/Clips","Videos/Medal","Movies/Medal","Medal/Clips","Medal","Videos/Medal.tv","Documents/Medal"] {
            roots.push(Path::new(&home).join(folder));
        }
    }
    for name in ["OneDrive","OneDriveConsumer"] {
        if let Some(base)=std::env::var_os(name) {for dir in ["Videos/Medal/Clips","Videos/Medal"] { roots.push(Path::new(&base).join(dir)); }}
    }
    #[cfg(windows)]
    for drive in ['D','E','F','G'] {for dir in ["Medal/Clips","Medal","Videos/Medal"] {roots.push(format!("{drive}:/{dir}").into());}}
    roots
}

type ScanResult=Result<(PathBuf,Vec<Recording>,bool),String>;

struct DurationProbe {
    path: PathBuf,
    fingerprint: (u64, SystemTime),
    rx: mpsc::Receiver<ClipDuration>,
}

#[derive(Default)]
pub struct Library {
    pub open:bool,
    cards:crate::medal_preview::Cards,
    folder:Option<PathBuf>,
    folder_input: String,
    clips:Vec<Recording>,
    search:String,
    game:String,
    length: LengthFilter,
    sort:usize,
    message:String,
    worker:Option<mpsc::Receiver<ScanResult>>,
    duration_probe: Option<DurationProbe>,
    loaded:bool,
}

impl Library {
    #[cfg(test)]
    pub fn fixture(root: &Path) -> Self {
        Self { open: true, loaded: true, clips: scan(root).unwrap(), ..Default::default() }
    }

    #[cfg(test)]
    pub fn motion_active(&self) -> bool { self.cards.motion_active() }

    fn refresh(&mut self,ctx:&egui::Context,root:Option<PathBuf>) {
        let (tx,rx)=mpsc::channel();
        self.worker=Some(rx);
        self.loaded=true;
        self.message="Looking for clips…".into();
        let previous: HashMap<_, _> = self.clips.iter().filter_map(|clip| {
            let ClipDuration::Known(seconds) = clip.duration else { return None; };
            Some((clip.path.clone(), (clip.fingerprint(), seconds)))
        }).collect();
        let ctx=ctx.clone();
        std::thread::spawn(move ||{
            let remember = root.is_some();
            let result=if let Some(p)=root {scan(&p).map(|items|(p,items))} else {
                let mut first=None;
                for p in candidates().into_iter().filter(|p|p.is_dir()) {
                    if let Ok(items)=scan(&p) {
                        if !items.is_empty() {first=Some((p,items));break;}
                        if first.is_none(){first=Some((p,items));}
                    }
                }
                first.ok_or_else(||"Choose the folder where Medal saves your clips.".to_string())
            };
            let _=tx.send(result.map(|(folder, mut clips)| {
                for clip in &mut clips {
                    if let Some((fingerprint, seconds)) = previous.get(&clip.path) {
                        if *fingerprint == clip.fingerprint() {
                            clip.duration = ClipDuration::Known(*seconds);
                        }
                    }
                }
                (folder, clips, remember)
            }));
            ctx.request_repaint();
        });
    }

    fn open_folder(&mut self, ctx: &egui::Context, path: PathBuf) {
        self.folder_input = path.to_string_lossy().into_owned();
        self.game.clear();
        self.refresh(ctx, Some(path));
    }

    fn poll_duration(&mut self) {
        let Some(probe) = &self.duration_probe else { return; };
        let duration = match probe.rx.try_recv() {
            Ok(duration) => duration,
            Err(mpsc::TryRecvError::Disconnected) => ClipDuration::Unavailable,
            Err(mpsc::TryRecvError::Empty) => return,
        };
        if let Some(clip) = self.clips.iter_mut().find(|clip| {
            clip.path == probe.path && clip.fingerprint() == probe.fingerprint
        }) {
            clip.duration = duration;
        }
        self.duration_probe = None;
    }

    fn probe_next_duration(&mut self, ctx: &egui::Context, query: &str) {
        if self.duration_probe.is_some() { return; }
        let mut pending = self.clips.iter().filter(|clip| matches!(clip.duration, ClipDuration::Pending));
        let clip = pending.clone().find(|clip| {
            (self.game.is_empty() || clip.game == self.game) && clip.search_key.contains(query)
        }).or_else(|| pending.next());
        let Some(clip) = clip else { return; };
        let (tx, rx) = mpsc::channel();
        let path = clip.path.clone();
        self.duration_probe = Some(DurationProbe {
            path: path.clone(), fingerprint: clip.fingerprint(), rx,
        });
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let duration = media::probe(&path).ok()
                .map(|clip| clip.duration()).filter(|seconds| seconds.is_finite() && *seconds > 0.0)
                .map(ClipDuration::Known).unwrap_or(ClipDuration::Unavailable);
            let _ = tx.send(duration);
            ctx.request_repaint();
        });
    }

    pub fn show(&mut self,ctx:&egui::Context,timeline_playing: bool)->Option<PathBuf> {
        if !self.open{self.cards.finish(ctx,&[],None);return None;}
        if timeline_playing { self.cards.stop_motion(); }
        self.cards.poll(ctx);
        if !self.loaded { self.refresh(ctx,None); }
        if let Some(done)=self.worker.as_ref().and_then(|rx|rx.try_recv().ok()) {
            self.worker=None;
            match done {
                Err(e)=>self.message=e,
                Ok((folder,items,remember))=>{
                    if remember {
                        let settings = storage::data_dir();
                        if let Ok(data) = serde_json::to_vec(&folder) {
                            let _ = fs::create_dir_all(&settings);
                            let _ = storage::write_atomic(&settings.join("medal-folder.json"), &data);
                        }
                    }
                    self.message=match items.len() {
                        0 => "No clips in this folder.".into(),
                        1 => "1 clip found. Hover to preview. Click to add.".into(),
                        count => format!("{count} clips found. Hover to preview. Click to add."),
                    };
                    self.folder_input=folder.to_string_lossy().into_owned();
                    self.folder=Some(folder);
                    self.clips=items;
                    self.cards=Default::default();
                }
            }
        }
        self.poll_duration();
        let mut open=self.open;
        let mut picked=None;
        let mut expanded=false;
        let drawer_width = (ctx.content_rect().width() * 0.42).clamp(350.0, 680.0);
        let frame = egui::Frame::window(&ctx.style()).fill(egui::Color32::from_rgb(20, 20, 23));
        egui::Window::new("Medal clips").open(&mut open)
            .default_pos(egui::pos2(12.0, 60.0)).default_width(drawer_width).min_width(310.0)
            .frame(frame).show(ctx,|ui|{
            expanded=true;
            ui.horizontal(|ui|{
                let field = ui.add(egui::TextEdit::singleline(&mut self.folder_input)
                    .desired_width((ui.available_width()-108.0).max(100.0))
                    .hint_text("Folder where Medal saves clips"));
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if crate::workspace_ui::button(ui, "Use").clicked() || enter {
                    if let Some(path) = folder_from_input(&self.folder_input) {
                        self.open_folder(ctx,path);
                    }
                }
                if crate::workspace_ui::button(ui, "…").on_hover_text("Choose folder").clicked() {
                    if let Some(path)=rfd::FileDialog::new().pick_folder() {
                        self.open_folder(ctx,path);
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("Search clips")
                    .desired_width((ui.available_width()-170.0).max(85.0)));
                let names=["Newest","Oldest","Name","Largest"];
                egui::ComboBox::from_id_salt("library_sort").width(80.0)
                    .icon(crate::workspace_ui::chevron).selected_text(names[self.sort]).show_ui(ui,|ui|{
                        for (i,name) in names.iter().enumerate(){crate::workspace_ui::choice(ui, &mut self.sort,i,*name);}
                    });
                if crate::workspace_ui::button(ui, "Refresh").clicked(){self.refresh(ctx,self.folder.clone());}
            });
            let mut counts = BTreeMap::new();
            for clip in &self.clips { *counts.entry(clip.game.as_str()).or_insert(0usize) += 1; }
            if !counts.is_empty() && !counts.contains_key(self.game.as_str()) { self.game.clear(); }
            let all_games = format!("All games ({})", self.clips.len());
            let game_label = counts.get(self.game.as_str())
                .map(|count| format!("{} ({count})", self.game))
                .unwrap_or_else(|| all_games.clone());
            let mut games = counts.into_iter().collect::<Vec<_>>();
            games.sort_by(|(first, a), (second, b)| b.cmp(a).then_with(|| first.cmp(second)));
            ui.horizontal_wrapped(|ui| {
                egui::ComboBox::from_id_salt("library_game").width(126.0).icon(crate::workspace_ui::chevron).selected_text(game_label)
                    .wrap_mode(egui::TextWrapMode::Truncate)
                    .show_ui(ui,|ui|{
                        crate::workspace_ui::choice(ui, &mut self.game,String::new(),all_games);
                        for (game, count) in games {
                            crate::workspace_ui::choice(ui, &mut self.game,game.into(),format!("{game} ({count})"));
                        }
                    });
                let length_label = LengthFilter::OPTIONS.iter().find(|(value, _)| *value == self.length)
                    .map(|(_, label)| *label).unwrap_or("Any length");
                egui::ComboBox::from_id_salt("library_length").width(122.0).icon(crate::workspace_ui::chevron).selected_text(length_label)
                    .show_ui(ui,|ui|{
                        for (value, label) in LengthFilter::OPTIONS {
                            crate::workspace_ui::choice(ui, &mut self.length, value, label);
                        }
                    });
                if crate::workspace_ui::button(ui, "Clear").clicked() {
                    self.game.clear();
                    self.search.clear();
                    self.length = LengthFilter::Any;
                }
            });
            let query=self.search.trim().to_lowercase();
            if !timeline_playing && self.worker.is_none() { self.probe_next_duration(ctx,&query); }
            let matches_query = |c: &&Recording| (self.game.is_empty() || c.game == self.game) && c.search_key.contains(&query);
            let candidates = self.clips.iter().filter(matches_query);
            let pending = candidates.clone().any(|clip| matches!(clip.duration, ClipDuration::Pending));
            let mut matches: Vec<_> = candidates.filter(|c| self.length.includes(c.duration)).collect();
            matches.sort_by(|a, b| match self.sort {
                1 => a.modified.cmp(&b.modified),
                2 => a.name_key.cmp(&b.name_key),
                3 => b.bytes.cmp(&a.bytes),
                _ => b.modified.cmp(&a.modified),
            });
            let filtered = !query.is_empty() || !self.game.is_empty() || self.length != LengthFilter::Any;
            if self.worker.is_none() && filtered && !self.clips.is_empty() && !matches.is_empty() {
                ui.label(format!("{} of {} clips", matches.len(), self.clips.len()));
            } else {
                ui.label(&self.message);
            }
            let width=ui.available_width().max(160.0);
            let columns=(width/164.0).floor().clamp(1.0,5.0) as usize;
            let gap=ui.spacing().item_spacing.x;
            let tile_width=((width-14.0-gap*(columns-1) as f32)/columns as f32).max(60.0);
            let picture_height=tile_width*9.0/16.0;
            let row_height=picture_height+34.0;
            let mut hovered=None;
            let mut visible=Vec::new();
            if self.length != LengthFilter::Any && pending {
                ui.label(if timeline_playing { "Duration checks resume when playback pauses." } else { "Checking clip durations…" });
            } else if matches.is_empty() && self.worker.is_none() && !self.clips.is_empty(){
                ui.label("No clips match these filters.");
            }
            let now = SystemTime::now();
            let height = (ctx.content_rect().height() - 240.0).max(130.0);
            egui::ScrollArea::vertical().max_height(height).show_rows(ui,row_height,matches.len().div_ceil(columns),|ui,rows|{
                for row in rows {
                    ui.horizontal(|ui|{
                        for c in matches.iter().skip(row*columns).take(columns){
                            let (rect,response)=ui.allocate_exact_size(egui::vec2(tile_width,row_height),egui::Sense::click());
                            response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &c.name));
                            visible.push(c.path.clone());
                            let painter=ui.painter_at(rect);
                            let bg=if response.hovered(){egui::Color32::from_gray(54)}else{egui::Color32::from_gray(36)};
                            painter.rect_filled(rect,8.0,bg);
                            painter.rect_stroke(rect,8.0,(1.0,egui::Color32::from_gray(53)),egui::StrokeKind::Inside);
                            let photo=egui::Rect::from_min_size(rect.min,egui::vec2(tile_width,picture_height));
                            painter.rect_filled(photo,3.0,egui::Color32::from_gray(15));
                            if let Some(id)=self.cards.image(ctx, &c.path, !timeline_playing){
                                painter.image(id,photo,egui::Rect::from_min_max(egui::Pos2::ZERO,egui::pos2(1.0,1.0)),egui::Color32::WHITE);
                            }
                            paint_badge(&painter, photo, &c.game, false, tile_width * 0.6);
                            if let ClipDuration::Known(seconds) = c.duration {
                                paint_badge(&painter, photo, &duration_label(seconds), true, tile_width * 0.4);
                            }
                            let left=photo.left_bottom()+egui::vec2(5.0,3.0);
                            let name = single_line(&painter,&c.name,12.0,egui::Color32::WHITE,tile_width-10.0);
                            painter.galley(left,name,egui::Color32::WHITE);
                            painter.text(left+egui::vec2(0.0,15.0),egui::Align2::LEFT_TOP,
                                format!("{} · {:.0} MB",recording_age(c.modified,now),c.bytes as f64 / 1048576.0),
                                egui::FontId::proportional(10.0),egui::Color32::WHITE);
                            if response.hovered(){hovered=Some(c.path.clone());}
                            if response.clicked(){picked=Some(c.path.clone());}
                        }
                    });
                }
            });
            self.cards.finish(ctx, &visible, if timeline_playing { None } else { hovered });
        });
        if !open || !expanded {self.cards.finish(ctx,&[],None);}
        self.open=open;
        picked
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scan_filters_nonvideo_and_detects_game_folder() {
        let dir=tempfile::tempdir().unwrap();
        let game=dir.path().join("Clips").join("Rocket League");
        fs::create_dir_all(&game).unwrap();
        fs::write(game.join("highlight.MP4"),b"clip").unwrap();
        fs::write(game.join("notes.txt"),b"notes").unwrap();
        let clips=scan(dir.path()).unwrap();
        assert_eq!(clips.len(),1);
        assert_eq!(clips[0].game,"Rocket League");
        assert_eq!(clips[0].bytes,4);
    }

    #[test]
    fn duration_ranges_match_reference_boundaries() {
        use ClipDuration::{Known, Pending, Unavailable};
        use LengthFilter::{Any, Extended, Long, Medium, Short};

        assert!(Any.includes(Pending) && Any.includes(Unavailable));
        assert!(!Short.includes(Pending) && !Short.includes(Unavailable));
        for (seconds, expected) in [(29.99, Short), (30.0, Medium), (59.99, Medium),
                                    (60.0, Long), (121.0, Long), (121.01, Extended)] {
            for filter in [Short, Medium, Long, Extended] {
                assert_eq!(filter.includes(Known(seconds)), filter == expected);
            }
        }
        assert_eq!(duration_label(121.99), "2:01");
    }

    #[test]
    fn flat_folder_guesses_game_from_medal_filenames() {
        let name = "MedalTVRocketLeague20261118";
        assert_eq!(game_for_path(Path::new("Clips/recording.mp4"), name), "Rocket League");
        assert_eq!(game_for_path(Path::new("VALORANT/recording.mp4"), name), "VALORANT");
        assert_eq!(game_for_path(Path::new("recording.mp4"), "untitled"), "Other");
    }

    #[test]
    #[ignore = "uses FFmpeg"]
    fn filtered_recording_is_probed_first_and_retained_after_rescan() {
        let dir = tempfile::tempdir().unwrap();
        for (name, seconds) in [("short.mkv", 2), ("long.mkv", 63)] {
            let source = format!("color=size=64x64:rate=1:duration={seconds}");
            assert!(media::background_ffmpeg().args(["-v", "error", "-f", "lavfi", "-i", &source, "-c:v", "ffv1"])
                .arg(dir.path().join(name)).status().unwrap().success());
        }
        let ctx = egui::Context::default();
        let mut library = Library { clips: scan(dir.path()).unwrap(), ..Default::default() };
        library.probe_next_duration(&ctx, "long");
        assert!(library.duration_probe.as_ref().unwrap().path.ends_with("long.mkv"));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while library.duration_probe.is_some() {
            assert!(std::time::Instant::now() < deadline, "duration probe stalled");
            library.poll_duration();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let long = library.clips.iter().find(|clip| clip.name == "long").unwrap();
        assert!(LengthFilter::Long.includes(long.duration));
        library.refresh(&ctx, Some(dir.path().to_owned()));
        let (_, rows, _) = library.worker.take().unwrap()
            .recv_timeout(std::time::Duration::from_secs(10)).unwrap().unwrap();
        assert!(LengthFilter::Long.includes(rows.iter().find(|clip| clip.name == "long").unwrap().duration));
        assert!(matches!(rows.iter().find(|clip| clip.name == "short").unwrap().duration, ClipDuration::Pending));
    }
}
