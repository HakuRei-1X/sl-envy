use crate::model::Lyric;
use std::collections::BTreeSet;

#[derive(Default)]
pub struct Selection {
    indices: BTreeSet<usize>,
    pub active: Option<usize>,
    anchor: Option<usize>,
}

impl Selection {
    pub fn contains(&self, i: usize) -> bool { self.indices.contains(&i) }
    pub fn len(&self) -> usize { self.indices.len() }
    pub fn clear(&mut self) { *self = Self::default(); }
    pub fn single(&mut self, i: usize) { self.pick(i, false, false); }

    pub fn pick(&mut self, i: usize, toggle: bool, range: bool) {
        if !toggle { self.indices.clear(); }
        if range {
            let anchor = *self.anchor.get_or_insert(i);
            self.indices.extend(anchor.min(i)..=anchor.max(i));
        } else {
            self.anchor = Some(i);
            if !toggle || !self.indices.remove(&i) { self.indices.insert(i); }
        }
        self.active = if self.contains(i) { Some(i) } else { self.indices.last().copied() };
    }

    pub fn all(&mut self, visible: impl IntoIterator<Item = usize>) {
        self.indices = visible.into_iter().collect();
        self.active = self.active.filter(|i| self.indices.contains(i)).or(self.indices.first().copied());
        self.anchor = self.active;
    }

    pub fn retain(&mut self, visible: impl Fn(usize) -> bool) {
        self.indices.retain(|&i| visible(i));
        self.active = self.active.filter(|&i| visible(i)).or(self.indices.first().copied());
        self.anchor = self.anchor.filter(|&i| visible(i)).or(self.active);
    }

    pub fn delete(&mut self, lines: &mut Vec<Lyric>) {
        let mut index = 0;
        lines.retain(|_| { let keep = !self.contains(index); index += 1; keep });
        self.clear();
    }

    pub fn merge(&mut self, lines: &mut Vec<Lyric>) {
        if self.len() < 2 { return; }
        let first = *self.indices.first().unwrap();
        let selected: Vec<_> = self.indices.iter().map(|&i| &lines[i]).collect();
        let start = selected.iter().map(|l| l.start).fold(f64::INFINITY, f64::min);
        let mut keyframes = Vec::new();
        for line in &selected {
            keyframes.extend(line.keyframes.iter().cloned().map(|mut keyframe| {
                keyframe.time += line.start - start;
                keyframe
            }));
        }
        keyframes.sort_by(|a, b| a.time.total_cmp(&b.time));
        let merged = Lyric {
            start,
            end: selected.iter().map(|l| l.end).fold(f64::NEG_INFINITY, f64::max),
            text: selected.iter().map(|l| l.text.trim()).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" "),
            confidence: selected.iter().filter_map(|l| l.confidence).min(), reviewed: false,
            color: lines[first].color.clone(),
            look: lines[first].look,
            look_overrides: lines[first].look_overrides.clone(),
            keyframes,
        };
        self.delete(lines);
        lines.insert(first, merged);
        self.single(first);
    }

    pub fn clamped_shift(&self, lines: &[Lyric], seconds: f64) -> f64 {
        let earliest = self.indices.iter().map(|&i| lines[i].start).fold(f64::INFINITY, f64::min);
        seconds.max(-earliest)
    }

    pub fn shift(&mut self, lines: &mut Vec<Lyric>, seconds: f64) -> bool {
        let delta = self.clamped_shift(lines, seconds);
        if self.indices.is_empty() || delta.abs() < 1e-9 { return false; }
        for &i in &self.indices {
            lines[i].start += delta;
            lines[i].end += delta;
        }
        // Keep selection and its range anchor attached to the same cues after they cross.
        let mut ordered: Vec<_> = lines.drain(..).enumerate().collect();
        ordered.sort_by(|a,b| a.1.start.total_cmp(&b.1.start));
        let mut remap = vec![0; ordered.len()];
        for (i,(old,line)) in ordered.into_iter().enumerate() { remap[old]=i; lines.push(line); }
        self.indices = self.indices.iter().map(|&i| remap[i]).collect();
        self.active = self.active.map(|i| remap[i]);
        self.anchor = self.anchor.map(|i| remap[i]);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn cue(t: f64, text: &str) -> Lyric {
        Lyric {start:t,end:t+0.8,text:text.into(),confidence:None, reviewed: false,color:None,look:None,look_overrides:Default::default(),keyframes:vec![]}
    }

    #[test]
    fn selecting_visible_lyrics_cannot_delete_hidden_rows() {
        let mut lines = vec![cue(0.0, "Low"), cue(1.0, "Hidden"), cue(2.0, "Also low")];
        let mut selection = Selection::default();
        selection.all([0, 2]);
        selection.delete(&mut lines);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].text, "Hidden");
    }

    #[test]
    fn merging_lyrics_preserves_absolute_keyframe_times() {
        let mut lines = vec![cue(1.0, "First"), cue(3.0, "Second")];
        for line in &mut lines {
            line.keyframes.push(crate::model::LyricKeyframe { time: 0.25, ..Default::default() });
        }
        let mut selection = Selection::default();
        selection.all(0..2);
        selection.merge(&mut lines);
        assert_eq!(lines[0].keyframes.iter().map(|key| lines[0].start + key.time).collect::<Vec<_>>(),
            [1.25, 3.25]);
    }

    #[test]
    fn modifier_selection_preserves_anchor_and_toggles_members() {
        let mut s=Selection::default();
        s.single(3);s.pick(1,false,true);s.pick(6,true,false);s.pick(4,true,true);
        assert_eq!(s.indices,BTreeSet::from([1,2,3,4,5,6]));
        s.pick(6,true,false);assert!(!s.contains(6));
        s.single(2);assert_eq!(s.indices,BTreeSet::from([2]));
    }

    #[test]
    fn saved_lyric_lock_protects_trims_and_ripple_gap_closure() {
        let mut p=crate::model::Project::default();
        p.lyrics.push(cue(2.0,"Stay here"));
        p.lock_lyrics=true;
        let mut p:crate::model::Project=serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap();
        crate::bar_edit::Item::Lyric(0).assign(&mut p,0.3,1.1);
        p.close_gaps(&[(0.0,1.0)],true);
        assert_eq!(p.lyrics[0].start,2.0);
        p.lock_lyrics=false;
        p.close_gaps(&[(0.0,1.0)],true);
        assert_eq!(p.lyrics[0].start,1.0);
    }

    #[test]
    fn group_move_clamps_and_remaps_before_merge_and_delete() {
        let mut l=vec![cue(0.2,"First"),cue(0.25,"Keep"),cue(2.0,"Third")];
        l[0].confidence=Some(89);l[0].color=Some("#ee1111".into());l[2].confidence=Some(52);
        let mut s=Selection::default();s.single(0);s.pick(2,true,false);
        assert!(s.shift(&mut l,1.0));assert_eq!(l[0].text,"Keep");
        assert!(s.shift(&mut l,-50.0));assert_eq!(l[0].start,0.0);
        assert!((l[2].start-1.8).abs()<1e-9);
        s.merge(&mut l);assert_eq!(l[0].text,"First Third");assert_eq!(l[0].confidence,Some(52));
        assert_eq!(l[0].color.as_deref(),Some("#ee1111"));assert_eq!(s.active,Some(0));
        s.delete(&mut l);assert_eq!(l.len(),1);assert_eq!(l[0].text,"Keep");
    }
}
