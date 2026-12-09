//! Run with cargo test -- --ignored. These exercise the installed FFmpeg.
use crate::{legacy, media, model::Project, render::{self, RenderTarget}};
use std::{fs, path::{Path, PathBuf}, process::Command};

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("sl_envy_{name}_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

fn ffmpeg() -> Command {
    let mut cmd = media::background_ffmpeg();
    cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"]);
    cmd
}

fn run(cmd: &mut Command) -> Vec<u8> {
    let output = cmd.output().unwrap();
    assert!(output.status.success(), "{cmd:?} exited {}: {}", output.status, String::from_utf8_lossy(&output.stderr));
    output.stdout
}

fn preview(project: &Project) -> Vec<u8> {
    frames(project, RenderTarget::Preview { width: 64, height: 64 })
}

fn frames(project: &Project, target: RenderTarget) -> Vec<u8> {
    let job = render::prepare(project, target, false).unwrap();
    let mut cmd = ffmpeg();
    render::add_inputs(&mut cmd, project);
    run(cmd.arg(crate::media::graph_file_option()).arg(&job.script)
        .args(["-map", "[vout]", "-an", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"]))
}

#[test]
#[ignore = "requires FFmpeg with libass"]
fn lyric_shading_and_moving_foreground_survive_export() {
    use crate::model::{ChromaKey, ForegroundMask, LyricFill};
    let dir=TempDir::new("lyric_shading");
    let fg=dir.0.join("subject.mkv");
    let fill=dir.0.join("moving fill.mkv");
    run(ffmpeg().args(["-f","lavfi","-i","color=lime:s=320x180:r=10:d=1","-c:v","ffv1"]).arg(&fg));
    run(ffmpeg().args(["-f","lavfi","-i","color=red:s=320x180:r=10:d=0.5",
        "-f","lavfi","-i","color=blue:s=320x180:r=10:d=0.5","-filter_complex","concat=n=2:v=1:a=0","-c:v","ffv1"]).arg(&fill));
    let mut p=Project {export_width:320,export_height:180,fps:10.,..Default::default()};
    let mut clip=media::probe(&fg).unwrap();
    clip.chroma_key=Some(ChromaKey{use_color:false,mask:Some(ForegroundMask{start:[0.,0.,0.5,1.],
        end:Some([0.5,0.,1.,1.]),feather:0.,..Default::default()}),..Default::default()});
    p.clips.push(clip);
    p.lyrics=serde_json::from_str(r#"[{"start":0,"end":1,"text":"MMMMMMM"}]"#).unwrap();
    p.style.size=48.;p.style.behind_subject=true;
    let check=|data:&[u8], frame:usize, left:bool, channel:usize| {
        let pixels=&data[frame*320*180*3..(frame+1)*320*180*3];
        pixels.chunks_exact(3).enumerate().filter(|(i,c)| (*i%320<160)==left &&
            c[channel]>90 && c[1]<60).count()
    };
    for fill_mode in [LyricFill::Gradient([255,0,0],[0,0,255]),LyricFill::Video(fill)] {
        p.style.fill=fill_mode;
        let project:Project=serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap();
        let mp4=dir.0.join("lyrics.mp4");
        encode(&project,&mp4);
        let exported=run(ffmpeg().arg("-i").arg(mp4).args(["-map","0:v","-f","rawvideo","-pix_fmt","rgb24","-"]));
        let still=frames(&project,RenderTarget::Preview{width:320,height:180});
        let live=frames(&project,RenderTarget::LivePreview{width:320,height:180});
        for data in [&exported,&still,&live] {
            let (first,last)=if matches!(p.style.fill,LyricFill::Video(_)){(0,2)}else{(2,0)};
            assert!(check(data,0,false,first)>100,"missing right fill");
            assert!(check(data,0,true,first)<25,"foreground left failed");
            assert!(check(data,9,true,last)>100,"missing left fill");
            assert!(check(data,9,false,last)<25,"foreground right failed");
        }
    }
    p.clips[0].chroma_key.as_mut().unwrap().lyric_depth_only=true;
    let original=frames(&p,RenderTarget::Export);
    assert!(original[(10*320+300)*3+1]>220,"original background was removed");
    assert!(check(&original,0,false,0)>100 && check(&original,0,true,0)<25);
}

#[test]
#[ignore = "requires FFmpeg with libass"]
fn traced_foreground_moves_in_clip_time_and_combines_with_the_color_key() {
    use crate::model::{ChromaKey, ForegroundMask};
    let dir = TempDir::new("traced_foreground");
    let mut project = Project { fps: 10.0, export_width: 64, export_height: 64, ..Default::default() };
    for (name, source, start, track) in [
        ("back", "color=blue:s=64x64:r=10:d=1.4", 0.0, 1),
        ("front", "color=red:s=64x64:r=10:d=1,drawbox=x=8:y=16:w=8:h=8:c=lime:t=fill", 0.2, 0)
    ] {
        let path = dir.0.join(format!("{name}.mkv"));
        run(ffmpeg().args(["-f", "lavfi", "-i", source, "-c:v", "ffv1"]).arg(&path));
        let mut clip = media::probe(&path).unwrap();
        clip.timeline_start = Some(start);
        clip.track = track;
        project.clips.push(clip);
    }
    project.clips[1].chroma_key = Some(ChromaKey { use_color: false, mask: Some(ForegroundMask {
        start: [0.0, 0.125, 0.5, 0.875], end: Some([0.5, 0.25, 0.875, 0.75]), feather: 0.0,
        outline: vec![[0., 0.], [1., 0.], [0., 1.]],
    }), ..Default::default() });
    let output = dir.0.join("foreground.mp4");
    encode(&project, &output);
    let export = run(ffmpeg().arg("-i").arg(&output).args(["-map", "0:v", "-pix_fmt", "rgb24", "-f", "rawvideo", "-"]));
    let sample = |pixels: &[u8], frame: usize, x: usize, y: usize| {
        let offset = ((frame * 64 + y) * 64 + x) * 3;
        <[u8; 3]>::try_from(&pixels[offset..offset + 3]).unwrap()
    };
    let exact = preview(&project);
    let live = frames(&project, RenderTarget::LivePreview { width: 64, height: 64 });
    // These targets use different RGB chroma upsampling. Compare coverage and
    // opacity in the subject and background across the positioned clip.
    for (name, pixels) in [("export", &export), ("exact", &exact), ("live", &live)] {
        assert_eq!(pixels.len(), 14 * 64 * 64 * 3, "{name}");
        for (frame, x, y, channel) in [(1,4,20,2), (2,4,20,0), (2,12,20,1), (2,24,44,2),
            (7,24,24,0), (11,4,20,2), (11,36,24,0), (11,52,40,2), (12,36,24,2)] {
            let pixel = sample(pixels, frame, x, y);
            assert!(pixel[channel] > 235, "{name} frame {frame}, ({x},{y}) = {pixel:?}, wanted channel {channel}");
        }
    }
    let key = project.clips[1].chroma_key.as_mut().unwrap();
    key.use_color = true;
    key.algorithm = 0; // covers mask + key composition, not the choice of keyer
    let keyed = preview(&project);
    // The eight-pixel key patch is upsampled from 4:2:0 for the monitor.
    let hole = sample(&keyed, 2, 12, 20);
    assert!(hole[2] > 220 && hole[0] < 25 && hole[1] < 10, "keyed patch {hole:?}");
    assert!(sample(&keyed, 2, 4, 20)[0] > 235);
    let mask = project.clips[1].chroma_key.as_mut().unwrap().mask.as_mut().unwrap();
    mask.outline.clear();
    mask.feather = 0.15;
    mask.end = None;
    let feathered = preview(&project);
    let edge = sample(&feathered, 11, 31, 32);
    assert!(edge[0] > 45 && edge[2] > 45, "feathered edge = {edge:?}");
}

#[test]
#[ignore = "requires FFmpeg"]
fn clip_key_reveals_the_lower_track_and_preserves_the_subject() {
    let dir = TempDir::new("chroma_key");
    let mut project = Project { fps: 30.0, export_width: 64, export_height: 64, ..Default::default() };
    for (name, source) in [
        ("back", "color=blue:s=64x64:r=30:d=0.3"),
        ("front", "color=lime:s=96x64:r=30:d=0.3,drawbox=x=36:y=12:w=24:h=40:color=red:t=fill"),
    ] {
        let path = dir.0.join(format!("{name}.mkv"));
        run(ffmpeg().args(["-f", "lavfi", "-i", source, "-c:v", "ffv1"]).arg(&path));
        let mut clip = media::probe(&path).unwrap();
        clip.timeline_start = Some(0.0);
        project.clips.push(clip);
    }
    project.clips[0].track = 1;
    project.clips[1].chroma_key = Some(Default::default());
    let pixels = preview(&project);
    let pixel = |x: usize, y: usize| &pixels[(y * 64 + x) * 3..][..3];
    assert!(pixel(8, 32)[2] > 230, "keyed area {:?}", pixel(8, 32));
    assert!(pixel(8, 2)[2] > 230, "padding {:?}", pixel(8, 2));
    assert!(pixel(32, 32)[0] > 230, "subject {:?}", pixel(32, 32));
    project.clips.remove(0);
    let key = project.clips[0].chroma_key.as_mut().unwrap();
    key.spill = 0.45;
    key.matte_preview = true;
    let matte = preview(&project);
    let pixel = |x: usize, y: usize| matte[(y * 64 + x) * 3];
    assert!(pixel(8, 32) < 5 && pixel(32, 32) > 250);
}

#[test]
#[ignore = "requires FFmpeg"]
fn cinematic_bars_hold_the_boundary_frame_and_close_in_both_directions() {
    let dir = TempDir::new("cinema_boundary");
    let path = dir.0.join("white.mkv");
    run(ffmpeg().args(["-f", "lavfi", "-i", "color=white:s=64x64:r=60:d=1",
        "-c:v", "ffv1"]).arg(&path));
    let mut project = Project { fps: 60.0, export_width: 64, export_height: 64, ..Default::default() };
    project.clips.push(media::probe(&path).unwrap());
    project.bars.height_pct = 10.0;
    project.bars.start = 0.25;
    project.bars.end = 0.75;
    for mode in ["static", "close", "open"] {
        project.bars.mode = mode.into();
        let job = render::prepare(&project, RenderTarget::Export, false).unwrap();
        let mut command = ffmpeg();
        render::add_inputs(&mut command, &project);
        let pixels = run(command.arg(media::graph_file_option()).arg(&job.script)
            .args(["-map", "[vout]", "-an", "-pix_fmt", "rgb24", "-f", "rawvideo", "-"]));
        let pixel = |frame: usize, y: usize| pixels[((frame * 64 + y) * 64 + 32) * 3];
        assert!(pixel(14, 0) > 250 && pixel(15, 0) < 5 && pixel(44, 0) < 5 && pixel(45, 0) > 250, "{mode}");
        assert_eq!(pixel(15, 32) < 5, mode == "open");
        assert_eq!(pixel(44, 32) < 5, mode == "close");
    }
}

#[test]
#[ignore = "requires FFmpeg"]
fn motion_blur_clears_its_history_at_clip_boundaries() {
    let dir = TempDir::new("shutter_cut");
    let mut project = Project {
        fps: 30.0, export_width: 64, export_height: 64, motion_blur: true,
        shutter_angle: Some(650.0), motion_samples: 7, ..Default::default()
    };
    for color in ["black", "white"] {
        let clip = dir.0.join(format!("{color}.mkv"));
        run(ffmpeg().args(["-f", "lavfi", "-i", &format!("color={color}:size=64x64:rate=30:d=1"),
            "-c:v", "ffv1"]).arg(&clip));
        project.clips.push(media::probe(&clip).unwrap());
    }
    for positioned in [false, true] {
        if positioned {
            project.clips[0].timeline_start = Some(0.0);
            project.clips[1].timeline_start = Some(1.0);
        }
        let frames = preview(&project);
        let pixel = |frame: usize| frames[frame * 64 * 64 * 3];
        assert!(pixel(29) < 4 && pixel(30) > 251, "dirty cut at frame 30: {}", pixel(30));
    }
}

#[test]
#[ignore = "requires FFmpeg with libass"]
fn styled_caption_and_panel_render_with_special_characters_in_job_path() {
    let mut project = Project {
        fps: 24.0, export_width: 320, export_height: 180, ..Default::default()
    };
    project.lyrics.push(crate::model::Lyric {
        start: 0.0, end: 1.0, text: "test".into(), color: None,
        confidence: None, reviewed: false, look: None, look_overrides: Default::default(), keyframes: Vec::new(),
    });
    project.style.bold = false;
    project.style.italic = true;
    project.style.uppercase = true;
    project.style.outline_enabled = false;
    project.style.white_text = false;
    project.style.white_panel = true;
    project.style.panel_opacity = 100.0;
    let target = RenderTarget::Preview { width: 320, height: 180 };
    let job = render::prepare(&project, target, false).unwrap();
    let special = job.directory.join("Editor's [captions], v1;");
    fs::create_dir(&special).unwrap();
    fs::rename(job.directory.join("fonts"), special.join("fonts")).unwrap();
    let captions = special.join("Lyrics's captions.ass");
    fs::rename(job.directory.join("captions.ass"), &captions).unwrap();
    let script = fs::read_to_string(&captions).unwrap();
    // The shadow colour follows the shadow opacity (60% by default, alpha 0x66).
    assert!(script.contains("&H66000000,0,-1,"));
    assert!(script.contains("{}TEST"));
    let graph = render::build_graph(&project, Some(&captions), target, false).unwrap();
    fs::write(&job.script, graph).unwrap();
    let image = run(ffmpeg().arg(media::graph_file_option()).arg(&job.script)
        .args(["-map", "[vout]", "-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"]));
    let rgb = |x: usize, y: usize| &image[(y * 320 + x) * 3..][..3];
    assert!(rgb(60, 80).iter().all(|c| *c > 240), "panel is missing");
    assert!(rgb(0, 0).iter().all(|c| *c < 10), "panel covered the full frame");
    let glyph_pixels = (60..120).flat_map(|y| (86..234).map(move |x| (x, y)))
        .filter(|&(x, y)| rgb(x, y)[0] < 40).count();
    assert!(glyph_pixels > 100, "caption is missing from the panel");
}

#[test]
#[ignore = "requires FFmpeg with libass"]
fn reusable_looks_render_different_faces_and_a_fading_caption_card() {
    use crate::model::{Lyric, StyleOverrides};
    let mut project = Project {
        fps: 30.0, export_width: 320, export_height: 180, ..Default::default()
    };
    project.style.size = 36.0;
    project.style.text_color = "#ffee00".into();
    project.style.caption_card = true;
    project.style.panel_color = "#2060dd".into();
    project.style.panel_opacity = 95.0;
    let look = project.add_text_look();
    let settings = &mut project.text_looks[look].settings;
    settings.bold = Some(false);
    settings.italic = Some(true);
    settings.text_color = Some("#ff2222".into());
    settings.fade_ms = Some(120);

    project.lyrics = vec![
        Lyric {
            start: 0.0, end: 1.0, text: "Custom".into(), confidence: None, reviewed: false,
            color: None, keyframes: Vec::new(), look: Some(look),
            look_overrides: StyleOverrides { uppercase: Some(true), ..Default::default() },
        },
        Lyric {
            start: 1.0, end: 2.0, text: "Main".into(), confidence: None, reviewed: false,
            color: None, keyframes: Vec::new(), look: None,
            look_overrides: StyleOverrides::default(),
        },
    ];

    for target in [RenderTarget::Export, RenderTarget::Preview { width: 320, height: 180 }] {
        let job = render::prepare(&project, target, false).unwrap();
        let fonts = job.directory.join("fonts");
        assert!(fonts.join("LiberationSans-Bold.ttf").is_file());
        assert!(fonts.join("LiberationSans-Italic.ttf").is_file());
        let frames = run(ffmpeg().arg(media::graph_file_option()).arg(&job.script)
            .args(["-map", "[vout]", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"]));
        let frame = |index: usize| &frames[index * (320 * 180 * 3)..(index + 1) * (320 * 180 * 3)];
        let red = |pixels: &[u8]| pixels.chunks_exact(3)
            .filter(|p| p[0] > 190 && p[1] < 80 && p[2] < 80).count();
        let blue = |pixels: &[u8]| pixels.chunks_exact(3)
            .filter(|p| p[0] < 90 && p[1] < 145 && p[2] > 155).count();
        let yellow = |pixels: &[u8]| pixels.chunks_exact(3)
            .filter(|p| p[0] > 190 && p[1] > 175 && p[2] < 85).count();
        assert_eq!(blue(frame(0)), 0, "the caption card should fade in");
        assert!(red(frame(12)) > 100 && blue(frame(12)) > 400, "custom look or tight box missing");
        assert!(red(frame(29)) > 100, "fadeout should not dim a back-to-back caption");
        assert!(yellow(frame(45)) > 100 && blue(frame(45)) > 400, "main caption or shared card missing");
        assert_eq!(red(frame(45)), 0, "custom look bled into the main cue");
    }
}

fn encode(project: &Project, path: &Path) {
    let (tx, rx) = std::sync::mpsc::channel();
    crate::export::start_export(crate::export::ExportRequest { project: project.clone(), path: path.to_owned(), hardware: false, settings: Default::default() }, tx);
    for event in rx {
        match event {
            crate::export::ExportEvent::Error(error) => panic!("{error}"),
            crate::export::ExportEvent::Done(output) => { assert_eq!(output, path); return; }
            _ => {}
        }
    }
    panic!("export worker exited before completion");
}

fn colors(frames: &[u8]) -> Vec<u8> {
    frames.chunks_exact(64 * 64 * 3).map(|frame| {
        let center = (32 * 64 + 32) * 3;
        let p = &frame[center..center + 3];
        if p[0] > 180 && p[2] < 40 { b'R' }
        else if p[2] > 180 && p[0] < 40 { b'B' }
        else if p.iter().all(|c| *c < 20) { b'.' } else { b'?' }
    }).collect()
}

#[test]
#[ignore = "requires FFmpeg with libx264 and AAC"]
fn layered_export_and_preview_show_the_same_timeline() {
    let temp = TempDir::new("positioned_test");
    let mut project = Project { fps: 10.0, export_width: 64, export_height: 64, ..Default::default() };
    for (name, start, end, track) in [("red", 0.2, 1.0, 1), ("blue", 0.4, 0.3, 0)] {
        let path = temp.0.join(format!("{name}.mkv"));
        run(ffmpeg().args(["-f", "lavfi", "-i", &format!("color={name}:s=64x64:r=10:d=1"),
            "-f", "lavfi", "-i", "sine=frequency=500:duration=1", "-c:v", "ffv1", "-c:a", "pcm_s16le"]).arg(&path));
        let mut clip = media::probe(&path).unwrap();
        clip.source_end = end;
        clip.timeline_start = Some(start);
        clip.track = track;
        clip.muted = track == 0;
        project.clips.push(clip);
    }
    let expected = b"..RRBBBRRRRR";
    assert_eq!(colors(&preview(&project)), expected);
    let out = temp.0.join("output.mp4");
    encode(&project, &out);
    let exported = run(ffmpeg().arg("-i").arg(&out).args(["-map", "0:v", "-pix_fmt", "rgb24", "-f", "rawvideo", "-"]));
    assert_eq!(colors(&exported), expected);
    let sound = run(ffmpeg().arg("-i").arg(&out).args(["-map", "0:a", "-ac", "1", "-ar", "48000", "-f", "s16le", "-"]));
    let samples: Vec<_> = sound.chunks_exact(2).map(|p| i16::from_le_bytes([p[0], p[1]]) as f64).collect();
    let rms = |start: usize| (samples[start..start + 2400].iter().map(|s| s*s).sum::<f64>() / 2400.0).sqrt();
    assert!(rms(0) < 5.0 && rms(14400) > 500.0);
    assert!(rms(24000) < 5.0 && rms(43200) > 500.0);
}

#[test]
#[ignore = "requires FFmpeg with libass, libx264 and AAC"]
fn fixture_without_video_exports_four_seconds() {
    let temp = TempDir::new("legacy_export_test");
    let fixture = temp.0.join("source.lyricsproj");
    fs::write(&fixture, include_bytes!("../tests/fixtures/legacy_text_image.lyricsproj")).unwrap();
    let mut project = legacy::import(&fixture).unwrap().project;
    project.export_width = 64;
    project.export_height = 64;
    project.fps = 10.0;
    project.style.size = 10.0;
    let frames = preview(&project);
    assert_eq!(frames.len(), 40 * 64 * 64 * 3);
    assert!(frames.chunks_exact(64*64*3).nth(20).unwrap().iter().any(|v| *v > 100));
    let path = temp.0.join("fixture.mp4");
    encode(&project, &path);
    assert_eq!(media::probe(&path).unwrap().source_duration(), 4.0);
}

#[test]
#[ignore = "requires FFmpeg with libx264 and AAC"]
fn image_rotation_and_fades_survive_project_round_trip() {
    let temp = TempDir::new("image_look");
    let path = temp.0.join("wide.ppm");
    let mut pixels = b"P6\n16 4\n255\n".to_vec();
    for _ in 0..64 { pixels.extend([255, 0, 0]); }
    fs::write(&path, pixels).unwrap();
    let mut project = Project { fps: 10.0, export_width: 64, export_height: 64, ..Default::default() };
    project.images.push(crate::model::ImageOverlay {
        path, start: 0.2, end: 2.2, width_pct: 50.0, rotation: 90.0, fade_ms: 400.0,
        ..Default::default()
    });
    let restored = serde_json::from_slice(&serde_json::to_vec(&project).unwrap()).unwrap();
    let out = temp.0.join("rotated.mp4");
    encode(&restored,&out);
    let encoded = run(ffmpeg().arg("-i").arg(out).args(["-map","0:v","-pix_fmt","rgb24","-f","rawvideo","-"]));
    for frames in [preview(&restored),encoded] {
        let red = |frame: usize,x: usize,y: usize| frames[3*(frame*4096+y*64+x)];
        assert!(red(2,32,32)<25 && red(4,32,32)>75 && red(4,32,32)<185);
        assert!(red(9,32,21)>195 && red(9,21,32)<25);
        assert!(red(20,32,32)>75 && red(20,32,32)<185);
    }
    project.images[0].rotation=0.0;
    project.images[0].blur=2.0;
    project.images[0].keyframes=vec![
        crate::model::ImageKeyframe {width_pct:50.0,..Default::default()},
        crate::model::ImageKeyframe {time:1.0,width_pct:50.0,rotation_offset:90.0,..Default::default()}];
    let frames=preview(&project);
    assert!(frames[3*(15*4096+21*64+32)]>195);
}

#[test]
#[ignore = "requires FFmpeg"]
fn local_slow_motion_keeps_audio_and_output_duration() {
    let temp=TempDir::new("local_slow");
    let path=temp.0.join("source.mkv");
    run(ffmpeg().args(["-f","lavfi","-i","testsrc2=size=64x64:rate=10:duration=3","-f","lavfi","-i",
        "sine=frequency=440:duration=3","-c:v","ffv1","-c:a","pcm_s16le"]).arg(&path));
    let mut project=Project {fps:10.0, export_width:64, export_height:64,..Default::default()};
    project.clips.push(media::probe(&path).unwrap());
    let original=preview(&project);
    let audio=render::build_audio_graph(&project).unwrap();
    project.slows.push(crate::slow::Range { start:0.5,end:1.5,speed:0.5 });
    for mode in ["frames","blend","flow"] {
        project.slow_mode=mode.into();
        let frames=preview(&project);
        let frame_size=64*64*3;
        assert_eq!(frames.len(),30*frame_size,"{mode}");
        assert_eq!(&frames[..5*frame_size],&original[..5*frame_size]);
        assert_eq!(&frames[15*frame_size..],&original[10*frame_size..25*frame_size],"{mode}");
        assert_eq!(audio,render::build_audio_graph(&project).unwrap());
    }
}

#[test]
#[ignore = "requires FFmpeg"]
fn playback_opens_clip_and_delivers_frames_and_audio() {
    use std::time::{Duration,Instant};
    let temp=TempDir::new("playback");
    let path=if let Some(file)=std::env::var_os("SL_ENVY_PLAYBACK_SAMPLE") {
        PathBuf::from(file)
    } else {
        let file=temp.0.join("sample.mp4");
        run(ffmpeg().args(["-f","lavfi","-i","testsrc2=s=128x72:r=30","-f","lavfi","-i","sine=frequency=500","-t","1","-c:v","libx264","-c:a","aac"]).arg(&file));
        file
    };
    let clip=media::probe(&path).unwrap();
    let project=Project {fps:clip.fps.clamp(24.0,240.0),clips:vec![clip],..Default::default()};
    let ctx=eframe::egui::Context::default();
    let player=crate::player::VideoPlayer::new();
    use crate::audio::AudioUi;
    let mut audio=crate::audio::AudioPreview::new();
    audio.refresh(&project,&ctx);
    let deadline=Instant::now()+Duration::from_secs(60);
    while !audio.ready(){
        if let Some(err)=audio.poll(){panic!("{err}");}
        assert!(Instant::now()<deadline,"audio startup timeout");
        std::thread::sleep(Duration::from_millis(10));
    }
    for playing in [false,true] {
        player.request(ctx.clone(),project.clone(),0.0,playing,false);
        let mut first:Option<std::sync::Arc<eframe::egui::ColorImage>>=None;
        loop {
            if let Some(err)=player.error(){panic!("{err}");}
            if let Some(frame)=player.latest(){
                if frame.complete {
                    let expected = if playing { crate::player::preview_dimensions(&project,false) } else { (1920,1080) };
                    assert_eq!((frame.image.width(),frame.image.height()), expected);
                }
                assert_eq!(frame.image.pixels.len(),frame.image.width()*frame.image.height());
                if !playing || first.as_ref().is_some_and(|image| image.pixels!=frame.image.pixels) {break;}
                first=Some(frame.image);
            }
            assert!(Instant::now()<deadline,"timed out waiting for changing video frames");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

#[test]
#[ignore = "requires FFmpeg with libx264 and AAC"]
fn track_switches_survive_save_and_control_preview_and_export() {
    let temp = TempDir::new("track_visibility");
    let path = temp.0.join("red.mp4");
    run(ffmpeg().args(["-f","lavfi","-i","color=red:s=64x64:r=10:d=1",
        "-f","lavfi","-i","sine=frequency=400:duration=1","-c:v","libx264","-c:a","aac"]).arg(&path));
    let mut p = Project { fps:10.0, export_width:64, export_height:64, ..Default::default() };
    p.clips.push(media::probe(&path).unwrap());
    p.show_video = false;
    assert_eq!(colors(&preview(&p)), b"..........");
    assert!(render::prepare(&p, RenderTarget::Export, true).is_err());
    p.show_video = true;
    p.mute_video = true;
    p.song = Some(temp.0.join("offline-song.mp3"));
    p.mute_audio = true;
    p.show_images = false;
    p.images.push(crate::model::ImageOverlay { path:temp.0.join("offline-image.png"), start:0.0, end:1.0, ..Default::default() });
    p.show_lyrics = false;
    p.lyrics.push(crate::model::Lyric { start:0.0, end:1.0, text:"Caption".into(), color:None, confidence:None, reviewed: false, look: None, look_overrides: Default::default(), keyframes:vec![] });
    let p: Project = serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap();
    assert_eq!(p.images.len(),1);
    assert_eq!(p.lyrics.len(),1);
    assert_eq!(colors(&preview(&p)),b"RRRRRRRRRR");
    let out=temp.0.join("muted.mp4");
    encode(&p,&out);
    let pcm=run(ffmpeg().arg("-i").arg(&out).args(["-map","0:a","-f","s16le","-"]));
    assert!(pcm.len()>16000 && pcm.iter().all(|v| *v==0));
}


#[test]
#[ignore = "requires FFmpeg"]
fn last_media_end_and_multiple_cinema_ranges_match_preview_and_export() {
    let temp=TempDir::new("audio_end_cinema");
    let video=temp.0.join("red.mkv");
    let sound=temp.0.join("music.wav");
    run(ffmpeg().args(["-f","lavfi","-i","color=red:s=64x64:r=10:d=2","-c:v","ffv1"]).arg(&video));
    run(ffmpeg().args(["-f","lavfi","-i","sine=frequency=400:duration=3","-c:a","pcm_s16le"]).arg(&sound));
    let mut p=Project {fps:10.0,export_width:64,export_height:64,..Default::default()};
    p.clips.push(media::probe(&video).unwrap());
    p.audio_tracks.push(crate::model::AudioTrack {
        path:sound.clone(),length:1.0,..Default::default()
    });
    assert_eq!(p.duration(),2.0);
    let output=temp.0.join("short.mp4");
    encode(&p,&output);
    let duration=media::probe(&output).unwrap().source_end;
    assert!((duration-2.0).abs()<0.03,"output duration {duration}");
    assert_eq!(preview(&p).len(),20*64*64*3);

    p.audio_tracks[0].length=3.0;
    p.bars=crate::model::CinematicBars {
        height_pct:12.0,start:0.2,end:0.7,..Default::default()
    };
    p.cinematic_bars.push(crate::model::CinematicBars {
        height_pct:20.0,start:1.1,end:1.7,..Default::default()
    });
    let pixels=preview(&p);
    assert_eq!(pixels.len(),30*64*64*3);
    let output=temp.0.join("long.mp4");
    encode(&p,&output);
    assert!((media::probe(&output).unwrap().source_end-3.0).abs()<0.03);
    let exported=run(ffmpeg().arg("-i").arg(&output)
        .args(["-an","-f","rawvideo","-pix_fmt","rgb24","-"]));
    let red_top=|image:&[u8],frame:usize| image[frame*64*64*3+32*3]>160;
    for frames in [&pixels[..],&exported[..]] {
        assert!(red_top(frames,1));
        assert!(!red_top(frames,4));
        assert!(red_top(frames,9));
        assert!(!red_top(frames,14));
        assert!(red_top(frames,19));
        assert!(!red_top(frames,25),"video tail should be black until audio ends");
    }
}


#[test]
#[ignore = "requires FFmpeg"]
fn music_ducks_under_dialogue_ranges() {
    let dir = TempDir::new("ducking");
    let music = dir.0.join("tone.wav");
    run(ffmpeg().args(["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=6"]).arg(&music));
    let mut project = Project::default();
    project.audio_tracks.push(crate::model::AudioTrack { path: music, name: "tone".into(), length: 6.0, volume: 1.0, ..Default::default() });
    project.ducking = crate::model::Ducking { enabled: true, level: 0.25, ramp: 0.1, ranges: vec![[2.0, 4.0]] };
    let job = render::prepare_audio(&project).unwrap();
    let mut cmd = ffmpeg();
    render::add_audio_inputs(&mut cmd, &project);
    let pcm = run(cmd.arg(crate::media::graph_file_option()).arg(&job.script)
        .args(["-map", "[aout]", "-ac", "1", "-ar", "48000", "-f", "f32le", "-"]));
    let samples: Vec<f32> = pcm.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
    let rms = |a: f64, b: f64| {
        let part = &samples[(a * 48000.0) as usize..(b * 48000.0) as usize];
        (part.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>() / part.len() as f64).sqrt()
    };
    let (open, dipped) = (rms(0.5, 1.5), rms(2.5, 3.5));
    let ratio = dipped / open;
    assert!((0.2..0.3).contains(&ratio), "music level under dialogue was {ratio:.3} of normal");
}
/// Renders one still per text effect preset, plus neon edges, a look and an
/// impact, into SL_ENVY_FX_OUT (or a temp folder) for a visual check.
#[test]
#[ignore = "requires FFmpeg with libass"]
fn text_effects_and_new_video_effects_render() {
    let dir = TempDir::new("fx_showcase");
    let out = std::env::var_os("SL_ENVY_FX_OUT").map(PathBuf::from).unwrap_or_else(|| dir.0.clone());
    fs::create_dir_all(&out).unwrap();
    let clip_path = dir.0.join("clip.mp4");
    run(ffmpeg().args(["-f", "lavfi", "-i", "testsrc2=size=640x360:rate=24:d=3", "-pix_fmt", "yuv420p", "-c:v", "libx264", "-preset", "ultrafast"]).arg(&clip_path));
    let base = || {
        let mut p = Project { fps: 24.0, export_width: 640, export_height: 360, ..Default::default() };
        p.clips.push(crate::model::Clip { path: clip_path.clone(), name: "clip".into(), source_start: 0.0, source_end: 3.0,
            media_duration: Some(3.0), chroma_key: None, fps: 24.0, width: 640, height: 360, has_audio: false,
            timeline_start: None, track: 0, uid: 1, timeline_color: None, fade_in: 0.0, fade_out: 0.0, speed: 1.0, muted: false });
        p.lyrics.push(crate::model::Lyric { start: 0.2, end: 2.8, text: "NEVER GIVE UP".into(), color: None, confidence: None,
            reviewed: false, look: None, look_overrides: Default::default(), keyframes: Vec::new() });
        p.style.size = 64.0;
        p.style.vertical = Some(crate::model::VerticalPosition::Middle);
        p
    };
    let still = |project: &Project, name: &str, at: f64| {
        let target = RenderTarget::Preview { width: 640, height: 360 };
        let job = render::prepare(project, target, false).unwrap();
        let mut cmd = ffmpeg();
        render::add_inputs(&mut cmd, project);
        let path = out.join(format!("{name}.png"));
        run(cmd.arg(media::graph_file_option()).arg(&job.script).args(["-map", "[vout]", "-ss", &format!("{at}"), "-frames:v", "1"]).arg(&path));
        assert!(fs::metadata(&path).unwrap().len() > 1000, "{name} rendered nothing");
    };
    for preset in crate::model::TEXT_FX_PRESETS.iter().filter(|p| **p != "Clear effects") {
        let mut p = base();
        p.style.apply_text_fx(preset);
        still(&p, &format!("text-{}", preset.to_lowercase().replace(' ', "-")), 1.4);
    }
    let mut p = base();
    p.style.apply_text_fx("Word pop");
    still(&p, "text-word-pop-early", 0.7);
    let mut p = base();
    p.lyrics.clear();
    p.video_effects.edge_outline = true;
    still(&p, "video-neon-edges", 1.0);
    for look in crate::effects::LOOKS {
        let mut p = base();
        p.lyrics.clear();
        p.video_effects.apply_look(look);
        still(&p, &format!("look-{}", look.to_lowercase().replace([' ', '&'], "-")), 1.0);
    }
    let mut p = base();
    p.lyrics.clear();
    p.adjustments.push(crate::effects::Adjustment::impact("Impact hit", 0.9).unwrap());
    still(&p, "impact-hit", 1.0);
    assert!(crate::slow::velocity_ramp(&mut p, 1.5));
    still(&p, "velocity-ramp", 1.5);
}