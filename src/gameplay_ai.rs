use crate::{media, model::{Clip, GameplayMatte}, NativeEditor};
use eframe::egui;
use std::{fs, io::{BufRead, BufReader, Read, Seek, SeekFrom}, path::{Path, PathBuf},
    process::{Child, Stdio}, sync::{Arc, atomic::{AtomicBool, AtomicUsize, Ordering}, mpsc},
    thread, time::Duration};

// Reap even on partial startup, cancellation or encoder failure.
struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); }
}

struct ResultFile {
    temp: tempfile::TempPath,
    matte: GameplayMatte,
}

pub(super) struct Job {
    clip_index: usize,
    uid: u64,
    path: PathBuf,
    range: [f64; 2],
    generation: u64,
    cancel: Arc<AtomicBool>,
    progress: Arc<AtomicUsize>,
    frames: usize,
    result: mpsc::Receiver<Result<ResultFile, String>>,
}

impl Drop for Job {
    fn drop(&mut self) { self.cancel.store(true, Ordering::Release); }
}

fn engine_dir() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    Ok(exe.with_file_name("foreground-ai"))
}

fn analyze(clip: &Clip, rate: f64, frames: usize, engine: &Path, character:bool,
           cancel: &AtomicBool, progress: Arc<AtomicUsize>) -> Result<ResultFile, String> {
    let io_error = |e: std::io::Error| e.to_string();
    let helper = engine.join("gameplay-matte.exe");
    let model = engine.join("clipseg.onnx");
    if !helper.is_file() || !model.is_file() || !engine.join("onnxruntime.dll").is_file() {
        return Err("Keep the foreground-ai folder from the Windows ZIP beside Sl-Envy.exe.".into());
    }
    let folder = clip.path.with_file_name("Sl-Envy Masks");
    fs::create_dir_all(&folder).map_err(|e| format!("Cannot save the AI mask beside the source clip: {e}"))?;
    let output = tempfile::Builder::new().prefix("gameplay-").suffix(".mkv").tempfile_in(folder)
        .map_err(io_error)?.into_temp_path();
    let mut errors = tempfile::tempfile().map_err(io_error)?;
    let error_pipe = || errors.try_clone().map(Stdio::from).map_err(io_error);
    let mut decode = Process(media::background_ffmpeg().args(["-nostdin","-loglevel","error","-ss"])
        .arg(format!("{:.9}",clip.source_start)).arg("-i").arg(&clip.path)
        .args(["-map","0:v:0","-an","-sn","-vf"])
        .arg(format!("trim=duration={:.9},setpts=PTS-STARTPTS,tpad=stop_mode=clone:stop_duration=1,fps={rate:.8}:start_time=0,scale=352:352:flags=bilinear",clip.source_duration()))
        .arg("-frames:v").arg(frames.to_string()).args(["-pix_fmt","rgb24","-f","rawvideo","pipe:1"])
        .stderr(error_pipe()?).stdout(Stdio::piped()).spawn().map_err(io_error)?);
    let mut inference = Process(media::background_command(helper).arg(model).args(character.then_some("character"))
        .stdin(Stdio::from(decode.0.stdout.take().unwrap())).stdout(Stdio::piped()).stderr(error_pipe()?)
        .spawn().map_err(io_error)?);
    let factor = 512.0 / f64::from(clip.width.max(clip.height).max(1));
    let raster = |v: u32| ((f64::from(v)*factor/2.0).round() as u32).max(1)*2;
    let mut encode = Process(media::background_ffmpeg().args(["-nostdin","-loglevel","error","-y","-f","rawvideo",
            "-pixel_format","gray","-video_size","352x352","-framerate"]).arg(format!("{rate:.8}"))
        .args(["-i","pipe:0","-vf"]).arg(format!("scale={}:{}:flags=bilinear,setsar=1",raster(clip.width),raster(clip.height)))
        .args(["-pix_fmt","gray","-c:v","ffv1","-g","1","-progress","pipe:1","-nostats"])
        .arg(&*output).stdin(Stdio::from(inference.0.stdout.take().unwrap())).stderr(error_pipe()?)
        .stdout(Stdio::piped()).spawn().map_err(io_error)?);
    let pipe = encode.0.stdout.take().unwrap();
    let counter = progress.clone();
    let reporter = thread::spawn(move || {
        for line in BufReader::new(pipe).lines().map_while(Result::ok) {
            if let Some(n) = line.strip_prefix("frame=").and_then(|s| s.trim().parse().ok()) {
                counter.store(n, Ordering::Release);
            }
        }
    });
    loop {
        if cancel.load(Ordering::Acquire) { return Err("AI analysis canceled.".into()); }
        let states = [decode.0.try_wait(), inference.0.try_wait(), encode.0.try_wait()];
        let mut finished = 0;
        for state in states {
            if let Some(status) = state.map_err(io_error)? {
                if !status.success() {
                    let mut message = String::new();
                    let _ = errors.seek(SeekFrom::Start(0));
                    let _ = (&mut errors).take(4096).read_to_string(&mut message);
                    return Err(format!("AI analysis failed. {}",message.trim()));
                }
                finished += 1;
            }
        }
        if finished == 3 { break; }
        thread::sleep(Duration::from_millis(60));
    }
    let _ = reporter.join();
    if progress.load(Ordering::Acquire) != frames { return Err("The source ended before the full mask was generated.".into()); }
    let matte = GameplayMatte { file_name: output.file_name().unwrap().to_string_lossy().into_owned(),
        source_start: clip.source_start, source_end: clip.source_end, fps: rate };
    Ok(ResultFile { temp: output, matte })
}

impl NativeEditor {
    pub(super) fn gameplay_controls(&mut self, ui: &mut egui::Ui, index: usize) -> bool {
        ui.label("AI foreground mask");
        ui.small("Detect a character anywhere in the picture or isolate first-person weapons and hands. Runs on this PC.");
        if let Some(job) = &self.gameplay_job {
            let fraction = job.progress.load(Ordering::Acquire) as f32 / job.frames as f32;
            ui.add(egui::ProgressBar::new(fraction).show_percentage());
            if ui.button("Cancel analysis").clicked() { job.cancel.store(true, Ordering::Release); }
        } else {
            ui.checkbox(&mut self.ai_full_rate,"Analyze every frame (up to 60 fps)");
            let character=ui.button("Detect moving character").clicked();
            let weapon=ui.button("Detect weapon and hands").clicked();
            if weapon || character {
                let clip = self.project.clips[index].clone();
                let rate = clip.fps.clamp(1., if self.ai_full_rate {60.} else {12.});
                let frames = (clip.source_duration()*rate-1e-7).ceil().max(1.) as usize;
                let (tx,result) = mpsc::sync_channel(1);
                let job = Job { clip_index:index, uid:clip.uid, path:clip.path.clone(), range:[clip.source_start,clip.source_end],
                    generation:self.import_generation, cancel:Default::default(),progress:Default::default(),frames,result };
                let cancel = job.cancel.clone();
                let progress = job.progress.clone();
                let ctx = ui.ctx().clone();
                thread::spawn(move || {
                    let result = engine_dir().and_then(|dir| analyze(&clip,rate,frames,&dir,character,&cancel,progress));
                    let _ = tx.send(result);
                    ctx.request_repaint();
                });
                self.gameplay_job = Some(job);
                self.status = "Analyzing gameplay on this PC…".into();
            }
            if let Some(key) = &mut self.project.clips[index].chroma_key {
                if let Some(ai) = &key.ai {
                    ui.small(format!("Saved mask · {:.1} fps · source {:.2}–{:.2} s",ai.fps,ai.source_start,ai.source_end));
                    if ui.button("Remove AI mask").clicked() {
                        key.ai = None;
                        return true;
                    }
                }
            }
        }
        false
    }

    pub(super) fn poll_gameplay(&mut self, ctx: &egui::Context) {
        let Some(job) = &self.gameplay_job else { return };
        let valid = job.generation == self.import_generation && self.project.clips.get(job.clip_index).is_some_and(|clip|
            clip.uid == job.uid && clip.path == job.path && [clip.source_start,clip.source_end] == job.range);
        if !valid { job.cancel.store(true, Ordering::Release); }
        let result = match job.result.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => { ctx.request_repaint_after(Duration::from_millis(200)); return; }
            Err(mpsc::TryRecvError::Disconnected) => Err("AI analysis stopped unexpectedly.".into())
        };
        let job = self.gameplay_job.take().unwrap();
        if !valid || job.cancel.load(Ordering::Acquire) { self.status = "AI analysis canceled.".into(); return; }
        match result.and_then(|file| file.temp.keep().map(|_|file.matte).map_err(|e|e.to_string())) {
            Ok(matte) => {
                let key = self.project.clips[job.clip_index].chroma_key.get_or_insert_with(Default::default);
                key.ai = Some(matte);
                key.use_color = false;
                self.key_view = None;
                self.modified(ctx);
                self.status = "Gameplay cutout applied. Use Matte to inspect the edges.".into();
            }
            Err(error) => self.status = error,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{model::{ChromaKey, Project}, render::{self, RenderTarget}};

    #[test]
    #[ignore = "requires bundled AI engine, FFmpeg and gameplay sample"]
    fn recorded_gameplay_generates_a_reopenable_composite() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("recording.mkv");
        let mut clip = media::probe(Path::new(&std::env::var("SL_GAMEPLAY_SAMPLE").unwrap())).unwrap();
        let offset = std::env::var("SL_GAMEPLAY_TIME").unwrap();
        let copy = media::background_ffmpeg().args(["-v","error","-ss",&offset,"-i"]).arg(&clip.path)
            .args(["-t","1","-map","0:v:0","-an","-vf","fps=24,scale=640:360","-c:v","ffv1"]).arg(&source).status().unwrap();
        assert!(copy.success());
        clip = media::probe(&source).unwrap();
        clip.source_start = 0.25; clip.source_end = 0.75;
        let engine = PathBuf::from(std::env::var_os("SL_GAMEPLAY_ENGINE").unwrap());
        let file = analyze(&clip,12.,6,&engine,false,&AtomicBool::new(false),Default::default()).unwrap();
        file.temp.keep().unwrap();
        clip.chroma_key = Some(ChromaKey { ai: Some(file.matte), use_color:false, ..Default::default() });
        let mut project = Project {fps:24.,export_width:320,export_height:180,..Default::default()};
        project.clips.push(clip);
        let disk = serde_json::to_vec(&project).unwrap();
        let mut project: Project = serde_json::from_slice(&disk).unwrap();
        // Extend both source edges. Only the analyzed interval should survive.
        project.clips[0].source_start=0.;
        project.clips[0].source_end=1.;
        let raw = |project: &Project, target| {
            let job=render::prepare(project,target,false).unwrap();
            let mut cmd=media::background_ffmpeg();
            cmd.args(["-v","error"]); render::add_inputs(&mut cmd,project);
            let r=cmd.arg(media::graph_file_option()).arg(job.script.as_path())
                .args(["-map","[vout]","-an","-f","rawvideo","-pix_fmt","rgb24","pipe:1"]).output().unwrap();
            assert!(r.status.success(),"{}",String::from_utf8_lossy(&r.stderr));
            r.stdout
        };
        for target in [RenderTarget::Preview{width:320,height:180},RenderTarget::Export] {
            let data=raw(&project,target);
            let size=320*180*3;
            assert_eq!(data.len(),24*size);
            for (i,pixels) in data.chunks_exact(size).enumerate() {
                let count=pixels.chunks_exact(3).filter(|c|c.iter().any(|&v| v>20)).count();
                if (6..18).contains(&i) {assert!(count>300 && count<320*180/2, "frame {i}: {count}");}
                else {assert!(count<10,"frame {i}: {count}");}
            }
        }
        let clip=&mut project.clips[0];
        clip.source_start=0.5;
        clip.source_end=0.75;
        clip.speed=0.5;
        assert_eq!(raw(&project,RenderTarget::Export).len(),12*320*180*3);
    }
}
