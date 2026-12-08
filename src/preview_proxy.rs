use crate::{media, model::Project, render};
use eframe::egui::{self, ColorImage};
use std::{
    fs::File, io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
    path::PathBuf, process::{Child, Stdio}, sync::{Arc, Mutex}, thread,
    time::{Duration, Instant},
};

const BYTE_LIMIT: u64 = 384 * 1024 * 1024;
const SETTLE: Duration = Duration::from_millis(400);

pub struct ProxyFile {
    path: PathBuf,
    size: [usize; 2],
    pub fps: f64,
    frames: Mutex<Vec<(u64, usize)>>,
    _directory: tempfile::TempDir,
}

impl ProxyFile {
    pub fn index(&self, at: f64) -> usize {
        (at.max(0.0) * self.fps + 0.000001).floor() as usize
    }

    pub(crate) fn contains(&self, at: f64) -> bool {
        self.frames.lock().unwrap().len() > self.index(at)
    }

    pub fn read(&self, at: f64) -> Option<Arc<ColorImage>> {
        self.read_index(self.index(at))
    }

    pub fn read_index(&self, index: usize) -> Option<Arc<ColorImage>> {
        let (offset, length) = *self.frames.lock().unwrap().get(index)?;
        let mut input = File::open(&self.path).ok()?;
        input.seek(SeekFrom::Start(offset)).ok()?;
        let mut jpeg = vec![0; length];
        input.read_exact(&mut jpeg).ok()?;
        let rgb = image::load_from_memory_with_format(&jpeg, image::ImageFormat::Jpeg).ok()?.into_rgb8();
        if [rgb.width() as usize, rgb.height() as usize] != self.size { return None; }
        Some(Arc::new(ColorImage::from_rgb(self.size, rgb.as_raw())))
    }
}

#[derive(Default)]
struct State {
    key: Vec<u8>,
    revision: u64,
    building: bool,
    changed: Option<Instant>,
    child: Option<Child>,
    file: Option<Arc<ProxyFile>>,
    complete: bool,
    clean: Option<(Vec<u8>, Arc<ProxyFile>)>,
}

#[derive(Clone, Default)]
pub struct PreviewProxy(Arc<Mutex<State>>);

impl PreviewProxy {
    pub fn revision(&self, key: &[u8]) {
        self.update_revision(key, false, None);
    }

    pub fn update_revision(&self, key: &[u8], prioritize_playback: bool, clean_key: Option<&[u8]>) {
        let (child, retired) = {
            let mut state = self.0.lock().unwrap();
            if state.key == key && !(prioritize_playback && state.building) { return; }
            if state.clean.as_ref().is_some_and(|(saved, _)| Some(saved.as_slice()) != clean_key) {
                state.clean = None;
            }
            let mut retired = state.file.take();
            if clean_key == Some(state.key.as_slice()) && state.key != key {
                if let Some(file) = retired.take() {
                    state.clean = Some((state.key.clone(), file));
                }
            }
            state.key = key.to_vec();
            state.revision = state.revision.wrapping_add(1);
            state.building = false;
            state.complete = false;
            state.changed = Some(Instant::now());
            (state.child.take(), retired)
        };
        if let Some(mut child) = child {
            let _ = child.kill();
            thread::spawn(move || { let _ = child.wait(); drop(retired); });
        }
    }

    pub fn retained_clean(&self, key: &[u8]) -> Option<Arc<ProxyFile>> {
        let state = self.0.lock().unwrap();
        let (saved, file) = state.clean.as_ref()?;
        (saved == key).then(|| file.clone())
    }

    pub fn available(&self) -> Option<Arc<ProxyFile>> {
        self.0.lock().unwrap().file.clone()
    }

    pub fn ready(&self) -> Option<Arc<ProxyFile>> {
        let state = self.0.lock().unwrap();
        if state.complete { state.file.clone() } else { None }
    }

    pub fn prepare(&self, ctx: &egui::Context, project: &Project, key: &[u8]) {
        let (revision, delay) = {
            let mut state = self.0.lock().unwrap();
            if state.key != key || state.building || state.file.is_some() { return; }
            let delay = state.changed.map_or(Duration::ZERO, |at| SETTLE.saturating_sub(at.elapsed()));
            state.building = true;
            (state.revision, delay)
        };
        let shared = self.0.clone();
        let project = project.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            if !delay.is_zero() { thread::sleep(delay); }
            if shared.lock().unwrap().revision != revision { return; }
            let direct = crate::player::direct_source(&project);
            let accelerated = cfg!(windows) && direct.is_some_and(|clip| clip.fps >= 90.0
                && clip.width.max(clip.height) >= 1280 && clip.width.min(clip.height) >= 720);
            let mut result = build_attempt(&shared, revision, &project, accelerated);
            if accelerated && result.as_ref().is_none_or(|attempt| !attempt.complete && !attempt.at_byte_limit) {
                {
                    let mut state = shared.lock().unwrap();
                    if state.revision != revision { return; }
                    // Some adapters or stream formats cannot output NV12 through D3D11.
                    state.file = None;
                }
                result = build_attempt(&shared, revision, &project, false);
            }
            let mut state = shared.lock().unwrap();
            if state.revision != revision { return; }
            state.complete = result.is_some_and(|attempt| attempt.complete);
            state.building = false;
            drop(state);
            ctx.request_repaint();
        });
    }

    pub fn clear(&self) { self.revision(&[]); }
}

struct BuildResult {
    complete: bool,
    at_byte_limit: bool,
}

fn build_attempt(shared: &Mutex<State>, revision: u64, project: &Project, accelerated: bool) -> Option<BuildResult> {
    #[cfg(test)]
    let began = std::time::Instant::now();
    if shared.lock().unwrap().revision != revision { return None; }
    let duration = project.duration();
    let directory = tempfile::tempdir().ok()?;
    let path = directory.path().join("frames.mjpeg");
    let mut storage = File::create(&path).ok()?;
    let (width, height) = crate::player::scrub_dimensions(project, duration > 180.0);
    // Reserve headroom for clips with more detail than the average q3 frame.
    let estimated_bytes = (width * height) as f64 / 4.3;
    let fps = project.fps.min(60.0).min((BYTE_LIMIT as f64 / (duration * estimated_bytes)).floor().max(1.0));
    let expected = (duration * fps).ceil().max(1.0) as usize;
    let mut command = media::background_ffmpeg();
    #[cfg(windows)] {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000 | 0x00004000);
    }
    command.args(["-v", "error", "-nostdin"]);
    let job;
    if let Some(clip) = crate::player::direct_source(project) {
        let download = if accelerated {
            command.args(["-hwaccel", "d3d11va", "-hwaccel_output_format", "d3d11"]);
            "hwdownload,format=nv12,"
        } else {
            command.args(["-threads", "4"]);
            ""
        };
        // Select output frames on the GPU before downloading them.
        command.arg("-ss").arg(format!("{:.6}", clip.source_start))
            .arg("-i").arg(&clip.path)
            .args(["-filter_threads", "2", "-map", "0:v:0", "-vf"])
            .arg(format!("fps={fps:.6},{download}{}", render::preview_scale(width, height, false)));
    } else {
        job = render::prepare_playback(project, width as u32, height as u32, 0.0, fps).ok()?;
        command.args(["-filter_complex_threads", "2"]);
        render::add_inputs(&mut command, project);
        command.arg(media::graph_file_option()).arg(&job.script).args(["-map", "[vout]"]);
    }
    command.args(["-an", "-frames:v"]).arg(expected.to_string())
        .args(["-fps_mode", "passthrough", "-threads:v", "2", "-c:v", "mjpeg", "-q:v", "3", "-f", "mpjpeg", "-"])
        .stdout(Stdio::piped()).stderr(Stdio::null());
    let file = Arc::new(ProxyFile {
        path, size: [width, height], fps, frames: Mutex::new(Vec::new()), _directory: directory,
    });
    let mut pipe = {
        let mut child = command.spawn().ok()?;
        let mut state = shared.lock().unwrap();
        if state.revision != revision {
            drop(state);
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        let pipe = child.stdout.take().expect("proxy output is piped");
        state.child = Some(child);
        BufReader::new(pipe)
    };
    #[cfg(test)]
    let spawned = began.elapsed();
    let mut offset = 0;
    let mut written = 0;
    let mut at_byte_limit = false;
    let mut storage_failed = false;
    #[cfg(test)]
    let mut first_frame = None;
    while let Some(jpeg) = read_part(&mut pipe) {
        #[cfg(test)]
        first_frame.get_or_insert_with(|| began.elapsed());
        if offset + jpeg.len() as u64 > BYTE_LIMIT {
            at_byte_limit = true;
            break;
        }
        if storage.write_all(&jpeg).is_err() {
            storage_failed = true;
            break;
        }
        file.frames.lock().unwrap().push((offset, jpeg.len()));
        offset += jpeg.len() as u64;
        written += 1;
        if written == 1 {
            let mut state = shared.lock().unwrap();
            if state.revision != revision { return None; }
            state.file = Some(file.clone());
        }
    }
    drop(pipe);
    let mut child = {
        let mut state = shared.lock().unwrap();
        if state.revision != revision { return None; }
        state.child.take()?
    };
    if at_byte_limit || storage_failed { let _ = child.kill(); }
    let exited = child.wait().is_ok_and(|status| status.success());
    #[cfg(test)]
    eprintln!("scrub cache: {written}/{expected} frames, {:.1} MiB at {fps:.1}fps (D3D11 {accelerated}) spawn {:.0} ms, first frame {:.0} ms, done {:.0} ms",
        offset as f64 / 1048576.0, spawned.as_secs_f64() * 1e3,
        first_frame.unwrap_or(spawned).as_secs_f64() * 1e3, began.elapsed().as_secs_f64() * 1e3);
    Some(BuildResult { complete: exited && !storage_failed && written > 0 && written + 1 >= expected,
        at_byte_limit })
}

fn read_part(pipe: &mut impl BufRead) -> Option<Vec<u8>> {
    let mut header = String::new();
    loop {
        if pipe.read_line(&mut header).ok()? == 0 { return None; }
        if header.trim_end() == "--ffmpeg" { break; }
        if !header.trim().is_empty() { return None; }
        header.clear();
    }
    let mut length = None;
    loop {
        header.clear();
        if pipe.read_line(&mut header).ok()? == 0 { return None; }
        if header.trim().is_empty() { break; }
        if let Some(value) = header.strip_prefix("Content-length: ") {
            length = value.trim().parse::<usize>().ok();
        }
    }
    let length = length.filter(|length| (1..=4 * 1024 * 1024).contains(length))?;
    let mut jpeg = vec![0; length];
    pipe.read_exact(&mut jpeg).ok()?;
    Some(jpeg)
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    #[ignore = "requires FFmpeg with libx265 10-bit encoding"]
    fn incompatible_hardware_proxy_retries_with_software() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("10-bit.mp4");
        let encoded = media::background_ffmpeg()
            .args(["-v", "error", "-f", "lavfi", "-i", "testsrc2=size=1280x720:rate=100",
                "-t", "0.5", "-pix_fmt", "yuv420p10le", "-c:v", "libx265", "-preset", "ultrafast",
                "-x265-params", "pools=2:log-level=error"])
            .arg(&source).output().unwrap();
        assert!(encoded.status.success(), "{}", String::from_utf8_lossy(&encoded.stderr));
        let clip = media::probe(&source).unwrap();
        assert_eq!(clip.fps, 100.0);
        let project = Project {
            fps: clip.fps, export_width: clip.width, export_height: clip.height,
            clips: vec![clip], ..Default::default()
        };
        assert!(crate::player::direct_source(&project).is_some());
        let proxy = PreviewProxy::default();
        proxy.revision(b"10-bit");
        proxy.prepare(&egui::Context::default(), &project, b"10-bit");
        let start = Instant::now();
        loop {
            if let Some(file) = proxy.ready() {
                let picture = file.read(0.3).expect("software fallback should provide a complete proxy");
                assert_eq!(picture.size, [960, 540]);
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "proxy fallback timed out");
            thread::sleep(Duration::from_millis(5));
        }
        proxy.clear();
        assert!(proxy.available().is_none());
    }
}
