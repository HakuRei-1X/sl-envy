//! Timeline items and the math for dragging them: moving, trimming, limits and
//! snapping. Both editors use this, so a drag lands on the same times in each.
use crate::{beats::{self, Marks}, clip_edit::Edge, model::Project};
use serde::{Deserialize, Serialize};

/// Rows for overlapping ranges: each range gets the first row that is free at its start.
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

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", content = "index", rename_all = "lowercase")]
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
    /// Whether the item still exists in `p` (indexes go stale after deletes).
    pub fn exists(self, p: &Project) -> bool {
        match self {
            Self::Clip(i) => i < p.clips.len(),
            Self::Lyric(i) => i < p.lyrics.len(),
            Self::Slow(i) => i < p.slows.len(),
            Self::Image(i) => i < p.images.len(),
            Self::Adjustment(i) => i < p.adjustments.len(),
            Self::Audio(i) => i < p.audio_tracks.len(),
            Self::Cinema(i) => i < p.cinema_layers().count(),
        }
    }
}

/// Which part of an item a drag holds.
#[derive(Clone, Copy, Default, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Handle { Left, #[default] Body, Right }

/// Where a drag lands, and the snap target it stuck to, if any.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Drag {
    pub start: f64,
    pub end: f64,
    pub snapped: Option<(f64, &'static str)>,
}

/// How far a source can play: its known media length, else the furthest cut of the same file.
pub fn media_end(p: &Project, item: Item) -> f64 {
    match item {
        Item::Clip(i) => {
            let clip = &p.clips[i];
            clip.media_duration.unwrap_or_else(|| p.clips.iter().filter(|c| c.path == clip.path)
                .map(|c| c.source_end).fold(clip.source_end, f64::max))
        }
        Item::Audio(i) => p.audio_tracks[i].media_duration.unwrap_or(0.0),
        _ => 0.0,
    }
}

/// Times for `item` after dragging `mode` by `raw_delta` seconds. `scale` is
/// pixels per second (snapping reaches 8 px), `snap` turns on edge, playhead and
/// 30-second targets, and `beats` are the beat marks to stick to.
#[allow(clippy::too_many_arguments)]
pub fn drag(project: &Project, item: Item, mode: Handle, raw_delta: f64, scale: f64, snap: bool,
            playhead: f64, media_end: f64, beats: Marks<'_>, bypass_snap: bool) -> Drag {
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
    if let Item::Audio(i) = item {
        let track = &project.audio_tracks[i];
        let speed = track.effective_speed();
        match mode {
            Handle::Body => { lo = 0.0; hi = f64::INFINITY; }
            Handle::Right => hi = b.max(a + (media_end - track.source_start) / speed),
            Handle::Left => lo = (a - track.source_start / speed).max(0.0),
        }
    }
    let mut delta = raw_delta;
    let mut snapped = None;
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
    let mut bounds=match mode {
        Handle::Body=>{let start=(a+delta).clamp(lo,(hi-(b-a)).max(lo)); (start,start+b-a)}
        Handle::Left=>((a+delta).clamp(lo,(b-minimum).max(lo)),b),
        Handle::Right=>(a,(b+delta).clamp(a+minimum,hi.max(a+minimum))),
    };
    if let Some((edge, (min, max)))=trim {
        if edge==Edge::Left {bounds.0=(a+delta).clamp(min,max.max(min));}
        else {bounds.1=(b+delta).clamp(min,max.max(min));}
    }
    Drag { start: bounds.0, end: bounds.1, snapped }
}
