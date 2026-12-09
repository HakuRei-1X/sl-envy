use crate::{beats, clip_edit::Edge, model::Project};
use eframe::egui;

pub fn lanes(ranges: impl IntoIterator<Item = (f64, f64)>) -> (Vec<usize>, usize) {
    let ranges: Vec<_> = ranges.into_iter().collect();
    let mut order: Vec<_> = (0..ranges.len()).collect();
    order.sort_by(|&a, &b| ranges[a].0.total_cmp(&ranges[b].0));
    let mut rows = vec![0; ranges.len()];
    let mut ends = Vec::new();
    for index in order {
        let (start, end) = ranges[index];
        if end <= start { continue; }
        let row = ends.iter().position(|&last| last <= start).unwrap_or(ends.len());
        if row == ends.len() { ends.push(end); } else { ends[row] = end; }
        rows[index] = row;
    }
    (rows, ends.len())
}

#[derive(Clone, Copy, PartialEq)]
pub enum Item { Clip(usize), Lyric(usize), Slow(usize), Image(usize), Adjustment(usize), Audio(usize), Cinema(usize) }

impl Item {
    pub fn times(self, p: &Project) -> (f64, f64) {
        match self {
            Self::Clip(i) => { let at=p.clip_starts().nth(i).unwrap(); (at,at+p.clips[i].duration()) }
            Self::Lyric(i) => (p.lyrics[i].start,p.lyrics[i].end),
            Self::Slow(i) => (p.slows[i].start,p.slows[i].end),
            Self::Image(i) => (p.images[i].start,p.images[i].end),
            Self::Adjustment(i) => (p.adjustments[i].start,p.adjustments[i].end),
            Self::Audio(i) => p.audio_tracks[i].range(p.full_duration()).unwrap_or((0.0, 0.0)),
            Self::Cinema(i) => p.cinema_layers().nth(i).and_then(|bars| bars.range(p.full_duration())).unwrap_or((0.0, 0.0)),
        }
    }
    pub fn assign(self, p: &mut Project, start: f64, end: f64) {
        match self {
            Self::Clip(i) => p.edit_clip(i,start,end),
            Self::Lyric(i) => {if !p.lock_lyrics {p.lyrics[i].start=start; p.lyrics[i].end=end;}}
            Self::Slow(i) => { p.slows[i].start=start; p.slows[i].end=end; }
            Self::Image(i) => { p.images[i].start=start; p.images[i].end=end; }
            Self::Adjustment(i) => { p.adjustments[i].start=start; p.adjustments[i].end=end; }
            Self::Audio(i) => {
                let (old_start, old_end) = self.times(p);
                let moving = ((end - start) - (old_end - old_start)).abs() < 1e-6;
                let track = &mut p.audio_tracks[i];
                if !moving { track.source_start = (track.source_start + (start - old_start) * track.effective_speed()).max(0.0); }
                track.start = start;
                track.length = end - start;
            }
            Self::Cinema(i) => {
                if let Some(bars) = p.cinema_mut(i) { bars.start = start; bars.end = end; }
            }
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Handle { Left, #[default] Body, Right }

pub fn clip_trim_grips(bar: egui::Rect) -> [egui::Rect; 2] {
    let width = 14.0_f32.min(bar.width() / 3.0);
    [
        egui::Rect::from_x_y_ranges(bar.left()..=bar.left() + width, bar.y_range()),
        egui::Rect::from_x_y_ranges(bar.right() - width..=bar.right(), bar.y_range()),
    ]
}

pub fn paint_clip_trim_grips(ui: &egui::Ui, painter: &egui::Painter, id: egui::Id,
    bar: egui::Rect, selected: bool) {
    let active = ui.data(|data| data.get_temp::<Handle>(id.with("drag_handle")));
    let pointer = ui.input(|input| input.pointer.hover_pos())
        .filter(|pos| painter.clip_rect().contains(*pos));
    for (grip, edge) in clip_trim_grips(bar).into_iter().zip([Handle::Left, Handle::Right]) {
        if !grip.intersects(painter.clip_rect()) { continue; }
        let engaged = active == Some(edge) || pointer.is_some_and(|point| grip.contains(point));
        let ink = if engaged { egui::Color32::WHITE }
            else if selected { egui::Color32::from_gray(240) }
            else { egui::Color32::from_gray(180) };
        let face = grip.shrink2(egui::vec2((grip.width() * 0.16).min(2.5), 2.5));
        let width = face.width();
        if width < 2.0 {
            painter.vline(grip.center().x, grip.y_range(), (1.0, ink));
            continue;
        }
        let fill = if engaged { egui::Color32::from_gray(70) }
            else { egui::Color32::from_rgba_unmultiplied(36, 36, 36, 220) };
        painter.rect(face, 3, fill, (1.0, ink), egui::StrokeKind::Inside);
        let center = face.center();
        let direction = if edge == Handle::Left { -1.0 } else { 1.0 };
        if width >= 8.0 {
            let tip = center + egui::vec2(direction * 2.0, 0.0);
            let branch = center - egui::vec2(direction * 1.5, 0.0);
            painter.line_segment([branch - egui::vec2(0.0, 3.0), tip], (1.2, ink));
            painter.line_segment([tip, branch + egui::vec2(0.0, 3.0)], (1.2, ink));
        }
    }
}

pub fn preview_rect(ui: &egui::Ui, id: egui::Id, bar: egui::Rect, item: Item,
    project: &Project, scale: f64, track_pitch: f32,
) -> egui::Rect {
    let Some((start, end, track_delta)) = ui.data(|data| data.get_temp::<(f64, f64, i32)>(id)) else { return bar; };
    let (original_start, original_end) = item.times(project);
    let mut preview = bar.translate(egui::vec2(0.0, track_delta as f32 * track_pitch));
    preview.min.x += ((start-original_start)*scale) as f32;
    preview.max.x += ((end-original_end)*scale) as f32;
    preview
}

// Mouse-up clears press_origin, even when the final movement is in the same frame.
pub(crate) fn drag_points(response: &egui::Response) -> Option<(egui::Pos2, egui::Pos2)> {
    let button = egui::PointerButton::Primary;
    let key = response.id.with("press_origin");
    if response.dragged_by(button) {
        let origin = response.ctx.input(|input| input.pointer.press_origin())?;
        response.ctx.data_mut(|data| data.insert_temp(key, origin));
        return Some((origin, response.interact_pointer_pos()?));
    }
    if response.drag_stopped_by(button) {
        let origin = response.ctx.data_mut(|data| data.remove_temp::<egui::Pos2>(key))?;
        let release = response.ctx.input(|input| input.events.iter().rev().find_map(|event| match event {
            egui::Event::PointerButton { pos, button: released, pressed: false, .. } if *released == button => Some(*pos),
            _ => None,
        }))?;
        return Some((origin, release));
    }
    None
}

pub fn interact(ui: &egui::Ui, id: egui::Id, bar: egui::Rect, visible: egui::Rect,
    item: Item, project: &Project, scale: f64, snap: bool, _grid: f64, playhead: f64, media_end: f64, track_pitch: f32,
    beats: beats::Marks<'_>,
) -> (egui::Response, Option<(f64, f64, i32)>) {
    if matches!(item,Item::Lyric(_)) && project.lock_lyrics {
        return (ui.interact(bar.intersect(visible),id,egui::Sense::click()),None);
    }
    let response=ui.interact(bar.intersect(visible),id,egui::Sense::click_and_drag());

    // Generous invisible edge targets; the painted item and visible handles stay unchanged.
    let grip=9.0_f32.min(bar.width()/3.0);
    let handle=|pos:egui::Pos2| {
        if matches!(item, Item::Clip(_) | Item::Audio(_)) {
            let [left, right] = clip_trim_grips(bar);
            return if left.contains(pos) { Handle::Left }
                else if right.contains(pos) { Handle::Right }
                else { Handle::Body };
        }
        if pos.x <= bar.left()+grip { Handle::Left }
        else if pos.x >= bar.right()-grip { Handle::Right }
        else { Handle::Body }
    };
    if response.hovered() {
        if let Some(pos)=response.hover_pos() {
            ui.ctx().set_cursor_icon(match handle(pos) {Handle::Body=>egui::CursorIcon::Grab,_=>egui::CursorIcon::ResizeHorizontal});
        }
    }
    if !(response.dragged_by(egui::PointerButton::Primary) || response.drag_stopped_by(egui::PointerButton::Primary)) {return (response,None);}
    let Some((origin,pos))=drag_points(&response) else {
        let edit = if response.drag_stopped() {
            ui.data_mut(|data| {
                data.remove::<Handle>(id.with("drag_handle"));
                data.remove_temp::<(f64,f64,i32)>(id)
            })
        } else { None };
        return (response, edit);
    };
    let (a,b)=item.times(project);
    let duration=project.full_duration();
    let mut lo=0.0;
    let mut hi=duration;
    let slow=matches!(item,Item::Slow(_));
    let lyric = matches!(item,Item::Lyric(_));
    if lyric || matches!(item,Item::Clip(_)) { hi = f64::INFINITY; }
    if slow {
        for r in &project.slows {
            if r.end<=a { lo=f64::max(lo,r.end); }
            if r.start>=b { hi=f64::min(hi,r.start); }
        }
    }
    let drag_handle = id.with("drag_handle");
    let mode = ui.data_mut(|data| {
        if response.drag_stopped() {
            data.remove_temp::<Handle>(drag_handle).unwrap_or_else(|| handle(origin))
        } else {
            *data.get_temp_mut_or_insert_with(drag_handle, || handle(origin))
        }
    });
    ui.ctx().set_cursor_icon(if mode == Handle::Body { egui::CursorIcon::Grabbing }
        else { egui::CursorIcon::ResizeHorizontal });
    if let Item::Audio(i) = item {
        let track = &project.audio_tracks[i];
        let speed = track.effective_speed();
        match mode {
            Handle::Body => { lo = 0.0; hi = f64::INFINITY; }
            Handle::Right => hi = b.max(a + (media_end - track.source_start) / speed),
            Handle::Left => lo = (a - track.source_start / speed).max(0.0),
        }
    }
    let raw_delta = (pos.x-origin.x) as f64/scale;
    let mut delta = raw_delta;
    let mut snapped = None;
    let bypass_snap = ui.input(|i| i.modifiers.alt);
    let trim = match (item, mode) {
        (Item::Clip(i), Handle::Left) => Some((Edge::Left, project.trim_limits(i, a, Edge::Left, media_end))),
        (Item::Clip(i), Handle::Right) => Some((Edge::Right, project.trim_limits(i, a, Edge::Right, media_end))),
        _ => None,
    };
    let minimum = if slow { 0.3 } else if lyric { 0.05 } else { 0.1 };
    if !bypass_snap && (snap || !beats.is_empty()) {
        let (min_delta, max_delta) = match (mode, trim) {
            (Handle::Left, Some((_, (min, max)))) => (min - a, max - a),
            (Handle::Right, Some((_, (min, max)))) => (min - b, max - b),
            (Handle::Body, _) => (lo - a, (hi - (b - a)).max(lo) - a),
            (Handle::Left, _) => (lo - a, (b - minimum).max(lo) - a),
            (Handle::Right, _) => (a + minimum - b, hi.max(a + minimum) - b),
        };
        let mut targets = Vec::new();
        if snap {
            targets.extend([(0.0, "Start"), (playhead, "Playhead")]);
            if project.song.is_some() {
                targets.push((project.song_duration.unwrap_or(duration), "Music end"));
            }
            for (count, make_item, label) in [
            (project.clips.len(), Item::Clip as fn(usize) -> Item, "Video edge"),
            (project.lyrics.len(), Item::Lyric, "Lyric edge"),
            (project.audio_tracks.len(), Item::Audio, "Audio edge"),
            (project.images.len(), Item::Image, "Image edge"),
            (project.slows.len(), Item::Slow, "Slow motion edge"),
            (project.adjustments.len(), Item::Adjustment, "Adjustment edge"),
            (project.cinema_layers().count(), Item::Cinema, "Cinematic bar edge"),
            ] {
                for other in (0..count).map(make_item).filter(|other| *other != item) {
                    let (start, end) = other.times(project);
                    if end > start { targets.extend([(start, label), (end, label)]); }
                }
            }
        }
        let mut nearest = (8.0 / scale).min(2.0);
        let active_edges: &[f64] = match mode {
            Handle::Left => &[a],
            Handle::Right => &[b],
            Handle::Body => &[a, b],
        };
        for &edge in active_edges {
            let time = edge + raw_delta;
            let mark = (time / 30.0).round() * 30.0;
            let can_snap_to_beat = snap || trim.is_some() || (lyric && mode != Handle::Right && edge == a);
            let beat = can_snap_to_beat.then(|| beats.nearest(time, nearest.min(beats::SNAP_SECONDS),
                edge + min_delta, edge + max_delta)).flatten();
            for (target, label) in targets.iter().copied().chain(snap.then_some((mark, "30-second mark")))
                .chain(beat.map(|target| (target, "Beat")))
            {
                let proposed = target - edge;
                let distance = (target - time).abs();
                if target >= 0.0 && (min_delta..=max_delta).contains(&proposed) && distance <= nearest {
                    nearest = distance;
                    delta = proposed;
                    snapped = Some((target, label));
                }
            }
        }
    }
    let bounds=match mode {
        Handle::Body=>{let start=(a+delta).clamp(lo,(hi-(b-a)).max(lo)); (start,start+b-a)}
        Handle::Left=>((a+delta).clamp(lo,(b-minimum).max(lo)),b),
        Handle::Right=>(a,(b+delta).clamp(a+minimum,hi.max(a+minimum))),
    };
    let mut bounds=bounds;
    let mut track_delta=0;
    if let Item::Clip(index)=item {
        if let Some((edge, (min, max)))=trim {
            if edge==Edge::Left {bounds.0=(a+delta).clamp(min,max.max(min));}
            else {bounds.1=(b+delta).clamp(min,max.max(min));}
        } else {
            let old=project.clips[index].track.min(7) as i32;
            let moved=((pos.y-origin.y)/track_pitch.max(1.0)).round() as i32;
            track_delta=(old+moved).clamp(0,7)-old;
        }
    }
    let edit=(bounds.0,bounds.1,track_delta);
    if response.drag_stopped() { ui.data_mut(|d|d.remove::<(f64,f64,i32)>(id)); return (response,Some(edit)); }
    let snapped = snapped.filter(|(target, _)| {
        (bounds.0 - target).abs() < 1e-7 || (bounds.1 - target).abs() < 1e-7
    });
    let trim_edge = match mode {
        Handle::Left => Some((Edge::Left, bounds.0)),
        Handle::Right => Some((Edge::Right, bounds.1)),
        Handle::Body => None,
    };
    if let Some(time) = snapped.map(|(time, _)| time).or_else(|| trim_edge.map(|(_, time)| time)) {
        let x = bar.left() + ((time - a) * scale) as f32;
        ui.painter_at(visible).vline(x, visible.y_range(), (1.5, crate::accent_ink()));
    }
    if trim_edge.is_some() || snapped.is_some() {
        egui::Tooltip::always_open(
            ui.ctx().clone(), ui.layer_id(), id.with("snap_hint"),
            egui::PopupAnchor::Pointer,
        ).show(|ui| {
            if let Some((edge, time)) = trim_edge {
                let label = if edge == Edge::Left { "Trim start" } else { "Trim end" };
                ui.strong(format!("{label} · {}", crate::srt::timecode(time)));
                ui.small(format!("Clip length {:.2}s", bounds.1 - bounds.0));
            }
            if let Some((target, label)) = snapped {
                ui.small(format!("{label} · {}", crate::srt::short_timecode(target)));
            }
        });
    }
    ui.data_mut(|d|d.insert_temp(id,edit));
    // Paint the clip at the pending position on the next frame without rebuilding media.
    ui.ctx().request_repaint();
    (response,None)
}

#[cfg(test)]
mod tests {
    #[test]
    fn overlapping_items_get_separate_rows_and_touching_items_share_a_row() {
        let (rows, count) = super::lanes([(4.0,8.0),(0.0,5.0),(5.0,7.0),(1.0,2.0)]);
        assert_eq!(count, 2);
        assert_ne!(rows[0], rows[1]);
        assert_ne!(rows[0], rows[2]);
        assert_eq!(rows[1], rows[2]);
        assert_eq!(super::lanes([]).1, 0);
    }
    use super::*;
    #[test]
    fn pointer_drag_changes_range_once_on_release() {
        let ctx=egui::Context::default();
        let mut project=Project::default();
        project.slows.push(crate::slow::Range {start:1.0,end:4.0,speed:0.5});
        project.lyrics.push(crate::model::Lyric {start:0.0,end:10.0,text:"end".into(),color:None,confidence:None, reviewed: false,look:None,look_overrides:Default::default(),keyframes:vec![]});
        let start=egui::pos2(80.0,50.0);
        let end=egui::pos2(120.0,50.0);
        let button=|pos,pressed|egui::Event::PointerButton {pos,pressed,button:egui::PointerButton::Primary,modifiers:Default::default()};
        let mut edits=Vec::new();
        for events in [vec![],vec![egui::Event::PointerMoved(start),button(start,true)],vec![egui::Event::PointerMoved(end)],vec![button(end,false)]] {
            let input=egui::RawInput { events, ..Default::default() };
            let _=ctx.run(input,|ctx| {
                egui::CentralPanel::default().show(ctx,|ui|{
                    let bar=egui::Rect::from_min_max(egui::pos2(40.0,40.0),egui::pos2(160.0,60.0));
                    if let (_,Some(bounds))=interact(ui,ui.id().with("bar"),bar,ui.clip_rect(),Item::Slow(0),&project,40.0,false,1.0,0.0,0.0,20.0,Default::default()) { edits.push(bounds); }
                });
            });
        }
        assert_eq!(edits,vec![(2.0,5.0,0)]);
    }
}


/// Fades sit inside a media clip's full-height trim zones.
pub fn fade_handles(ui: &egui::Ui, id: egui::Id, bar: egui::Rect, visible: egui::Rect,
    length: f64, fade_in: f64, fade_out: f64, scale: f64, clip_trim: bool,
) -> Option<(f64, f64)> {
    if !bar.intersects(visible) || bar.width() < 20.0 { return None; }
    let trim_width = if clip_trim { clip_trim_grips(bar)[0].width() } else { 0.0 };
    let interior = bar.shrink2(egui::vec2(trim_width, 0.0));
    let hit_width = 11.0_f32.min(interior.width() / 2.0);
    let inset = hit_width / 2.0 + 0.5;
    let fade_x = if clip_trim { interior.left() + inset..=interior.right() - inset }
        else { bar.left() + 5.0..=bar.right() - 5.0 };
    let fade_scale = if clip_trim {
        ((fade_x.end() - fade_x.start()) as f64 / length.max(0.001)).max(0.001)
    } else { scale };
    let mut values = [fade_in.clamp(0.0,length), fade_out.clamp(0.0,length)];
    let mut commit = false;
    let painter = ui.painter_at(visible.intersect(bar));
    for index in 0..2 {
        let direction = if index == 0 { 1.0 } else { -1.0 };
        let origin_x = match (clip_trim, index) {
            (true, 0) => *fade_x.start(),
            (true, _) => *fade_x.end(),
            (false, 0) => bar.left() + 6.0,
            (false, _) => bar.right() - 6.0,
        };
        let position = |value| (origin_x + (value * fade_scale * direction) as f32)
            .clamp(*fade_x.start(), *fade_x.end());
        let x = position(values[index]);
        let handle_id = id.with(("fade", index));
        let response = ui.interact(
            egui::Rect::from_center_size(egui::pos2(x,bar.top()+5.0),egui::vec2(hit_width, 11.0)).intersect(visible),
            handle_id, egui::Sense::drag(),
        ).on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
        if let Some((origin, pointer)) = drag_points(&response) {
            values[index] = (values[index] + f64::from(pointer.x-origin.x) / fade_scale * direction)
                .clamp(0.0, (length-values[1-index]).max(0.0));
            commit |= response.drag_stopped_by(egui::PointerButton::Primary);
            ui.ctx().request_repaint();
        }
        let x = position(values[index]);
        let edge = if index == 0 { bar.left() } else { bar.right() };
        if values[index] > 0.0 {
            painter.add(egui::Shape::convex_polygon(vec![
                egui::pos2(edge,bar.top()), egui::pos2(x,bar.top()), egui::pos2(edge,bar.bottom()),
            ],egui::Color32::from_black_alpha(90),egui::Stroke::NONE));
            painter.line_segment([egui::pos2(edge,bar.bottom()),egui::pos2(x,bar.top()+4.0)],
                (1.2,egui::Color32::WHITE));
        }
        let handle=egui::Rect::from_center_size(egui::pos2(x,bar.top()+5.0),egui::vec2(6.0_f32.min(hit_width), 6.0));
        painter.rect_filled(handle,1,egui::Color32::WHITE);
        if response.dragged() {
            painter.text(egui::pos2(x,bar.top()+15.0),egui::Align2::CENTER_TOP,
                format!("{:.2}s",values[index]),egui::FontId::monospace(10.0),egui::Color32::WHITE);
        }
        let label = if index == 0 { "Fade in" } else { "Fade out" };
        response.clone().on_hover_text(format!("{label} — drag the top square. {:.2}s",values[index]));
    }
    commit.then_some((values[0], values[1]))
}



#[cfg(test)]
mod handle_tests {
    use super::*;

    fn input(events: Vec<egui::Event>) -> egui::RawInput {
        egui::RawInput { events, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(500.0,300.0))), ..Default::default() }
    }
    fn button(pos:egui::Pos2, pressed:bool) -> egui::Event {
        egui::Event::PointerButton {pos,pressed,button:egui::PointerButton::Primary,modifiers:Default::default()}
    }

    #[test]
    fn audio_trim_snaps_to_video_edges_and_thirty_second_marks() {
        let project: Project = serde_json::from_value(serde_json::json!({
            "audio_tracks":[{"path":"audio.wav","start":20,"length":7,"media_duration":20}],
            "clips":[{"name":"Video","path":"video.mp4","source_start":0,"source_end":2,
                "timeline_start":35,"fps":30,"width":64,"height":64,"has_audio":false}]
        })).unwrap();
        let bar = egui::Rect::from_min_max(egui::pos2(40.0, 40.0), egui::pos2(180.0, 80.0));
        let from = egui::pos2(175.0, 60.0);
        for (pointer, expected) in [(egui::pos2(232.0, 60.0), 30.0), (egui::pos2(333.0, 60.0), 35.0)] {
            let ctx = egui::Context::default();
            let mut edit = None;
            for events in [vec![], vec![egui::Event::PointerMoved(from), button(from, true)],
                vec![egui::Event::PointerMoved(pointer)], vec![button(pointer, false)]]
            {
                let _ = ctx.run(input(events), |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let (_, result) = interact(ui, ui.id().with("audio"), bar, ui.clip_rect(),
                            Item::Audio(0), &project, 20.0, true, 1.0, 0.0, 20.0, 48.0, Default::default());
                        if result.is_some() { edit = result; }
                    });
                });
            }
            assert_eq!(edit, Some((20.0, expected, 0)));
        }
    }

    #[test]
    fn an_audio_trim_can_be_extended_to_its_original_media_end_after_reload() {
        let ctx = egui::Context::default();
        let mut project: Project = serde_json::from_value(serde_json::json!({"audio_tracks":[{
            "path":"voice.wav", "start":2, "source_start":4, "length":3, "speed":2, "media_duration":18
        }]})).unwrap();
        project = serde_json::from_str(&serde_json::to_string(&project).unwrap()).unwrap();
        let rect = egui::Rect::from_min_max(egui::pos2(80.0, 40.0), egui::pos2(200.0, 80.0));
        let from = egui::pos2(193.0, 60.0);
        let to = egui::pos2(420.0, 60.0);
        for events in [vec![], vec![egui::Event::PointerMoved(from), button(from, true)],
            vec![egui::Event::PointerMoved(to)], vec![button(to, false)]] {
            let _ = ctx.run(input(events), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let item = Item::Audio(0);
                    let media_end = project.audio_tracks[0].media_duration.unwrap();
                    if let (_, Some((start, end, _))) = interact(ui, ui.id().with("audio"), rect, ui.clip_rect(), item,
                        &project, 40.0, false, 1.0, 0.0, media_end, 48.0, Default::default())
                    {
                        item.assign(&mut project, start, end);
                    }
                });
            });
        }
        let track = &project.audio_tracks[0];
        assert_eq!((track.start, track.source_start, track.length), (2.0, 4.0, 7.0));
    }

    #[test]
    fn dragging_the_middle_of_a_clip_moves_instead_of_trimming() {
        let ctx=egui::Context::default();
        let p:Project=serde_json::from_value(serde_json::json!({"clips":[{
            "path":"clip.mp4","name":"clip","source_start":0,"source_end":3,
            "timeline_start":2,"fps":30,"width":64,"height":64,"has_audio":false
        }]})).unwrap();
        let from=egui::pos2(80.0,60.0);
        let to=egui::pos2(120.0,60.0);
        let mut edits=Vec::new();
        for events in [vec![],vec![egui::Event::PointerMoved(from),button(from,true)],
            vec![egui::Event::PointerMoved(to)],vec![egui::Event::PointerMoved(to+egui::vec2(20.0,0.0)),button(to+egui::vec2(20.0,0.0),false)]]
        {
            let _=ctx.run(input(events),|ctx| {
                egui::CentralPanel::default().show(ctx,|ui| {
                    let rect=egui::Rect::from_min_max(egui::pos2(40.0,40.0),egui::pos2(160.0,80.0));
                    if let (_,Some(edit))=interact(ui,ui.id().with("clip"),rect,ui.clip_rect(),Item::Clip(0),&p,
                        40.0,false,1.0,0.0,3.0,48.0,Default::default())
                    { edits.push(edit); }
                });
            });
        }
        assert_eq!(edits,[(3.5,6.5,0)]);
    }

    #[test]
    fn either_clip_end_trims_at_any_height() {
        let rect = egui::Rect::from_min_max(egui::pos2(40.0, 40.0), egui::pos2(160.0, 80.0));
        for y in [41.0, 60.0, 79.0] {
            for (from, dx, expected) in [
                (egui::pos2(52.0, y), 30.0, (2.75, 5.0, 0)),
                (egui::pos2(148.0, y), -30.0, (2.0, 4.25, 0)),
            ] {
                let ctx = egui::Context::default();
                let project: Project = serde_json::from_value(serde_json::json!({"clips": [{
                    "path":"clip.mp4","name":"clip","source_start":1,"source_end":4,
                    "timeline_start":2,"fps":30,"width":64,"height":64,"has_audio":false
                }]})).unwrap();
                let to = from + egui::vec2(dx, 55.0);
                let mut edits = Vec::new();
                for events in [vec![], vec![egui::Event::PointerMoved(from), button(from, true)],
                    vec![egui::Event::PointerMoved(to)], vec![button(to, false)]] {
                    let _ = ctx.run(input(events), |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            let id = ui.id().with("clip");
                            let (_, edit) = interact(ui, id, rect, ui.clip_rect(), Item::Clip(0),
                                &project, 40.0, false, 1.0, 0.0, 4.0, 48.0, Default::default());
                            assert!(fade_handles(ui, id, rect, ui.clip_rect(), 3.0, 0.0, 0.0, 40.0, true).is_none());
                            if let Some(edit) = edit { edits.push(edit); }
                        });
                    });
                }
                assert_eq!(edits, [expected]);
            }
        }
        let narrow = egui::Rect::from_min_size(rect.min, egui::vec2(7.0, 44.0));
        let [left, right] = clip_trim_grips(narrow);
        assert!(left.right() < right.left());
        assert!(!left.contains(narrow.center()) && !right.contains(narrow.center()));
    }

    #[test]
    fn audio_edges_trim_from_any_height_with_wider_targets() {
        let rect = egui::Rect::from_min_max(egui::pos2(40.0, 40.0), egui::pos2(160.0, 80.0));
        for y in [41.0, 60.0, 79.0] {
            for (from, dx, expected) in [
                (egui::pos2(48.0, y), 40.0, (2.0, 5.0, 0)),
                (egui::pos2(152.0, y), -40.0, (1.0, 4.0, 0)),
            ] {
                let ctx = egui::Context::default();
                let mut project = Project::default();
                project.audio_tracks.push(crate::model::AudioTrack {
                    start: 1.0, length: 4.0, ..Default::default()
                });
                let to = from + egui::vec2(dx, 0.0);
                let mut edits = Vec::new();
                for events in [vec![], vec![egui::Event::PointerMoved(from), button(from, true)],
                    vec![egui::Event::PointerMoved(to)], vec![button(to, false)]] {
                    let _ = ctx.run(input(events), |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            let (_, edit) = interact(ui, ui.id().with("audio"), rect, ui.clip_rect(),
                                Item::Audio(0), &project, 40.0, false, 1.0, 0.0, 0.0, 48.0,
                                Default::default());
                            if let Some(edit) = edit { edits.push(edit); }
                        });
                    });
                }
                assert_eq!(edits, [expected]);
            }
        }
    }

    #[test]
    fn video_fade_handle_stays_outside_the_trim_zones() {
        let ctx = egui::Context::default();
        let project: Project = serde_json::from_value(serde_json::json!({"clips": [{
            "path":"clip.mp4","name":"clip","source_start":1,"source_end":4,
            "timeline_start":2,"fps":30,"width":64,"height":64,"has_audio":false
        }]})).unwrap();
        let rect = egui::Rect::from_min_max(egui::pos2(40.0, 40.0), egui::pos2(160.0, 80.0));
        let from = egui::pos2(60.0, 45.0);
        let to = from + egui::vec2(40.0, 0.0);
        let mut fades = Vec::new();
        for events in [vec![], vec![egui::Event::PointerMoved(from), button(from, true)],
            vec![egui::Event::PointerMoved(to)], vec![button(to, false)]] {
            let _ = ctx.run(input(events), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let id = ui.id().with("video");
                    let (_, edit) = interact(ui, id, rect, ui.clip_rect(), Item::Clip(0),
                        &project, 40.0, false, 1.0, 0.0, 4.0, 48.0, Default::default());
                    assert!(edit.is_none());
                    if let Some(fade) = fade_handles(ui, id, rect, ui.clip_rect(), 3.0, 0.0, 0.0, 40.0, true) {
                        fades.push(fade);
                    }
                });
            });
        }
        assert_eq!(fades, [(1.5, 0.0)]);
    }

    #[test]
    fn fade_handle_commits_seconds_once_on_release() {
        let ctx=egui::Context::default();
        let from=egui::pos2(46.0,45.0);
        let to=egui::pos2(86.0,45.0);
        let mut edits=Vec::new();
        for events in [vec![],vec![egui::Event::PointerMoved(from),button(from,true)],
            vec![egui::Event::PointerMoved(to)],vec![egui::Event::PointerMoved(to+egui::vec2(20.0,0.0)),button(to+egui::vec2(20.0,0.0),false)]]
        {
            let _=ctx.run(input(events),|ctx| {
                egui::CentralPanel::default().show(ctx,|ui| {
                    let rect=egui::Rect::from_min_max(egui::pos2(40.0,40.0),egui::pos2(200.0,80.0));
                    if let Some(fades)=fade_handles(ui,ui.id().with("fade"),rect,ui.clip_rect(),4.0,0.0,0.0,40.0,false) {
                        edits.push(fades);
                    }
                });
            });
        }
        assert_eq!(edits,[(1.5,0.0)]);
    }
}

