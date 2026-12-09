//! Still preview frames as JPEG, for front ends that draw pictures in a web
//! view rather than uploading textures. The frame goes through the same
//! preview graph as the egui viewer, so captions and effects match export.
use crate::{media, model::Project, render};
use std::{
    collections::HashMap,
    io::{BufReader, Read},
    path::{Path, PathBuf},
    process::Stdio,
    sync::Mutex,
    time::SystemTime,
};

/// JPEG quality on FFmpeg's 2 (best) to 31 scale.
const QUALITY: &str = "2";

/// Renders the picture at `at` seconds as a JPEG of about `width`×`height`.
/// A spot with no video (a gap between clips, past the last cut) is black,
/// like the export, instead of an error.
pub fn still_jpeg(project: &Project, width: u32, height: u32, at: f64) -> Result<Vec<u8>, String> {
    match render_still(project, width, height, at) {
        Err(error) if error.contains("no picture") => black_jpeg(width, height),
        other => other,
    }
}

fn black_jpeg(width: u32, height: u32) -> Result<Vec<u8>, String> {
    let (width, height) = (even(width).max(2), even(height).max(2));
    let output = media::background_ffmpeg()
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-f", "lavfi", "-i"])
        .arg(format!("color=c=black:s={width}x{height}:d=0.1"))
        .args(["-frames:v", "1", "-pix_fmt", "yuvj420p", "-c:v", "mjpeg", "-q:v", QUALITY, "-f", "image2pipe", "-"])
        .stdout(Stdio::piped()).stderr(Stdio::piped())
        .output().map_err(|e| format!("Could not start FFmpeg: {e}"))?;
    if output.stdout.starts_with(&[0xFF, 0xD8]) { Ok(output.stdout) } else { Err("FFmpeg returned no picture.".into()) }
}

fn render_still(project: &Project, width: u32, height: u32, at: f64) -> Result<Vec<u8>, String> {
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

/// A running picture stream for playback: JPEGs at `rate` per second from `at`,
/// through the live preview graph. FFmpeg stops when this is dropped.
pub struct Stream {
    child: std::process::Child,
    reader: BufReader<std::process::ChildStdout>,
    _job: render::RenderJob,
}

impl Stream {
    pub fn start(project: &Project, width: u32, height: u32, at: f64, rate: f64) -> Result<Self, String> {
        if project.clips.is_empty() {
            return Err("The project has no video yet.".into());
        }
        let (width, height) = (even(width), even(height));
        let job = render::prepare_live_preview(project, width, height, at, rate)?;
        let mut cmd = media::background_ffmpeg();
        cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-filter_complex_threads", "4"]);
        render::add_preview_inputs(&mut cmd, project, None);
        cmd.arg(media::graph_file_option()).arg(&job.script)
            .args(["-map", "[vout]", "-an", "-ss"]).arg(format!("{at:.6}"));
        if media::graph_file_option() == "-/filter_complex" {
            cmd.args(["-fps_mode", "passthrough"]);
        } else {
            cmd.args(["-vsync", "0"]);
        }
        cmd.args(["-pix_fmt", "yuvj420p", "-c:v", "mjpeg", "-q:v", "3", "-f", "image2pipe", "-"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = cmd.spawn().map_err(|e| format!("Could not start FFmpeg: {e}"))?;
        let reader = BufReader::with_capacity(1 << 20, child.stdout.take().unwrap());
        Ok(Self { child, reader, _job: job })
    }

    /// The next picture, or None at the end of the stream.
    pub fn next_jpeg(&mut self) -> Result<Option<Vec<u8>>, String> {
        next_jpeg(&mut self.reader)
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Reads one JPEG from an MJPEG pipe, from its start marker to its end marker.
/// Inside the compressed data 0xFF is always followed by 0x00 or a restart
/// marker, so the first end marker ends the picture.
fn next_jpeg(reader: &mut impl Read) -> Result<Option<Vec<u8>>, String> {
    let mut jpeg = Vec::with_capacity(64 * 1024);
    let mut byte = [0u8; 1];
    let mut last = 0u8;
    loop {
        match reader.read(&mut byte) {
            Ok(0) => return Ok(None),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.to_string()),
        }
        if jpeg.is_empty() {
            if last == 0xFF && byte[0] == 0xD8 { jpeg.extend_from_slice(&[0xFF, 0xD8]); }
            last = byte[0];
            continue;
        }
        jpeg.push(byte[0]);
        if last == 0xFF && byte[0] == 0xD9 { return Ok(Some(jpeg)); }
        last = byte[0];
    }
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

        let mut stream = Stream::start(&project, 320, 180, 1.0, 10.0).unwrap();
        let mut count = 0;
        while let Some(jpeg) = stream.next_jpeg().unwrap() {
            assert!(jpeg.starts_with(&[0xFF, 0xD8]) && jpeg.ends_with(&[0xFF, 0xD9]));
            count += 1;
        }
        assert!((9..=11).contains(&count), "one second at 10 fps gave {count} pictures");
    }

    #[test]
    fn splits_concatenated_jpegs() {
        let data = [0x00, 0xFF, 0xD8, 0x01, 0xFF, 0x00, 0xFF, 0xD9, 0xFF, 0xD8, 0x02, 0xFF, 0xD9, 0x07];
        let mut reader = &data[..];
        assert_eq!(next_jpeg(&mut reader).unwrap().unwrap(), [0xFF, 0xD8, 0x01, 0xFF, 0x00, 0xFF, 0xD9]);
        assert_eq!(next_jpeg(&mut reader).unwrap().unwrap(), [0xFF, 0xD8, 0x02, 0xFF, 0xD9]);
        assert_eq!(next_jpeg(&mut reader).unwrap(), None);
    }
}
