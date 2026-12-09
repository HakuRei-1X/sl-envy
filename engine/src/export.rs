//! MP4 output uses the exact same `render::prepare()` graph as live preview.
//! Only the final destination differs: H.264/AAC instead of RGB display frames.
use crate::{media::background_ffmpeg, model::Project, render::{self, RenderTarget}};
use std::{io::{BufRead, BufReader}, path::{Path, PathBuf}, process::Stdio,
          sync::{mpsc::Sender, Arc, atomic::{AtomicBool, Ordering}}, thread, time::Duration};

#[derive(Debug)]
pub enum ExportEvent { Progress(f32), Done(PathBuf), Cancelled, Error(String) }

#[derive(Clone)]
pub struct ExportRequest {
    pub project: Project,
    pub path: PathBuf,
    pub hardware: bool,
    pub settings: crate::encoding::Settings,
}

pub fn start_export(request: ExportRequest, send: Sender<ExportEvent>) -> Arc<AtomicBool> {
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = cancel.clone();
    thread::spawn(move || {
        let result = export(&request, &send, &worker_cancel);
        let event = match result {
            Ok(true) => ExportEvent::Done(request.path),
            Ok(false) => ExportEvent::Cancelled,
            Err(error) => ExportEvent::Error(error),
        };
        let _ = send.send(event);
    });
    cancel
}

fn export(request: &ExportRequest, tx: &Sender<ExportEvent>, cancel: &AtomicBool) -> Result<bool, String> {
    let project = &request.project;
    let nvenc = request.hardware;
    let duration = project.duration();
    if duration <= 0.0 {
        return Err("The timeline is empty".into());
    }
    let parent = request.path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let staged = tempfile::Builder::new().prefix(".sl-envy-").suffix(".mp4")
        .tempfile_in(parent).map_err(|e| format!("Cannot create export file: {e}"))?.into_temp_path();
    let job = render::prepare(project, RenderTarget::Export, true)?;
    let mut last_error = "Unknown export failure".to_string();
    for gpu in [nvenc, false].into_iter().take(if nvenc { 2 } else { 1 }) {
        if cancel.load(Ordering::Acquire) { return Ok(false); }
        let mut cmd = background_ffmpeg();
        cmd.args(["-hide_banner", "-loglevel", "error", "-stats_period", "0.3",
                  "-progress", "pipe:2", "-nostdin", "-y"]);
        render::add_inputs(&mut cmd, project);
        cmd.arg(crate::media::graph_file_option()).arg(&job.script)
            .args(["-map", "[vout]", "-map", "[aout]"]);
        request.settings.configure(&mut cmd,project,gpu);
        cmd.arg("-r").arg(project.fps.to_string())
            .args(["-movflags", "+faststart"])
            .arg("-t").arg(format!("{:.5}", project.duration()))
            .arg(&*staged).stdout(Stdio::null()).stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| format!("FFmpeg could not start: {e}"))?;
        let stderr = child.stderr.take().expect("piped FFmpeg stderr");
        let progress = tx.clone();
        let reader = thread::spawn(move || {
            let mut log = String::new();
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if let Some(raw) = line.strip_prefix("out_time_us=").or_else(|| line.strip_prefix("out_time_ms=")) {
                    if let Ok(us) = raw.parse::<u64>() {
                        let fraction = (us as f64 / 1_000_000.0 / duration).clamp(0.0, 1.0) as f32;
                        let _ = progress.send(ExportEvent::Progress(fraction));
                    }
                } else if !line.contains('=') && log.len() < 4000 {
                    log.push_str(&line);
                    log.push('\n');
                }
            }
            log
        });
        let status = loop {
            if cancel.load(Ordering::Acquire) {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return Ok(false);
            }
            if let Some(status) = child.try_wait().map_err(|e| e.to_string())? { break status; }
            thread::sleep(Duration::from_millis(50));
        };
        let log = reader.join().unwrap_or_default();
        if cancel.load(Ordering::Acquire) { return Ok(false); }
        if status.success() {
            staged.persist(&request.path).map_err(|e| format!("Cannot save completed export: {e}"))?;
            return Ok(true);
        }
        last_error = format!("FFmpeg export failed ({status}): {}", log.trim());
    }
    Err(last_error)
}
