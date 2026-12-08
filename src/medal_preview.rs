//! Decode library cards independently of the timeline and its audio device.
use crate::media::background_ffmpeg;
use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use std::{
    collections::HashMap, io::Read, path::{Path, PathBuf},
    process::{Command, Stdio}, sync::mpsc, thread, time::{Duration, Instant},
};

const WIDTH: usize = 256;
const HEIGHT: usize = 144;
const FRAME_BYTES: usize = WIDTH * HEIGHT * 3;
const RATE: u64 = 12;
const SCALE: &str = "scale=256:144:force_original_aspect_ratio=decrease,pad=256:144:(ow-iw)/2:(oh-ih)/2,setsar=1";

fn decoder(path: &Path, motion: bool) -> Command {
    let mut cmd = background_ffmpeg();
    cmd.args(["-v","error","-nostdin","-threads","2"]);
    if motion { cmd.args(["-stream_loop","-1"]); }
    cmd.arg("-i").arg(path).args(["-map","0:v:0","-an","-sn","-dn","-filter_threads","1"]);
    if motion {
        cmd.arg("-vf").arg(format!("fps={RATE},{SCALE}"));
    } else {
        cmd.args(["-vf", SCALE, "-frames:v", "1"]);
    }
    cmd.args(["-pix_fmt","rgb24","-threads","1","-f","rawvideo","pipe:1"])
        .stdout(Stdio::piped()).stderr(Stdio::null());
    cmd
}

fn poster(path: &Path) -> Option<ColorImage> {
    let out = decoder(path,false).output().ok()?;
    (out.status.success() && out.stdout.len()==FRAME_BYTES)
        .then(||ColorImage::from_rgb([WIDTH,HEIGHT], &out.stdout))
}

struct Motion {
    path: PathBuf,
    frames: mpsc::Receiver<ColorImage>,
    texture: Option<TextureHandle>,
    _cancel: mpsc::Sender<()>,
}

impl Motion {
    fn start(ctx: &egui::Context, path: &Path) -> Self {
        let (tx, frames) = mpsc::sync_channel(1);
        let (cancel, stop) = mpsc::channel();
        let input = path.to_owned();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let Ok(mut child) = decoder(&input, true).spawn() else { return };
            let mut pixels = vec![0; FRAME_BYTES];
            let mut stdout = child.stdout.take().expect("piped video");
            let mut next = Instant::now();
            while stdout.read_exact(&mut pixels).is_ok() {
                if stop.try_recv() == Err(mpsc::TryRecvError::Disconnected) { break; }
                let image = ColorImage::from_rgb([WIDTH, HEIGHT], &pixels);
                if tx.send(image).is_err() { break; }
                ctx.request_repaint();
                next = (next + Duration::from_secs_f64(1.0/RATE as f64)).max(Instant::now());
                if stop.recv_timeout(next.saturating_duration_since(Instant::now())) != Err(mpsc::RecvTimeoutError::Timeout) { break; }
            }
            drop(stdout);
            let _ = child.kill();
            let _ = child.wait();
            ctx.request_repaint();
        });
        Self { path:path.to_owned(), frames, texture:None, _cancel:cancel }
    }
}

type PosterResult = (PathBuf, Option<ColorImage>);

#[derive(Default)]
pub struct Cards {
    posters: HashMap<PathBuf, Option<TextureHandle>>,
    pending: Option<mpsc::Receiver<PosterResult>>,
    hover: Option<(PathBuf,Instant)>,
    motion: Option<Motion>,
}

impl Cards {
    pub fn poll(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok((path, image)) => {
                    self.posters.insert(path, image.map(|i|ctx.load_texture("Medal thumbnail",i,TextureOptions::LINEAR)));
                    self.pending = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => self.pending = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some(motion) = &mut self.motion {
            if let Ok(image) = motion.frames.try_recv() {
                match &mut motion.texture {
                    Some(tex) => tex.set(image,TextureOptions::LINEAR),
                    None => motion.texture = Some(ctx.load_texture("Medal playback",image,TextureOptions::LINEAR)),
                }
            }
        }
    }

    pub fn image(&mut self, ctx: &egui::Context, path: &Path, allow_decode: bool) -> Option<egui::TextureId> {
        if let Some(motion) = self.motion.as_ref().filter(|m|m.path==path) {
            if let Some(tex) = &motion.texture { return Some(tex.id()); }
        }
        if let Some(poster) = self.posters.get(path) { return poster.as_ref().map(TextureHandle::id); }
        if allow_decode && self.pending.is_none() {
            let (tx,rx) = mpsc::channel();
            let path = path.to_owned();
            let ctx = ctx.clone();
            self.pending = Some(rx);
            thread::spawn(move || {
                let image = poster(&path);
                let _ = tx.send((path,image));
                ctx.request_repaint();
            });
        }
        None
    }

    #[cfg(test)]
    pub fn motion_active(&self) -> bool { self.motion.is_some() }

    pub fn stop_motion(&mut self) {
        self.hover = None;
        self.motion = None;
    }

    pub fn finish(&mut self, ctx: &egui::Context, visible: &[PathBuf], hovered: Option<PathBuf>) {
        if self.posters.len() > 100 {
            self.posters.retain(|p,_|visible.contains(p));
        }
        if self.hover.as_ref().map(|(p,_)|p) != hovered.as_ref() {
            self.motion = None;
            self.hover = hovered.map(|p|(p,Instant::now()));
        }
        if let Some((path,started)) = &self.hover {
            if self.motion.is_none() {
                let delay = Duration::from_millis(160).saturating_sub(started.elapsed());
                if delay.is_zero() {self.motion=Some(Motion::start(ctx,path));}
                else {ctx.request_repaint_after(delay);}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore="uses FFmpeg"]
    fn native_card_displays_poster_and_moving_frames() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let sample = match std::env::var_os("SL_ENVY_PLAYBACK_SAMPLE") {
            Some(p) => PathBuf::from(p),
            None => {
                let path=dir.path().join("moving.mkv");
                assert!(background_ffmpeg().args(["-v","error","-f","lavfi","-i","testsrc2=s=160x90:r=24:d=2","-c:v","ffv1"]).arg(&path).status()?.success());
                path
            }
        };
        assert_eq!(poster(&sample).unwrap().size,[WIDTH,HEIGHT]);
        let motion=Motion::start(&egui::Context::default(),&sample);
        let first=motion.frames.recv_timeout(Duration::from_secs(10)).unwrap();
        let mut changed=false;
        for _ in 0..30 {
            if first.pixels!=motion.frames.recv_timeout(Duration::from_secs(5)).unwrap().pixels {changed=true;break}
        }
        assert!(changed);
        Ok(())
    }
}
