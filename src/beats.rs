//! Beat markers on the timeline and the background beat detector for the egui editor.
pub use sl_envy_engine::beats::*;
use crate::model::Project;
use eframe::egui;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
};

/// Draws beat marks on the time ruler.
pub trait MarksUi {
    fn paint(self, ui: &egui::Ui, canvas: egui::Rect, visible: egui::Rect, duration: f64);
}

impl MarksUi for Marks<'_> {
    fn paint(self, ui: &egui::Ui, canvas: egui::Rect, visible: egui::Rect, duration: f64) {
        let pixels = canvas.width() as f64 / duration;
        let time = |x| (x - canvas.left()) as f64 / pixels;
        let ruler = visible.intersect(canvas.with_max_y(canvas.top() + 17.0));
        let painter = ui.painter_at(ruler);
        let mut last = f32::NEG_INFINITY;
        for beat in self.within(time(ruler.left()), time(ruler.right())) {
            let x = canvas.left() + (beat * pixels) as f32;
            if x - last >= 3.0 {
                painter.vline(
                    x,
                    ruler.bottom() - 6.0..=ruler.bottom(),
                    (1.5, egui::Color32::GOLD),
                );
                last = x;
            }
        }
    }
}

struct Scan {
    path: Option<PathBuf>,
    result: Receiver<Result<Vec<f64>, String>>,
}

#[derive(Default)]
pub struct BeatMarkers {
    errors: HashMap<PathBuf, String>,
    pending: Option<Scan>,
    pub snap: bool,
}

impl BeatMarkers {
    pub fn reset(&mut self) {
        self.errors.clear();
        self.snap = false;
        if let Some(scan) = &mut self.pending {
            scan.path = None;
        }
    }

    pub fn update(&mut self, project: &mut Project) -> bool {
        let Some(scan) = &mut self.pending else {
            return false;
        };
        let result = match scan.result.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Err("Beat detection stopped unexpectedly.".into()),
        };
        let path = scan.path.take();
        self.pending = None;
        if let Some(path) = path.filter(|path| {
            project.song.as_ref() == Some(path) || project.audio_tracks.iter().any(|track| &track.path == path)
        }) {
            match result {
                Ok(times) => {
                    self.errors.remove(&path);
                    project.detected_beats.insert(path, times);
                    return true;
                }
                Err(error) => { self.errors.insert(path, error); }
            }
        }
        false
    }

    pub fn marks<'a>(project: &'a Project, source: &Source<'_>) -> Marks<'a> {
        sl_envy_engine::beats::marks(project, source)
    }

    pub fn toolbar(&mut self, ui: &mut egui::Ui, source: Option<&Source<'_>>, project: &Project) {
        let busy = self.pending.is_some();
        let name = source
            .and_then(|source| source.path.file_name())
            .unwrap_or_default()
            .to_string_lossy();
        let label = if busy {
            "Detecting beats…"
        } else if source.is_some_and(|source| project.detected_beats.contains_key(source.path)) {
            "Re-detect beats"
        } else {
            "Detect Beats"
        };
        if ui
            .add_enabled(source.is_some() && !busy, crate::workspace_ui::action(label))
            .on_disabled_hover_text(if busy {
                "Analyzing audio in the background"
            } else {
                "Add an audio track that overlaps the timeline"
            })
            .on_hover_text(format!(
                "Analyze {name} and show gold marks on the time ruler"
            ))
            .clicked()
        {
            if let Some(source) = source {
                self.start(ui.ctx(), source.path);
            }
        }
        let has_marks = source.is_some_and(|source| !Self::marks(project, source).is_empty());
        ui.add_enabled_ui(has_marks, |ui| crate::workspace_ui::toggle(ui, &mut self.snap, "Snap to Beats"))
            .inner.on_hover_text("Snap nearby splits, video trims, and lyric starts to beat markers. Hold Alt while dragging to bypass.");
        if let Some(source) = source {
            if let Some(error) = self.errors.get(source.path) {
                ui.small("Beat detection failed").on_hover_text(error);
            } else if !has_marks && project.detected_beats.contains_key(source.path) {
                ui.small("No steady beats in this range");
            }
        }
    }

    pub fn busy(&self) -> bool { self.pending.is_some() }

    pub fn start(&mut self, ctx: &egui::Context, path: &Path) {
        let path = path.to_owned();
        let input = path.clone();
        let ctx = ctx.clone();
        let (tx, rx) = mpsc::channel();
        self.pending = Some(Scan {
            path: Some(path),
            result: rx,
        });
        std::thread::spawn(move || {
            let _ = tx.send(detect(&input));
            ctx.request_repaint();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeline_drags_snap_lyric_starts_and_video_trims_with_alt_bypass() {
        use crate::bar_edit::{self, Item};
        let project: Project = serde_json::from_value(serde_json::json!({
            "clips": [{"name":"Video","path":"clip.mkv","fps":30,"width":64,"height":64,
                      "has_audio":false,"source_start":0,"source_end":1,"timeline_start":1}],
            "lyrics": [{"start":1,"end":2,"text":"Line"}]
        }))
        .unwrap();
        let marks = Marks {
            times: &[1.5, 2.5],
            offset: 0.0,
            speed: 1.0,
        };
        let drag = |item, from, to, alt| {
            let ctx = egui::Context::default();
            let modifiers = egui::Modifiers {
                alt,
                ..Default::default()
            };
            let pos = |x| egui::pos2(x, 50.0);
            let button = |x, pressed| egui::Event::PointerButton {
                pos: pos(x),
                pressed,
                button: egui::PointerButton::Primary,
                modifiers,
            };
            let mut result = None;
            for events in [
                vec![],
                vec![egui::Event::PointerMoved(pos(from)), button(from, true)],
                vec![egui::Event::PointerMoved(pos(to))],
                vec![button(to, false)],
            ] {
                let _ = ctx.run(
                    egui::RawInput {
                        events,
                        modifiers,
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            let bar = egui::Rect::from_min_max(
                                egui::pos2(40.0, 40.0),
                                egui::pos2(140.0, 60.0),
                            );
                            let (_, edit) = bar_edit::interact(
                                ui,
                                ui.id().with("beat drag"),
                                bar,
                                ui.clip_rect(),
                                item,
                                &project,
                                100.0,
                                false,
                                1.0,
                                0.0,
                                1.0,
                                20.0,
                                marks,
                            );
                            if edit.is_some() {
                                result = edit;
                            }
                        });
                    },
                );
            }
            result.unwrap()
        };
        assert_eq!(drag(Item::Lyric(0), 80.0, 126.0, false), (1.5, 2.5, 0));
        assert_eq!(drag(Item::Lyric(0), 42.0, 88.0, false), (1.5, 2.0, 0));
        assert_eq!(drag(Item::Lyric(0), 80.0, 126.0, true).0, 1.46);
        assert_eq!(drag(Item::Lyric(0), 138.0, 184.0, false).1, 2.46);
        assert_eq!(drag(Item::Clip(0), 138.0, 95.0, false), (1.0, 1.5, 0));
    }
}
