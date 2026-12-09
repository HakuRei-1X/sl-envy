//! Still preview frames as JPEG, for front ends that draw pictures in a web
//! view rather than uploading textures. The frame goes through the same
//! preview graph as the egui viewer, so captions and effects match export.
use crate::{media, model::Project, render};
use std::{
    collections::HashMap,
    io::Read,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Mutex,
    time::SystemTime,
};

/// JPEG quality on FFmpeg's 2 (best) to 31 scale.
const QUALITY: &str = "3";

/// Renders the picture at `at` seconds as a JPEG of about `width`×`height`.
pub fn still_jpeg(project: &Project, width: u32, height: u32, at: f64) -> Result<Vec<u8>, String> {
    if project.clips.is_empty() {
        return Err("The project has no video yet.".into());
    }
    let (width, height) = (even(width), even(height));
    let at = at.clamp(0.0, (project.duration() - 0.001).max(0.0));
    // Seek the input near the frame instead of decoding from the start, when the
    // source starts at zero and the cut allows it (the same rule as the egui viewer).
    let input_seek = render::paused_preview_input_seek(project, at).filter(|_| {
        let clip = &project.clips[0];
        source_duration(&clip.path).is_some_and(|duration| (duration - clip.source_end).abs() < 0.001)
    });
    let job = render::prepare_preview(project, width, height, at, input_seek)?;
    let mut cmd = media::background_ffmpeg();
    cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-filter_complex_threads", "4"]);
    render::add_preview_inputs(&mut cmd, project, input_seek);
    cmd.arg(media::graph_file_option()).arg(&job.script)
        .args(["-map", "[vout]", "-an", "-ss"]).arg(format!("{at:.6}"))
        .args(["-frames:v", "1"]);
    if media::graph_file_option() == "-/filter_complex" {
        cmd.args(["-fps_mode", "passthrough"]);
    } else {
        cmd.args(["-vsync", "0"]);
    }
    cmd.args(["-pix_fmt", "yuvj420p", "-c:v", "mjpeg", "-q:v", QUALITY, "-f", "image2pipe", "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("Could not start FFmpeg: {e}"))?;
    let mut jpeg = Vec::new();
    child.stdout.take().unwrap().read_to_end(&mut jpeg).map_err(|e| e.to_string())?;
    let mut log = String::new();
    child.stderr.take().unwrap().read_to_string(&mut log).ok();
    let status = child.wait().map_err(|e| e.to_string())?;
    if !status.success() || !jpeg.starts_with(&[0xFF, 0xD8]) {
        let log = log.trim();
        return Err(if log.is_empty() { "FFmpeg returned no picture.".into() } else { log.to_owned() });
    }
    Ok(jpeg)
}

type SourceKey = (PathBuf, SystemTime, u64);

/// The duration of a source whose video starts at time zero, probed once per file version.
fn source_duration(path: &Path) -> Option<f64> {
    static CACHE: Mutex<Option<HashMap<SourceKey, Option<f64>>>> = Mutex::new(None);
    let metadata = std::fs::metadata(path).ok()?;
    let key = (path.to_owned(), metadata.modified().ok()?, metadata.len());
    if let Some(known) = CACHE.lock().unwrap().get_or_insert_with(HashMap::new).get(&key) {
        return *known;
    }
    let output = media::background_ffmpeg()
        .args(["-hide_banner", "-nostdin", "-loglevel", "info", "-copyts", "-threads", "2", "-i"])
        .arg(path)
        .args(["-map", "0:v:0", "-an", "-vf", "showinfo@preview_origin=checksum=0", "-frames:v", "1", "-f", "null", "-"])
        .stdout(Stdio::null())
        .output()
        .ok()?;
    let duration = output.status.success()
        .then(|| media::zero_origin_video_duration(&String::from_utf8_lossy(&output.stderr)))
        .flatten();
    CACHE.lock().unwrap().get_or_insert_with(HashMap::new).insert(key, duration);
    duration
}

fn even(v: u32) -> u32 {
    (v.clamp(64, 3840) / 2) * 2
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires FFmpeg with libass"]
    fn renders_a_captioned_still_as_jpeg() {
        let folder = tempfile::tempdir().unwrap();
        let clip = folder.path().join("clip.mp4");
        let status = media::background_ffmpeg()
            .args(["-v", "error", "-f", "lavfi", "-i", "testsrc2=s=320x180:r=30:d=2", "-pix_fmt", "yuv420p"])
            .arg(&clip)
            .status()
            .unwrap();
        assert!(status.success());
        let mut project = Project::default();
        project.clips.push(media::probe(&clip).unwrap());
        project.export_width = 320;
        project.export_height = 180;
        project.lyrics.push(serde_json::from_value(serde_json::json!({"start":0.0,"end":2.0,"text":"HELLO"})).unwrap());
        let jpeg = still_jpeg(&project, 320, 180, 1.0).unwrap();
        assert!(jpeg.starts_with(&[0xFF, 0xD8]) && jpeg.ends_with(&[0xFF, 0xD9]), "{} bytes", jpeg.len());
        assert!(still_jpeg(&Project::default(), 320, 180, 0.0).is_err());
    }
}
