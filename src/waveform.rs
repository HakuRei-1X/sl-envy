use crate::model::Project;
use eframe::egui::{self,Color32};
use std::{collections::HashMap,path::{Path,PathBuf},sync::mpsc};
use sl_envy_engine::waveform::{decode,Wave};

#[derive(Default)]
pub struct Waveforms {
    cache:HashMap<PathBuf,Option<Wave>>,
    pending:Option<mpsc::Receiver<(PathBuf,Option<Wave>)>>,
}

impl Waveforms {
    pub fn duration(&self, path: &Path) -> Option<f64> {
        self.cache.get(path)?.as_ref().map(|wave| wave.duration)
    }

    pub fn update(&mut self,ctx:&egui::Context,project:&Project){
        if let Some(rx)=&self.pending{
            match rx.try_recv(){
                Ok((path,wave))=>{self.cache.insert(path,wave);self.pending=None;}
                Err(mpsc::TryRecvError::Empty)=>return,
                Err(mpsc::TryRecvError::Disconnected)=>self.pending=None,
            }
        }
        let sources=||project.clips.iter().filter(|c|c.has_audio).map(|c|&c.path)
            .chain(project.audio_tracks.iter().map(|c|&c.path)).chain(project.song.iter());
        self.cache.retain(|path,_|sources().any(|p|p==path));
        if let Some(p)=sources().find(|p|!self.cache.contains_key(*p)){
            let path=p.clone();let ctx=ctx.clone();
            let (tx,rx)=mpsc::channel();self.pending=Some(rx);
            std::thread::spawn(move||{let wave=decode(&path);let _=tx.send((path,wave));ctx.request_repaint();});
        }
    }
    pub fn paint(&self,p:&egui::Painter,path:&Path,bar:egui::Rect,start:f64,end:f64,played:f64){
        let Some(Some(wave))=self.cache.get(path) else{return;};
        let visible=bar.intersect(p.clip_rect());
        if !visible.is_positive() || bar.width()<1.0 || end<=start{return;}
        let peak_at=|x:f32| ((start+(end-start)*((x-bar.left())/bar.width()) as f64).max(0.0)*wave.pps).floor() as usize;
        for col in visible.left().floor() as i32..visible.right().ceil() as i32 {
            let x=col as f32+0.5;
            let first=peak_at(x-0.5);
            let last=peak_at(x+0.5).max(first+1).min(wave.peaks.len());
            let Some(peaks)=wave.peaks.get(first..last) else{continue};
            let level=*peaks.iter().max().unwrap_or(&0) as f32*0.01;
            let height=(level.sqrt()*bar.height()*0.48).max(0.5);
            let bright=x<=bar.left()+bar.width()*played as f32;
            let color=if bright{Color32::from_rgba_unmultiplied(240,240,240,225)}else{Color32::from_rgba_unmultiplied(160,160,160,145)};
            p.vline(x,bar.center().y-height..=bar.center().y+height,(1.0,color));
        }
    }
}

