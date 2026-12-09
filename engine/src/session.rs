//! An open project for a front end that edits through messages: drags,
//! splits, deletes, undo and saving, with the same math as the egui editor.
use crate::{
    beats::{self, Source},
    items::{self, Handle, Item},
    model::Project,
    storage::{self, History},
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub struct Session {
    pub project: Project,
    pub path: Option<PathBuf>,
    pub history: History,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
pub enum Edit {
    Times { item: Item, start: f64, end: f64, #[serde(default)] track_delta: i32 },
    Split { at: f64, snap_beats: bool },
    Delete { item: Item },
    /// One inspector change: see `inspect::set`.
    Set { item: Item, key: String, value: serde_json::Value },
    /// A Look page change: see `inspect::set_look`.
    Look { key: String, value: serde_json::Value },
    /// New text for several lyric lines at once (timings stay).
    Texts { changes: Vec<(usize, String)> },
    /// A project-wide tool: track switches, join, close gaps, bars, beat cuts.
    Tool { name: String, #[serde(default)] at: f64, #[serde(default)] value: serde_json::Value },
    Undo,
    Redo,
}

#[derive(Deserialize)]
pub struct DragRequest {
    pub item: Item,
    pub handle: Handle,
    pub delta: f64,
    pub scale: f64,
    pub snap: bool,
    pub snap_beats: bool,
    pub playhead: f64,
    pub bypass: bool,
}

#[derive(Serialize)]
pub struct DragResult {
    pub start: f64,
    pub end: f64,
    pub snapped: Option<(f64, &'static str)>,
}

impl Session {
    pub fn open(path: PathBuf) -> Result<Self, String> {
        let text = std::fs::read_to_string(&path).map_err(|e| format!("Could not read {}: {e}", path.display()))?;
        let mut project: Project = serde_json::from_str(&text).map_err(|e| format!("Not an Sl-Envy project: {e}"))?;
        project.assign_media_colors();
        let history = History::new(&project);
        Ok(Self { project, path: Some(path), history })
    }

    fn beat_marks(&self) -> beats::Marks<'_> {
        Source::active(&self.project, None).map(|source| beats::marks(&self.project, &source)).unwrap_or_default()
    }

    pub fn drag(&self, request: &DragRequest) -> Result<DragResult, String> {
        if !request.item.exists(&self.project) { return Err("That item is gone.".into()); }
        if matches!(request.item, Item::Lyric(_)) && self.project.lock_lyrics {
            let (start, end) = request.item.times(&self.project);
            return Ok(DragResult { start, end, snapped: None });
        }
        let beats = if request.snap_beats { self.beat_marks() } else { Default::default() };
        let media_end = items::media_end(&self.project, request.item);
        let drag = items::drag(&self.project, request.item, request.handle, request.delta, request.scale.max(1e-6),
            request.snap, request.playhead, media_end, beats, request.bypass);
        Ok(DragResult { start: drag.start, end: drag.end, snapped: drag.snapped })
    }

    /// Applies an edit. Returns false when nothing changed.
    pub fn apply(&mut self, edit: Edit) -> Result<bool, String> {
        let p = &mut self.project;
        match edit {
            Edit::Undo | Edit::Redo => {
                let Some(project) = self.history.undo(matches!(edit, Edit::Redo)) else { return Ok(false) };
                self.project = project;
                return Ok(true);
            }
            Edit::Times { item, start, end, track_delta } => {
                if !item.exists(p) { return Err("That item is gone.".into()); }
                if !(start.is_finite() && end.is_finite() && end > start) { return Err("Those times don't work.".into()); }
                item.assign(p, start, end);
                if let Item::Clip(i) = item {
                    if track_delta != 0 { p.clips[i].track = (p.clips[i].track.min(7) as i32 + track_delta).clamp(0, 7) as u32; }
                }
            }
            Edit::Split { at, snap_beats } => {
                let beat = if snap_beats {
                    let end = self.project.duration();
                    self.beat_marks().nearest(at, beats::SNAP_SECONDS, 0.0, end)
                } else { None };
                if self.project.split_near_beat(at, beat).is_none() { return Ok(false); }
            }
            Edit::Set { item, key, value } => {
                if !crate::inspect::set(p, &crate::inspect::SetProperty { item, key, value })? { return Ok(false); }
            }
            Edit::Look { key, value } => {
                if !crate::inspect::set_look(p, &key, &value)? { return Ok(false); }
            }
            Edit::Tool { name, at, value } => {
                let on = value.as_bool();
                let flag = |f: &mut bool| -> bool { let next = on.unwrap_or(!*f); let changed = *f != next; *f = next; changed };
                let changed = match name.as_str() {
                    "show_video" => flag(&mut p.show_video),
                    "mute_video" => flag(&mut p.mute_video),
                    "show_audio" => flag(&mut p.show_audio),
                    "mute_audio" => flag(&mut p.mute_audio),
                    "show_lyrics" => flag(&mut p.show_lyrics),
                    "lock_lyrics" => flag(&mut p.lock_lyrics),
                    "show_images" => flag(&mut p.show_images),
                    "show_adjustments" => flag(&mut p.show_adjustments),
                    "mix_game_audio" => flag(&mut p.mix_game_audio),
                    "join" => {
                        let joined = p.clip_at(at).is_some_and(|(i, _)| p.join_next_clip(i));
                        if !joined { return Err("Put the playhead on the first half of a split pair.".into()); }
                        true
                    }
                    "close_gaps" => {
                        let gaps = p.video_gaps();
                        if gaps.is_empty() { return Err("There are no gaps between video clips.".into()); }
                        p.close_gaps(&gaps, true);
                        true
                    }
                    "bars" => {
                        let full = p.full_duration();
                        let start = at.min(full);
                        let bars = crate::model::CinematicBars { height_pct: 10.0, start, end: (start + 3.0).min(full).max(start + 0.1), ..Default::default() };
                        if p.bars.height_pct <= 0.0 { p.bars = bars; } else { p.cinematic_bars.push(bars); }
                        true
                    }
                    "cut_beats" => {
                        let every = value.as_u64().unwrap_or(1).max(1) as usize;
                        if crate::beats::cut_on_beats(p, every, at) == 0 { return Err("No beats to cut on. Detect beats on the song first.".into()); }
                        true
                    }
                    "snap_cuts" => {
                        if crate::beats::snap_cuts_to_beats(p) == 0 { return Err("No cuts moved: no beats near them.".into()); }
                        true
                    }
                    other => return Err(format!("Unknown tool {other}.")),
                };
                if !changed { return Ok(false); }
            }
            Edit::Texts { changes } => {
                if p.lock_lyrics { return Err("The lyrics are locked.".into()); }
                let mut changed = false;
                for (index, text) in changes {
                    let Some(line) = p.lyrics.get_mut(index) else { return Err("A lyric line is gone. Check again.".into()) };
                    if !text.trim().is_empty() && line.text != text { line.text = text; changed = true; }
                }
                if !changed { return Ok(false); }
            }
            Edit::Delete { item } => {
                if !item.exists(p) { return Err("That item is gone.".into()); }
                // Pin starts first so the other clips keep their places.
                let starts: Vec<_> = p.clip_starts().collect();
                if matches!(item, Item::Clip(_)) {
                    for (clip, start) in p.clips.iter_mut().zip(&starts) { clip.timeline_start = Some(*start); }
                }
                match item {
                    Item::Clip(i) => { p.clips.remove(i); }
                    Item::Audio(i) => { p.audio_tracks.remove(i); }
                    Item::Lyric(i) => { p.lyrics.remove(i); }
                    Item::Image(i) => { p.images.remove(i); }
                    Item::Slow(i) => { p.slows.remove(i); }
                    Item::Adjustment(i) => { p.adjustments.remove(i); }
                    Item::Cinema(_) => return Ok(false),
                }
            }
        }
        self.project.assign_media_colors();
        self.history.changed(&self.project, false);
        let _ = self.history.sync(false);
        Ok(true)
    }

    /// A new, empty project that hasn't been saved yet.
    pub fn new_project() -> Self {
        let project = Project { name: "New project".into(), ..Project::default() };
        Session { history: History::new(&project), project, path: None }
    }

    /// Adds imported files as one undoable step.
    pub fn import(&mut self, items: Vec<crate::import::Imported>) -> usize {
        if items.is_empty() { return 0; }
        let mut project = self.project.clone();
        let added = crate::import::add(&mut project, items);
        self.adopt(project);
        added
    }

    /// Replaces the project with an edited copy (a draft the user kept), as
    /// one undoable step.
    pub fn adopt(&mut self, project: Project) {
        self.project = project;
        self.project.assign_media_colors();
        self.history.changed(&self.project, false);
        let _ = self.history.sync(false);
    }

    /// Saves to the project's file, or to `target` (Save As).
    pub fn save(&mut self, target: Option<PathBuf>) -> Result<(), String> {
        let path = target.or_else(|| self.path.clone()).ok_or("Choose where to save first.")?;
        let data = serde_json::to_string_pretty(&self.project).map_err(|e| e.to_string())?;
        storage::write_atomic(&path, data.as_bytes())?;
        self.history.changed(&self.project, false);
        self.history.saved();
        self.path = Some(path);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> Session {
        let project: Project = serde_json::from_value(serde_json::json!({
            "clips": [{"name":"A","path":"a.mkv","fps":30,"width":64,"height":64,"has_audio":false,"source_start":0,"source_end":4},
                      {"name":"B","path":"b.mkv","fps":30,"width":64,"height":64,"has_audio":false,"source_start":0,"source_end":4}],
            "lyrics": [{"start":1,"end":2,"text":"Line"}]
        })).unwrap();
        Session { history: History::new(&project), project, path: None }
    }

    #[test]
    fn edits_go_through_history() {
        let mut s = session();
        assert!(s.apply(Edit::Times { item: Item::Lyric(0), start: 1.5, end: 2.5, track_delta: 0 }).unwrap());
        assert_eq!((s.project.lyrics[0].start, s.project.lyrics[0].end), (1.5, 2.5));
        assert!(s.apply(Edit::Split { at: 2.0, snap_beats: false }).unwrap());
        assert_eq!(s.project.clips.len(), 3);
        assert!(s.apply(Edit::Delete { item: Item::Clip(0) }).unwrap());
        assert_eq!(s.project.clips.len(), 2);
        // The clips after a deleted clip keep their place on the timeline.
        assert_eq!(s.project.clip_starts().collect::<Vec<_>>(), [2.0, 4.0]);
        assert!(s.apply(Edit::Undo).unwrap());
        assert_eq!(s.project.clips.len(), 3);
        assert!(s.apply(Edit::Redo).unwrap());
        assert_eq!(s.project.clips.len(), 2);
        assert!(s.apply(Edit::Delete { item: Item::Clip(9) }).is_err());
        assert!(!s.apply(Edit::Split { at: 99.0, snap_beats: false }).unwrap());
    }

    #[test]
    fn drags_snap_like_the_egui_editor() {
        let s = session();
        let request = |handle, delta, snap| DragRequest { item: Item::Lyric(0), handle, delta, scale: 100.0,
            snap, snap_beats: false, playhead: 0.0, bypass: false };
        let free = s.drag(&request(Handle::Body, 0.3, false)).unwrap();
        assert!((free.start - 1.3).abs() < 1e-9 && (free.end - 2.3).abs() < 1e-9);
        // Within 8 px of the cut at 4 s, the end sticks to it.
        let stuck = s.drag(&request(Handle::Right, 1.96, true)).unwrap();
        assert_eq!((stuck.end, stuck.snapped.map(|(_, label)| label)), (4.0, Some("Video edge")));
        let trimmed = s.drag(&request(Handle::Left, 5.0, false)).unwrap();
        assert!((trimmed.start - 1.95).abs() < 1e-9, "a lyric keeps 0.05 s: {}", trimmed.start);
    }

    #[test]
    fn saving_writes_a_project_the_editor_reads() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("Saved.json");
        let mut s = session();
        s.apply(Edit::Times { item: Item::Lyric(0), start: 1.25, end: 2.0, track_delta: 0 }).unwrap();
        s.save(Some(path.clone())).unwrap();
        let reopened = Session::open(path).unwrap();
        assert_eq!(reopened.project.lyrics[0].start, 1.25);
        assert_eq!(s.history.save_status(true), "Saved locally");
    }
}
