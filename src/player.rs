//! Native preview of the SAME finished pixels used by MP4 export.
//! FFmpeg uses the shared render graph, then converts and downscales the
//! master frames for display. Eligible seeks skip rendering discarded frames.
use crate::{media::background_ffmpeg, model::Project, render};
use std::{io::{Read,Seek,SeekFrom}, process::{Child, Stdio}, sync::{atomic::{AtomicU64,Ordering},
    mpsc::{self,Receiver}, Arc,Mutex}, thread, time::{Duration,Instant}};

/// Highest frame rate the live preview renders and displays.
const PREVIEW_MAX_FPS: f64 = 60.0;

pub struct VideoFrame {
    pub rgb: Vec<u8>,
    pub width: usize,
    pub height: usize,
}

pub struct VideoPlayer {
    frame: Arc<Mutex<Option<VideoFrame>>>,
    generation: Arc<AtomicU64>,
    active: Arc<Mutex<Option<(u64, Child)>>>,
    error_tx: mpsc::Sender<(u64,String)>,
    error_rx: Receiver<(u64,String)>,
}

impl VideoPlayer {
    pub fn new() -> Self {
        let (error_tx,error_rx)=mpsc::channel();
        Self { frame: Arc::new(Mutex::new(None)),error_tx,error_rx, generation: Arc::new(AtomicU64::new(0)),
            active: Arc::new(Mutex::new(None)) }
    }

    pub fn stop(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        let active = self.active.lock().unwrap().take();
        if let Some((_, mut child)) = active {
            let _ = child.kill();
            thread::spawn(move || { let _ = child.wait(); });
        }
        // A previous static frame must not trigger a newly requested playback.
        *self.frame.lock().unwrap() = None;
    }

    pub fn request(&self, ctx: eframe::egui::Context, project: Project,
                   at: f64, playing: bool, lite: bool) {
        self.stop();
        let id = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let generation = self.generation.clone();
        let frame = self.frame.clone();
        let errors=self.error_tx.clone();
        let active = self.active.clone();
        let (w, h): (usize, usize) = if lite { (640, 360) } else { (960, 540) };
        thread::spawn(move || {
            let report=|message:String| {
                if generation.load(Ordering::SeqCst)==id {
                    let _=errors.send((id,message));
                    ctx.request_repaint();
                }
            };
            let prepared = if playing {
                render::prepare_playback(&project, w as u32, h as u32, at, PREVIEW_MAX_FPS)
            } else {
                render::prepare_preview(&project, w as u32, h as u32, at)
            };
            let job = match prepared {
                Ok(job) => job,
                Err(error) => { report(error); return; }
            };
            let mut log=match tempfile::tempfile(){Ok(f)=>f, Err(e)=>{report(e.to_string());return;}};
            let stderr=match log.try_clone(){Ok(f)=>f,Err(e)=>{report(e.to_string());return;}};
            let mut cmd = background_ffmpeg();
            cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
            render::add_inputs(&mut cmd, &project);
            cmd.arg(crate::media::graph_file_option()).arg(&job.script)
                .args(["-map", "[vout]", "-an"]);
            // Output seeking uses the completed timeline, including prior clips,
            // so lyric timestamps and blur history match the actual export.
            cmd.arg("-ss").arg(format!("{:.6}", at.max(0.0)));
            if !playing { cmd.args(["-frames:v", "1"]); }
            if crate::media::graph_file_option()=="-/filter_complex" {cmd.args(["-fps_mode","passthrough"]);}
            else {cmd.args(["-vsync","0"]);}
            cmd.args(["-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
                .stdout(Stdio::piped()).stderr(stderr);
            if generation.load(Ordering::SeqCst) != id { return; }
            let mut child=match cmd.spawn(){Ok(child)=>child,Err(e)=>{report(format!("Could not start FFmpeg: {e}"));return;}};
            let Some(mut stdout) = child.stdout.take() else {
                let _ = child.kill(); let _ = child.wait(); return;
            };
            {
                let mut guard = active.lock().unwrap();
                if generation.load(Ordering::SeqCst) != id {
                    drop(guard);
                    let _ = child.kill(); let _ = child.wait(); return;
                }
                *guard = Some((id, child));
            }
            let interval = Duration::from_secs_f64(1.0 / project.fps.min(PREVIEW_MAX_FPS));
            // Start pacing at the first decoded frame, not when FFmpeg starts.
            // Building effects on a large project can take noticeable time.
            let mut started: Option<Instant> = None;
            let mut frame_index = 0u64;
            let mut pixels = vec![0u8; w * h * 3];
            loop {
                if generation.load(Ordering::SeqCst) != id { break; }
                if stdout.read_exact(&mut pixels).is_err() { break; }
                if generation.load(Ordering::SeqCst) != id { break; }
                let began = *started.get_or_insert_with(Instant::now);
                let deadline = began + interval.mul_f64(frame_index as f64);
                frame_index += 1;
                if playing && deadline > Instant::now() {
                    thread::sleep(deadline - Instant::now());
                }
                {
                    let mut latest = frame.lock().unwrap();
                    if generation.load(Ordering::SeqCst) != id { break; }
                    *latest = Some(VideoFrame { rgb: pixels.clone(), width: w, height: h });
                }
                ctx.request_repaint();
                if !playing { break; }
            }
            let finished = {
                let mut guard = active.lock().unwrap();
                if guard.as_ref().is_some_and(|(token, _)| *token == id) {
                    guard.take()
                } else {
                    None
                }
            };
            if let Some((_, mut child)) = finished {
                drop(stdout);
                let status = child.wait();
                if frame_index == 0 || status.as_ref().is_ok_and(|s| !s.success()) {
                    let mut detail = String::new();
                    let _ = log.seek(SeekFrom::Start(0));
                    let _ = log.take(2048).read_to_string(&mut detail);
                    report(if detail.trim().is_empty() {"FFmpeg did not return a complete preview.".into()} else {detail.trim().into()});
                }
            }
        });
    }

    pub fn error(&self)->Option<String>{
        self.error_rx.try_iter().filter(|(id,_)|*id==self.generation.load(Ordering::SeqCst)).map(|(_,e)|e).last()
    }

    pub fn latest(&self) -> Option<VideoFrame> {
        self.frame.lock().unwrap().take()
    }
}

impl Drop for VideoPlayer {
    fn drop(&mut self) { self.stop(); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires FFmpeg with libx264 and libass"]
    fn preview_seek_preserves_caption_timing_and_shutter_history() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("seek.mp4");
        let made = background_ffmpeg().args([
            "-v", "error", "-f", "lavfi", "-i", "testsrc2=s=160x90:r=30000/1001",
            "-vf", r"select=not(eq(mod(n\,5)\,1))", "-fps_mode", "vfr",
            "-t", "8", "-c:v", "libx264", "-preset", "ultrafast",
        ]).arg(&source).output().unwrap();
        assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
        let mut project: Project = serde_json::from_value(serde_json::json!({
            "fps": 29.97, "export_width": 320, "export_height": 180,
            "motion_blur": true, "motion_samples": 12,
            "style": {"animation": "rise", "size": 26},
            "lyrics": [{"start": 8.95, "end": 9.9, "text": "Timestamp"}]
        })).unwrap();
        let mut clip = crate::media::probe(&source).unwrap();
        clip.source_start = 0.073;
        clip.speed = 0.8;
        project.clips.push(clip);

        let at = 9.31;
        let target = render::RenderTarget::Preview { width: 160, height: 90 };
        let full = render::prepare(&project, target, false).unwrap();
        let skipped = render::prepare_preview(&project, 160, 90, at).unwrap();
        let graph = std::fs::read_to_string(&skipped.script).unwrap();
        assert!(graph.contains("fps=29.970000,trim=start="));
        let frames = |job: render::RenderJob| {
            let out = background_ffmpeg().args(["-v", "error", "-i"]).arg(&source)
                .arg(crate::media::graph_file_option()).arg(&job.script)
                .args(["-map", "[vout]", "-an", "-ss", "9.310000", "-fps_mode", "passthrough",
                    "-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
                .output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            out.stdout
        };
        let expected = frames(full);
        assert!(expected.len() >= 160 * 90 * 3);
        assert!(frames(skipped) == expected, "preview seek changed the rendered frames");

        project.video_effects.grain = 30.0;
        let stateful = render::prepare_preview(&project, 160, 90, at).unwrap();
        let graph = std::fs::read_to_string(&stateful.script).unwrap();
        assert!(!graph.contains("fps=29.970000,trim=start="));
    }
}
