use crate::model::Clip;
use std::{path::{Path,PathBuf}, process::Command};

pub fn ffmpeg_path() -> PathBuf {
    // A copied ffmpeg.exe next to the compiled application takes priority over PATH.
    if let Ok(exe) = std::env::current_exe() {
        // Beside the exe, then one folder up (Studio can sit in a subfolder).
        for dir in exe.parent().into_iter().chain(exe.parent().and_then(|d| d.parent())) {
            for candidate in ["ffmpeg.exe", "ffmpeg"] {
                let local = dir.join(candidate);
                if local.is_file() { return local; }
            }
        }
    }
    // The copy SL-Envy-Offline.exe unpacked (newest first), or one beside a
    // sibling editor folder.
    if let Some(found) = bundled_ffmpeg() { return found; }
    #[cfg(windows)]
    { PathBuf::from("ffmpeg.exe") }
    #[cfg(not(windows))]
    { PathBuf::from("ffmpeg") }
}

fn bundled_ffmpeg() -> Option<PathBuf> {
    static FOUND: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    FOUND.get_or_init(|| {
        let mut dirs: Vec<PathBuf> = Vec::new();
        if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
            let mut extracted: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(local.join("SL Envy").join("Offline"))
                .into_iter().flatten().flatten()
                .map(|e| (e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH), e.path())).collect();
            extracted.sort_by(|a, b| b.0.cmp(&a.0));
            dirs.extend(extracted.into_iter().map(|(_, p)| p));
        }
        if let Some(up) = std::env::current_exe().ok().and_then(|e| e.parent().and_then(|d| d.parent()).map(PathBuf::from)) {
            dirs.extend(std::fs::read_dir(up).into_iter().flatten().flatten().map(|e| e.path()));
        }
        // Only when PATH has none: a bare name that resolves is preferred.
        let on_path = std::process::Command::new(if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" }).arg("-version")
            .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().is_ok();
        if on_path { return None; }
        dirs.into_iter().map(|d| d.join(if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" })).find(|p| p.is_file())
    }).clone()
}

pub fn background_ffmpeg() -> Command {
    background_command(ffmpeg_path())
}

pub fn background_command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut cmd=Command::new(program);
    #[cfg(windows)] {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.stdin(std::process::Stdio::null());
    cmd
}

pub fn parse_video_metadata(header: &str) -> Result<(u32,u32,f64,f64,bool), String> {
    let video_line = header.lines().find(|s| s.contains("Video:"))
        .ok_or_else(||"This file has no readable video stream".to_string())?;
    let mut dimensions = None;
    for token in video_line.split(|c:char| c==',' || c.is_whitespace()) {
        let Some((left,right))=token.split_once('x') else {continue};
        if let (Ok(w),Ok(h))=(left.parse::<u32>(),right.parse::<u32>()) {
            if (64..=16384).contains(&w) && (64..=16384).contains(&h) {
                dimensions=Some((w,h)); break;
            }
        }
    }
    let (w,h)=dimensions.ok_or_else(||"Could not identify the video resolution".to_string())?;
    let mut fps = 30.0;
    let bits:Vec<_> = video_line.split_whitespace().collect();
    for pair in bits.windows(2) {
        if pair[1].starts_with("fps") {
            if let Ok(n) = pair[0].trim_end_matches(',').parse::<f64>() {
                if n>1.0 && n<1000.0 {fps=n;break}
            }
        }
    }
    let duration = parse_duration(header).filter(|seconds| *seconds >= 0.05).ok_or("Could not determine video duration")?;
    let has_audio=header.lines().any(|s|s.contains("Audio:"));
    Ok((w,h,duration,fps,has_audio))
}

fn parse_duration(header: &str) -> Option<f64> {
         header.lines().find(|s|s.contains("Duration:"))
        .and_then(|s|s.split("Duration:").nth(1))
        .and_then(|s|s.trim().split(',').next())
        .and_then(|text|{
            let t:Vec<_>=text.split(':').collect();
            if t.len()!=3{return None}
            Some(t[0].parse::<f64>().ok()?*3600.0+t[1].parse::<f64>().ok()?*60.0+t[2].parse::<f64>().ok()?)
        })
        .filter(|seconds| seconds.is_finite() && *seconds >= 0.01)
}

/// Input-side preview seeks can preserve the graph's original time base only
/// when both the demuxer and the first decoded video frame start at zero.
pub fn zero_origin_video_duration(probe: &str) -> Option<f64> {
    let container_start = probe.lines().find(|line| line.trim_start().starts_with("Duration:"))?
        .split_once("start:")?.1.split(',').next()?.trim().parse::<f64>().ok()?;
    let first_pts = probe.lines()
        .find(|line| line.contains("showinfo@preview_origin") && line.contains("] n:"))?
        .split_once("pts:")?.1.split_whitespace().next()?.parse::<i64>().ok()?;
    if container_start != 0.0 || first_pts != 0 { return None; }
    parse_duration(probe)
}

fn ffmpeg_launch_error(error: std::io::Error) -> String {
    if error.kind() == std::io::ErrorKind::NotFound {
        "FFmpeg was not found. Put ffmpeg.exe next to Sl-Envy.exe or add it to PATH, then retry the import.".into()
    } else {
        format!("Unable to run FFmpeg: {error}")
    }
}

pub fn probe_audio_duration(path: &Path) -> Result<f64, String> {
    let output = background_ffmpeg().args(["-hide_banner", "-i"]).arg(path)
        .output().map_err(ffmpeg_launch_error)?;
    let header = String::from_utf8_lossy(&output.stderr);
    if !header.lines().any(|line| line.contains("Audio:")) {
        return Err("No readable audio stream".into());
    }
    parse_duration(&header).ok_or_else(|| "Could not determine audio duration".into())
}

pub fn probe(path:&Path) -> Result<Clip,String> {
    let output=background_ffmpeg().args(["-hide_banner","-i"]).arg(path)
        .output().map_err(ffmpeg_launch_error)?;
    let header=String::from_utf8_lossy(&output.stderr);
    let (width,height,duration,fps,has_audio)=parse_video_metadata(&header)?;
    let name=path.file_name().map(|n|n.to_string_lossy().to_string()).unwrap_or_else(||"Video".into());
    Ok(Clip{path:path.to_path_buf(),name,source_start:0.0,source_end:duration,media_duration:Some(duration), chroma_key: None,fps,width,height,timeline_start: None, track: 0, uid: 0, timeline_color: None, fade_in: 0.0, fade_out: 0.0, has_audio,speed:1.0,muted:false})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parse_fast_source() {
        let text="Duration: 00:01:30.00, start: 0.000000\n Stream #0:0 Video: h264, yuv420p, 1920x1080, 140 fps, 140 tbr\n Stream #0:1 Audio: aac";
        let (w,h,d,f,a)=parse_video_metadata(text).unwrap();
        assert_eq!((w,h),(1920,1080));
        assert_eq!(d,90.0);assert_eq!(f,140.0);assert!(a);
    }
}

/// New FFmpeg releases read option values from files with a slash prefix.
/// Probe the executable once rather than trusting vendor-specific version strings.
pub fn graph_file_option() -> &'static str {
    use std::{io::Write, process::Stdio, sync::OnceLock};
    static OPTION: OnceLock<&str> = OnceLock::new();
    OPTION.get_or_init(|| {
        let supported = || -> std::io::Result<bool> {
            let mut graph = tempfile::NamedTempFile::new()?;
            graph.write_all(b"color=s=16x16:d=0.04[test]")?;
            graph.flush()?;
            let status = background_ffmpeg()
                .args(["-nostdin", "-loglevel", "error", "-/filter_complex"])
                .arg(graph.path())
                .args(["-map", "[test]", "-frames:v", "1", "-f", "null", "-"])
                .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status()?;
            Ok(status.success())
        };
        if supported().unwrap_or(false) { "-/filter_complex" } else { "-filter_complex_script" }
    })
}
