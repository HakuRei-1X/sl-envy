use crate::model::Project;
use eframe::egui;

#[derive(Clone, Copy, PartialEq)]
pub enum Item { Clip(usize), Lyric(usize), Slow(usize), Image(usize), Adjustment(usize) }

impl Item {
    pub fn times(self, p: &Project) -> (f64, f64) {
        match self {
            Self::Clip(i) => { let at=p.clip_starts().nth(i).unwrap(); (at,at+p.clips[i].duration()) }
            Self::Lyric(i) => (p.lyrics[i].start,p.lyrics[i].end),
            Self::Slow(i) => (p.slows[i].start,p.slows[i].end),
            Self::Image(i) => (p.images[i].start,p.images[i].end),
            Self::Adjustment(i) => (p.adjustments[i].start,p.adjustments[i].end),
        }
    }
    pub fn assign(self, p: &mut Project, start: f64, end: f64) {
        match self {
            Self::Clip(i) => p.edit_clip(i,start,end),
            Self::Lyric(i) => {if !p.lock_lyrics {p.lyrics[i].start=start; p.lyrics[i].end=end;}}
            Self::Slow(i) => { p.slows[i].start=start; p.slows[i].end=end; }
            Self::Image(i) => { p.images[i].start=start; p.images[i].end=end; }
            Self::Adjustment(i) => { p.adjustments[i].start=start; p.adjustments[i].end=end; }
        }
    }
}

#[derive(Clone, Copy)]
enum Handle { Left, Body, Right }

pub fn interact(ui: &egui::Ui, id: egui::Id, bar: egui::Rect, visible: egui::Rect,
    item: Item, project: &Project, scale: f64, snap: bool, grid: f64, playhead: f64, media_end: f64, track_pitch: f32
) -> (bool, Option<(f64, f64, i32)>) {
    if matches!(item,Item::Lyric(_)) && project.lock_lyrics {
        return (ui.interact(bar.intersect(visible),id,egui::Sense::click()).clicked(),None);
    }
    let response=ui.interact(bar.intersect(visible),id,egui::Sense::click_and_drag());
    let clicked=response.clicked();
    let grip=5.0_f32.min(bar.width()/3.0);
    let handle=|x:f32| if x<=bar.left()+grip { Handle::Left } else if x>=bar.right()-grip { Handle::Right } else { Handle::Body };
    if response.hovered() {
        if let Some(pos)=response.hover_pos() {
            ui.ctx().set_cursor_icon(match handle(pos.x) {Handle::Body=>egui::CursorIcon::Grab,_=>egui::CursorIcon::ResizeHorizontal});
        }
    }
    if !(response.dragged() || response.drag_stopped()) {return (clicked,None);}
    let Some((origin,pos))=ui.input(|i| i.pointer.press_origin().zip(i.pointer.interact_pos())) else {
        return (clicked, if response.drag_stopped() {ui.data_mut(|d| d.remove_temp::<(f64,f64,i32)>(id))} else {None});
    };
    let (a,b)=item.times(project);
    let duration=project.duration();
    let mut lo=0.0;
    let mut hi=duration;
    let slow=matches!(item,Item::Slow(_));
    let video = slow || matches!(item,Item::Clip(_));
    let lyric = matches!(item,Item::Lyric(_));
    if lyric || matches!(item,Item::Clip(_)) { hi = f64::INFINITY; }
    if slow {
        for r in &project.slows {
            if r.end<=a { lo=f64::max(lo,r.end); }
            if r.start>=b { hi=f64::min(hi,r.start); }
        }
    }
    let mode=handle(origin.x);
    let mut delta=(pos.x-origin.x) as f64/scale;
    if (video || snap) && !ui.input(|i| i.modifiers.alt) {
        let mut targets=Vec::new();
        for (i,(clip,t)) in project.clips.iter().zip(project.clip_starts()).enumerate() { if item!=Item::Clip(i) {targets.extend([t,t+clip.duration()]);} }
        if !video {
            if lyric { for (i,line) in project.lyrics.iter().enumerate() { if item!=Item::Lyric(i) {targets.extend([line.start,line.end]);} } }
            targets.extend([0.0,playhead]);
            for track in &project.audio_tracks {if let Some((a,b))=track.range(duration) { targets.extend([a,b]); }}
            for other in (0..project.images.len()).map(Item::Image)
                .chain((0..project.slows.len()).map(Item::Slow))
                .chain((0..project.adjustments.len()).map(Item::Adjustment)).filter(|o| *o!=item) {
                let (l,r)=other.times(project); targets.extend([l,r]);
            }
        }
        let mut nearest=if lyric {6.0} else {8.0}/scale;
        let mut adjust=0.0;
        for edge in match mode {Handle::Left=>vec![a],Handle::Right=>vec![b],Handle::Body=>vec![a,b]} {
            let t=edge+delta;
            for target in targets.iter().copied().chain((!video).then_some((t/grid).round()*grid)) {
                let diff=target-t;
                if (0.0..=duration).contains(&target) && diff.abs()<=nearest { nearest=diff.abs(); adjust=diff; }
            }
        }
        delta+=adjust;
    }
    let minimum=if slow {0.3} else if lyric {0.05} else {0.1};
    let bounds=match mode {
        Handle::Body=>{let start=(a+delta).clamp(lo,(hi-(b-a)).max(lo)); (start,start+b-a)}
        Handle::Left=>((a+delta).clamp(lo,(b-minimum).max(lo)),b),
        Handle::Right=>(a,(b+delta).clamp(a+minimum,hi.max(a+minimum))),
    };
    let mut bounds=bounds;
    let mut track_delta=0;
    if let Item::Clip(index)=item {
        let edge=match mode {Handle::Left=>Some(crate::clip_edit::Edge::Left),Handle::Right=>Some(crate::clip_edit::Edge::Right),Handle::Body=>None};
        if let Some(edge)=edge {
            let (min,max)=project.trim_limits(index,a,edge,media_end);
            if edge==crate::clip_edit::Edge::Left {bounds.0=(a+delta).clamp(min,max.max(min));}
            else {bounds.1=(b+delta).clamp(min,max.max(min));}
        } else {
            let old=project.clips[index].track.min(7) as i32;
            let moved=((pos.y-origin.y)/track_pitch.max(1.0)).round() as i32;
            track_delta=(old+moved).clamp(0,7)-old;
        }
    }
    let edit=(bounds.0,bounds.1,track_delta);
    if response.drag_stopped() { ui.data_mut(|d|d.remove::<(f64,f64,i32)>(id)); return (clicked,Some(edit)); }
    ui.data_mut(|d|d.insert_temp(id,edit));
    let mut ghost=bar.translate(egui::vec2(0.0,track_delta as f32*track_pitch));
    ghost.min.x+=((bounds.0-a)*scale) as f32;
    ghost.max.x+=((bounds.1-b)*scale) as f32;
    ui.painter_at(visible).rect_stroke(ghost,2.0,(2.0,egui::Color32::WHITE),egui::StrokeKind::Inside);
    (clicked,None)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pointer_drag_changes_range_once_on_release() {
        let ctx=egui::Context::default();
        let mut project=Project::default();
        project.slows.push(crate::slow::Range {start:1.0,end:4.0,speed:0.5});
        project.lyrics.push(crate::model::Lyric {start:0.0,end:10.0,text:"end".into(),color:None,confidence:None,look:None,look_overrides:Default::default(),keyframes:vec![]});
        let start=egui::pos2(80.0,50.0);
        let end=egui::pos2(120.0,50.0);
        let button=|pos,pressed|egui::Event::PointerButton {pos,pressed,button:egui::PointerButton::Primary,modifiers:Default::default()};
        let mut edits=Vec::new();
        for events in [vec![],vec![egui::Event::PointerMoved(start),button(start,true)],vec![egui::Event::PointerMoved(end)],vec![button(end,false)]] {
            let input=egui::RawInput { events, ..Default::default() };
            let _=ctx.run(input,|ctx| {
                egui::CentralPanel::default().show(ctx,|ui|{
                    let bar=egui::Rect::from_min_max(egui::pos2(40.0,40.0),egui::pos2(160.0,60.0));
                    if let (_,Some(bounds))=interact(ui,ui.id().with("bar"),bar,ui.clip_rect(),Item::Slow(0),&project,40.0,false,1.0,0.0,0.0,20.0) { edits.push(bounds); }
                });
            });
        }
        assert_eq!(edits,vec![(2.0,5.0,0)]);
    }
}
