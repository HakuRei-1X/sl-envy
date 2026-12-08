//! Small source thumbnails, sampled off the UI thread and shared by split clips.
use crate::{media,model::Clip};
use eframe::egui::{self, Color32, ColorImage, TextureHandle};
use std::{collections::HashMap, path::{Path,PathBuf}, process::Stdio, sync::mpsc};

const FRAMES: usize=12;
const WIDTH: usize=128;
const HEIGHT: usize=72;

struct Strip { texture:TextureHandle, duration:f64, colors:[Color32; FRAMES] }

fn frame_colors(image: &ColorImage) -> [Color32; FRAMES] {
    std::array::from_fn(|frame| {
        let mut sums = [0u32; 3];
        let mut count = 0;
        for y in (2..HEIGHT).step_by(4) {
            for x in (2..WIDTH).step_by(4) {
                let [r, g, b, _] = image[(frame * WIDTH + x, y)].to_array();
                if r.max(g).max(b) < 16 { continue; }
                for (sum, channel) in sums.iter_mut().zip([r,g,b]) { *sum += channel as u32; }
                count += 1;
            }
        }
        let [r,g,b] = sums.map(|sum| (sum / count.max(1)) as u8);
        Color32::from_rgb(r,g,b)
    })
}
type Sample=(PathBuf, Option<(ColorImage,f64)>);

#[derive(Default)]
pub struct Filmstrips {
    cache:HashMap<PathBuf,Option<Strip>>,
    pending:Option<mpsc::Receiver<Sample>>,
}

fn sample(path:&Path)->Option<(ColorImage,f64)> {
    let duration=media::probe(path).ok()?.source_end;
    let mut atlas=vec![0;WIDTH*FRAMES*HEIGHT*3];
    let mut last=None;
    for i in 0..FRAMES {
        let at=(duration*(i as f64+0.5)/FRAMES as f64).min((duration-0.1).max(0.0));
        let result=media::background_ffmpeg().args(["-v","error","-nostdin","-threads","1","-ss"])
            .arg(format!("{at:.6}")).arg("-i").arg(path)
            .args(["-map","0:v:0","-an","-sn","-dn","-frames:v","1","-filter_threads","1","-vf",
                "scale=128:72:force_original_aspect_ratio=decrease,pad=128:72:(ow-iw)/2:(oh-ih)/2",
                "-pix_fmt","rgb24","-threads","1","-f","rawvideo","-"]).stderr(Stdio::null()).output().ok()?;
        if result.status.success() && result.stdout.len()==WIDTH*HEIGHT*3 {last=Some(result.stdout);}
        if let Some(pixels)=&last {
            for (y,row) in pixels.chunks_exact(WIDTH*3).enumerate(){
                let offset=(y*FRAMES+i)*WIDTH*3;
                atlas[offset..offset+row.len()].copy_from_slice(row);
            }
        }
    }
    last.map(|_|(ColorImage::from_rgb([WIDTH*FRAMES,HEIGHT],&atlas),duration))
}

impl Filmstrips {
    pub fn update(&mut self,ctx:&egui::Context,clips:&[Clip]) {
        if let Some(rx)=&self.pending {
            match rx.try_recv(){
                Ok((path,result))=>{
                    let strip=result.map(|(image,duration)|Strip{colors:frame_colors(&image),texture:ctx.load_texture("video filmstrip",image,egui::TextureOptions::LINEAR),duration});
                    self.cache.insert(path,strip);
                    self.pending=None;
                }
                Err(mpsc::TryRecvError::Empty)=>return,
                Err(mpsc::TryRecvError::Disconnected)=>self.pending=None,
            }
        }
        self.cache.retain(|path,_|clips.iter().any(|clip|&clip.path==path));
        if let Some(clip)=clips.iter().find(|clip|!self.cache.contains_key(&clip.path)){
            let path=clip.path.clone();
            let (tx,rx)=mpsc::channel();
            self.pending=Some(rx);
            let ctx=ctx.clone();
            std::thread::spawn(move||{
                let result=sample(&path);
                let _=tx.send((path,result));
                ctx.request_repaint();
            });
        }
    }
    pub fn duration(&self,path:&Path)->Option<f64> {
        self.cache.get(path)?.as_ref().map(|s|s.duration)
    }
    pub fn color_at(&self, clip: &Clip, source_time: f64) -> Color32 {
        let Some(Some(strip)) = self.cache.get(&clip.path) else { return Color32::from_gray(170) };
        let pos = (source_time / strip.duration * FRAMES as f64 - 0.5).clamp(0.0, (FRAMES-1) as f64);
        strip.colors[pos as usize].lerp_to_gamma(strip.colors[pos.ceil() as usize], pos.fract() as f32)
    }
    pub fn paint(&self,p:&egui::Painter,clip:&Clip,bar:egui::Rect,brightness:u8) {
        let Some(Some(strip))=self.cache.get(&clip.path) else{return};
        let count=(bar.width()/90.0).round().clamp(1.0,20.0) as usize;
        let width=bar.width()/count as f32;
        for i in 0..count{
            let t=clip.source_start+clip.source_duration()*(i as f64+0.5)/count as f64;
            let index=(t/strip.duration*FRAMES as f64).floor().clamp(0.0,(FRAMES-1) as f64) as usize;
            let uv=egui::Rect::from_min_max(egui::pos2(index as f32/FRAMES as f32,0.0),egui::pos2((index+1) as f32/FRAMES as f32,1.0));
            let tile=egui::Rect::from_min_size(bar.min+egui::vec2(width*i as f32,0.0),egui::vec2(width,bar.height()));
            p.image(strip.texture.id(),tile,uv,Color32::from_gray(brightness));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn colors_follow_each_frame_and_ignore_letterbox_bars() {
        let mut image = ColorImage::filled([WIDTH*FRAMES, HEIGHT],Color32::BLACK);
        for y in 20..52 {
            for x in 0..WIDTH*2 { image[(x,y)] = if x < WIDTH { Color32::RED } else { Color32::BLUE }; }
        }
        let colors = frame_colors(&image);
        assert_eq!(&colors[..3], &[Color32::RED, Color32::BLUE, Color32::BLACK]);
    }

    #[test]
    #[ignore="requires FFmpeg"]
    fn strip_spans_source_and_preserves_letterboxing(){
        let dir=tempfile::tempdir().unwrap();let path=dir.path().join("portrait.mkv");
        assert!(media::background_ffmpeg().args(["-v","error","-f","lavfi","-i","testsrc2=s=64x128:d=2:r=15","-c:v","ffv1"]).arg(&path).status().unwrap().success());
        let (atlas,duration)=sample(&path).unwrap();
        assert_eq!(duration,2.0);
        assert_eq!(atlas.size,[WIDTH*FRAMES,HEIGHT]);
        assert_eq!(atlas[(0,36)],Color32::BLACK);
        assert!((0..WIDTH).any(|x|(0..HEIGHT).any(|y|atlas[(x,y)]!=atlas[(x+WIDTH*(FRAMES-1),y)])));
    }
}
