use crate::model::Project;
use eframe::egui;
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
pub struct Range {
    pub start: f64,
    pub end: f64,
    pub speed: f64,
}

fn available_interval(project: &Project, at: f64) -> Option<(f64, f64)> {
    if project.clips.is_empty() { return None; }
    let duration = project.duration();
    let mut start = at.clamp(0.0,(duration-0.3).max(0.0));
    let mut end = duration;
    let mut ranges: Vec<_> = project.slows.iter().collect();
    ranges.sort_by(|a,b| a.start.total_cmp(&b.start));
    for r in ranges {
        if r.start > start + 0.000001 { end = end.min(r.start); break; }
        start = start.max(r.end);
    }
    end = end.min(start+3.0);
    (end-start >= 0.3-0.000001).then_some((start,end))
}

/// Velocity edit around a moment: rush in fast, hang in slow motion on the
/// hit, rush out. Replaces timed-speed ranges it overlaps. Returns false
/// when there is no video at that point.
pub fn velocity_ramp(project: &mut Project, at: f64) -> bool {
    let end = project.duration();
    if project.clips.is_empty() || end < 1.0 { return false; }
    let at = at.clamp(0.5, (end - 1.0).max(0.5));
    let pieces = [(at - 0.5, at - 0.15, 2.5), (at - 0.15, at + 0.6, 0.4), (at + 0.6, at + 1.0, 2.0)];
    let (a, b) = (pieces[0].0.max(0.0), pieces[2].1.min(end));
    project.slows.retain(|r| r.end <= a || r.start >= b);
    for (start, stop, speed) in pieces {
        let (start, stop) = (start.max(0.0), stop.min(end));
        if stop - start > 0.1 { project.slows.push(Range { start, end: stop, speed }); }
    }
    project.slows.sort_by(|a, b| a.start.total_cmp(&b.start));
    true
}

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

/// Follow Python's _clip_slows / _slow_graph frame grid. The source cursor
/// advances more slowly inside a range while the output clock stays fixed.
pub fn append(graph: &mut Vec<String>, project: &Project, i:impl std::fmt::Display, at:f64, length:f64) -> String {
    let fps=project.fps;
    let total=(length*fps).round_ties_even() as i64;
    let frame=|t:f64| ((t-at)*fps).round_ties_even().clamp(0.0,total as f64) as i64;
    let mut ranges:Vec<_>=project.slows.iter().filter(|r| r.speed.is_finite() && (r.speed - 1.0).abs() > 0.005 && r.end>at && r.start<at+length).collect();
    ranges.sort_by(|a,b| a.start.total_cmp(&b.start));
    let mut cursor=0;
    let mut pieces=Vec::new();
    for r in ranges {
        let a=frame(r.start).max(cursor);
        let b=frame(r.end);
        if b-a<4 { continue; }
        if a>cursor { pieces.push((a-cursor,1.0)); }
        pieces.push((b-a,r.speed.clamp(0.1,4.0)));
        cursor=b;
    }
    let input=format!("base{i}");
    if pieces.is_empty() { return input; }
    if total>cursor { pieces.push((total-cursor,1.0)); }
    let labels:String=(0..pieces.len()).map(|n|format!("[sl{i}s{n}]")).collect();
    graph.push(format!("[{input}]split={}{labels}",pieces.len()));
    let mut source=0.0_f64;
    let mut outputs=String::new();
    for (n,(frames,rate)) in pieces.iter().copied().enumerate() {
        let first=source.round_ties_even() as i64;
        source+=frames as f64*rate;
        let last=(source.round_ties_even() as i64).max(first+1);
        let mut filters=format!("trim=start_frame={first}:end_frame={last},setpts=(PTS-STARTPTS)/{rate:.8}");
        if rate<1.0 {
            let interpolate=match (project.slow_mode.as_str(),last-first>=2) {
                ("blend",true)=>format!("minterpolate=fps={fps}:mi_mode=blend:scd=none"),
                ("flow",true)=>format!("minterpolate=fps={fps}:mi_mode=mci:mc_mode=aobmc:me_mode=bidir:me=epzs:mb_size=16:search_param=32:vsbmc=1:scd=none"),
                _=>format!("fps={fps}"),
            };
            // Give interpolators a trailing reference even for a two-frame excerpt.
            filters.push_str(&format!(",tpad=stop_mode=clone:stop_duration=1,{interpolate},tpad=stop_mode=clone:stop_duration=1"));
        } else if rate>1.0 {
            // Fast parts drop frames; a held last frame covers a short source.
            filters.push_str(&format!(",fps={fps},tpad=stop_mode=clone:stop_duration=1"));
        }
        graph.push(format!("[sl{i}s{n}]{filters},trim=end_frame={frames},setpts=N/({fps}*TB)[sl{i}p{n}]"));
        outputs.push_str(&format!("[sl{i}p{n}]"));
    }
    let output=format!("slow{i}");
    graph.push(format!("{outputs}concat=n={}:v=1:a=0,fps={fps}[{output}]",pieces.len()));
    output
}
