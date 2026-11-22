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
    let mut cmd = Command::new(media::ffmpeg_path());
    cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"]);
    cmd
}

fn run(cmd: &mut Command) -> Vec<u8> {
    let output = cmd.output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    output.stdout
}

fn preview(project: &Project) -> Vec<u8> {
    let job = render::prepare(project, RenderTarget::Preview { width: 64, height: 64 }, false).unwrap();
    let mut cmd = ffmpeg();
    render::add_inputs(&mut cmd, project);
    run(cmd.arg(crate::media::graph_file_option()).arg(&job.script)
        .args(["-map", "[vout]", "-an", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"]))
}

#[test]
#[ignore = "requires FFmpeg with libass"]
fn styled_caption_and_panel_render_with_special_characters_in_job_path() {
    let mut project = Project {
        fps: 24.0, export_width: 320, export_height: 180, ..Default::default()
    };
    project.lyrics.push(crate::model::Lyric {
        start: 0.0, end: 1.0, text: "test".into(), color: None,
        confidence: None, look: None, look_overrides: Default::default(), keyframes: Vec::new(),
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
            start: 0.0, end: 1.0, text: "Custom".into(), confidence: None,
            color: None, keyframes: Vec::new(), look: Some(look),
            look_overrides: StyleOverrides { uppercase: Some(true), ..Default::default() },
        },
        Lyric {
            start: 1.0, end: 2.0, text: "Main".into(), confidence: None,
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
        let mut first=None;
        loop {
            if let Some(err)=player.error(){panic!("{err}");}
            if let Some(frame)=player.latest(){
                assert_eq!(frame.rgb.len(),960*540*3);
                if !playing || first.as_ref().is_some_and(|rgb| *rgb!=frame.rgb) {break;}
                first=Some(frame.rgb);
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
    p.lyrics.push(crate::model::Lyric { start:0.0, end:1.0, text:"Caption".into(), color:None, confidence:None, look: None, look_overrides: Default::default(), keyframes:vec![] });
    let p: Project = serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap();
    assert_eq!(p.images.len(),1);
    assert_eq!(p.lyrics.len(),1);
    assert_eq!(colors(&preview(&p)),b"RRRRRRRRRR");
    let out=temp.0.join("muted.mp4");
    encode(&p,&out);
    let pcm=run(ffmpeg().arg("-i").arg(&out).args(["-map","0:a","-f","s16le","-"]));
    assert!(pcm.len()>16000 && pcm.iter().all(|v| *v==0));
}
