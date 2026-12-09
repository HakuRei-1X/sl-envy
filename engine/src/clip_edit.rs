use crate::model::Project;

#[derive(Clone,Copy,PartialEq)]
pub enum Edge { Left, Right }

impl Project {
    pub fn split_near_beat(&mut self, playhead: f64, beat: Option<f64>) -> Option<f64> {
        if let Some(time) = beat {
            let active = self.clip_at(playhead).map(|(i, _)| i);
            if active.is_some() && active == self.clip_at(time).map(|(i, _)| i) && self.split_at(time) {
                return Some(time);
            }
        }
        self.split_at(playhead).then_some(playhead)
    }

    fn neighbor(&self,index:usize,edge:Edge)->Option<(usize,f64)> {
        let starts:Vec<_>=self.clip_starts().collect();
        let at=starts[index];
        self.clips.iter().enumerate().filter(|(i,c)|*i!=index && c.track==self.clips[index].track)
            .filter(|(i,_)|match edge {Edge::Left=>starts[*i]<at,Edge::Right=>starts[*i]>at})
            .map(|(i,_)|(i,starts[i])).min_by(|a,b|(a.1-at).abs().total_cmp(&(b.1-at).abs()))
    }
    fn shared_edge(&self,left:usize,right:usize,at:f64,next:f64)->bool {
        let (l,r)=(&self.clips[left],&self.clips[right]);
        l.path==r.path && (l.source_end-r.source_start).abs()<0.002 &&
            (at+l.duration()-next).abs()<0.002 && (l.effective_speed()-r.effective_speed()).abs()<1e-9
    }
    pub fn trim_limits(&self,index:usize,at:f64,edge:Edge,media_end:f64)->(f64,f64) {
        let c=&self.clips[index];let speed=c.effective_speed();
        let end=at+c.duration();
        let minimum=0.1_f64.min(c.duration());
        let neighbor=self.neighbor(index,edge);
        match edge {
            Edge::Left=>{
                let floor=match neighbor {
                    Some((i,t)) if self.shared_edge(i,index,t,at)=>t+0.1_f64.min(self.clips[i].duration()),
                    Some(_)=>0.0,
                    None=>0.0,
                };
                (floor.max(at-c.source_start/speed).min(at),end-minimum)
            }
            Edge::Right=>{
                let ceiling=match neighbor {
                    Some((i,t)) if self.shared_edge(index,i,at,t)=>t+self.clips[i].duration()-0.1_f64.min(self.clips[i].duration()),
                    Some(_)=>f64::INFINITY,None=>f64::INFINITY,
                };
                (at+minimum,ceiling.min(end+(media_end-c.source_end).max(0.0)/speed).max(end))
            }
        }
    }
    pub fn edit_clip(&mut self,index:usize,start:f64,end:f64) {
        let starts:Vec<_>=self.clip_starts().collect();
        let at=starts[index];let old_end=at+self.clips[index].duration();
        let left=start-at;let right=end-old_end;
        let speed=self.clips[index].effective_speed();
        for (clip,t) in self.clips.iter_mut().zip(starts){clip.timeline_start=Some(t);}
        if (left-right).abs()>1e-8 {
            if left.abs()>1e-8 {
                if let Some((i,t))=self.neighbor(index,Edge::Left) {
                    if self.shared_edge(i,index,t,at){self.clips[i].source_end+=left*speed;}
                }
                self.clips[index].source_start=(self.clips[index].source_start+left*speed).max(0.0);
            } else {
                if let Some((i,t))=self.neighbor(index,Edge::Right) {
                    if self.shared_edge(index,i,at,t){self.clips[i].source_start+=right*speed;self.clips[i].timeline_start=Some(end);}
                }
                self.clips[index].source_end+=right*speed;
            }
        }
        self.clips[index].timeline_start=Some(start);
    }
    pub fn join_next_clip(&mut self,index:usize)->bool {
        let Some((next,next_at))=self.neighbor(index,Edge::Right) else{return false;};
        let at=self.clip_starts().nth(index).unwrap();
        if !self.shared_edge(index,next,at,next_at) || self.clips[index].muted!=self.clips[next].muted {return false;}
        let starts:Vec<_>=self.clip_starts().collect();
        for (clip,t) in self.clips.iter_mut().zip(starts){clip.timeline_start=Some(t);}
        self.clips[index].source_end=self.clips[next].source_end;
        self.clips[index].fade_out=self.clips[next].fade_out;
        self.clips.remove(next);
        true
    }
    pub fn video_gaps(&self)->Vec<(f64,f64)> {
        let mut spans:Vec<_>=self.clips.iter().zip(self.clip_starts()).map(|(c,t)|(t,t+c.duration())).collect();
        spans.sort_by(|a,b|a.0.total_cmp(&b.0));
        let mut tail=0.0_f64;
        let mut gaps=Vec::new();
        for (a,b) in spans {
            if a-tail>0.02 {gaps.push((tail,a));}
            tail=tail.max(b);
        }
        gaps
    }
    pub fn close_gaps(&mut self,gaps:&[(f64,f64)],include_layers:bool) {
        if gaps.is_empty(){return;}
        let shift=|t:f64|gaps.iter().take_while(|(_,end)|t>=end-1e-6).map(|(start,end)|end-start).sum::<f64>();
        let starts:Vec<_>=self.clip_starts().collect();
        for (clip,t) in self.clips.iter_mut().zip(starts){clip.timeline_start=Some((t-shift(t)).max(0.0));}
        if include_layers {
            for track in &mut self.audio_tracks {track.start-=shift(track.start);}
            if !self.lock_lyrics {
                for line in &mut self.lyrics {let d=shift(line.start);line.start-=d;line.end-=d;}
            }
            for image in &mut self.images {let d=shift(image.start);image.start-=d;image.end-=d;}
            for slow in &mut self.slows {let d=shift(slow.start);slow.start-=d;slow.end-=d;}
        }
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    fn project()->Project {
        serde_json::from_value(serde_json::json!({"clips":[
            {"name":"a","path":"a.mkv","fps":30,"width":64,"height":64,"has_audio":true,"source_start":2,"source_end":6,"speed":0.5,"timeline_start":1},
            {"name":"b","path":"b.mkv","fps":30,"width":64,"height":64,"has_audio":true,"source_start":0,"source_end":1,"timeline_start":12}
        ]})).unwrap()
    }
    #[test]
    fn trimmed_split_moves_shared_boundary_at_clip_speed(){
        let mut p=project(); assert!(p.split_at(5.0));
        assert_eq!(p.trim_limits(0,1.0,Edge::Right,6.0),(1.1,8.9));
        p.edit_clip(0,1.0,6.0);
        assert_eq!(p.clips[0].source_end,4.5);
        assert_eq!(p.clips[1].source_start,4.5);
        assert_eq!(p.clip_starts().collect::<Vec<_>>(),[1.0,6.0,12.0]);
        assert!(p.join_next_clip(0)); assert_eq!(p.clips[0].source_end,6.0);assert_eq!(p.clips[1].timeline_start,Some(12.0));
    }
    #[test]
    fn split_snaps_within_the_active_clip_and_falls_back_at_its_edges() {
        let mut p = project();
        assert_eq!(p.split_near_beat(4.93, Some(5.0)), Some(5.0));
        assert_eq!(p.clip_starts().nth(1), Some(5.0));

        let mut p = project();
        assert_eq!(p.split_near_beat(12.15, Some(12.04)), Some(12.15));
        assert_eq!(p.split_near_beat(11.99, Some(12.1)), None);
    }
    #[test]
    fn close_gaps_respects_overlapping_tracks(){
        let mut p=project(); assert!(p.split_at(5.0));
        p.clips[1].timeline_start=Some(4.0);p.clips[1].track=1;
        let gaps=p.video_gaps();assert_eq!(gaps,[(0.0,1.0),(8.0,12.0)]);
        p.close_gaps(&gaps,false);assert!(p.video_gaps().is_empty());
        assert_eq!(p.clip_starts().collect::<Vec<_>>(),[0.0,3.0,7.0]);
    }
}
