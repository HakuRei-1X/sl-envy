//! Native preview of the SAME finished pixels used by MP4 export.
//! FFmpeg uses the shared render graph, then converts and downscales the
//! master frames for display. Eligible seeks skip rendering discarded frames.
use crate::{media::background_ffmpeg, model::Project, render};
use eframe::egui::ColorImage;
use std::{borrow::Cow, collections::VecDeque, io::{Read,Seek,SeekFrom}, path::{Path, PathBuf},
    process::{Child, ChildStdout, Command, Stdio}, sync::{atomic::{AtomicU64,Ordering},
    mpsc::{self,Receiver}, Arc,Mutex,Condvar}, thread, time::{Duration,Instant,SystemTime}};

/// Highest frame rate the live preview renders and displays.
pub(crate) const PREVIEW_MAX_FPS: f64 = 60.0;

#[cfg(windows)]
#[link(name="winmm")]
extern "system" {
    fn timeBeginPeriod(period:u32)->u32;
    fn timeEndPeriod(period:u32)->u32;
}

struct PlaybackTimer {
    #[cfg(windows)]
    active: bool,
}

impl PlaybackTimer {
    fn new()->Self {
        Self { #[cfg(windows)] active:unsafe {timeBeginPeriod(1)==0} }
    }
}

impl Drop for PlaybackTimer {
    fn drop(&mut self) {
        #[cfg(windows)]
        if self.active {unsafe {timeEndPeriod(1)};}
    }
}

pub(crate) fn preview_dimensions(project: &Project, lite: bool) -> (usize, usize) {
    let bounds = if lite { (640.0, 360.0) }
        else if project.fps > 120.0 { (1280.0, 720.0) }
        else { (1920.0, 1080.0) };
    fit_preview(project, bounds)
}

fn live_dimensions(project: &Project, lite: bool, panel: Option<[usize; 2]>) -> (usize, usize) {
    let (width, height) = preview_dimensions(project, lite);
    if lite { return (width, height); }
    let Some([panel_width, panel_height]) = panel else { return (width, height); };
    // Keep enough detail for the normal monitor and for opening Focus during playback.
    let (min_width, min_height) = fit_preview(project, (1280.0, 720.0));
    let (limit_width, limit_height) = (panel_width.max(min_width).min(width), panel_height.max(min_height).min(height));
    let bounds = if width >= height { (limit_width, limit_height) } else { (limit_height, limit_width) };
    fit_preview(project, (bounds.0 as f64, bounds.1 as f64))
}

pub(crate) fn scrub_dimensions(project: &Project, lite: bool) -> (usize,usize) {
    fit_preview(project, if lite { (640.0, 360.0) } else { (960.0, 540.0) })
}

fn edit_size(project: &Project, panel: (usize, usize)) -> [usize; 2] {
    let (w, h) = scrub_dimensions(project, false);
    let factor = (panel.0 as f64 / w as f64).min(panel.1 as f64 / h as f64).min(1.0);
    [w, h].map(|n| ((n as f64 * factor / 2.0).round() as usize * 2).max(2))
}

pub(crate) fn still_dimensions(project: &Project, lite: bool, panel: Option<[usize; 2]>) -> (usize, usize) {
    if lite { return preview_dimensions(project, true); }
    let Some([w, h]) = panel else { return fit_preview(project, (2560.0, 1440.0)); };
    let (min_w, min_h) = fit_preview(project, (1280.0, 720.0));
    let (w, h) = (w.max(min_w), h.max(min_h));
    // Limit a single RGBA frame to half of the raw cache budget.
    let scale = (8_388_608.0 / (w as f64 * h as f64)).sqrt().min(1.0);
    let even = |n: usize| (n as f64 * scale / 2.0).floor() as usize * 2;
    (even(w).max(64), even(h).max(64))
}

fn fit_preview(project: &Project, (long, short): (f64, f64)) -> (usize, usize) {
    let (width, height) = (project.export_width.max(64), project.export_height.max(64));
    let (limit_w, limit_h) = if width >= height { (long, short) } else { (short, long) };
    let scale = (limit_w / f64::from(width)).min(limit_h / f64::from(height)).min(1.0);
    let even = |size| ((f64::from(size) * scale / 2.0).round() as usize * 2).max(64);
    (even(width), even(height))
}

fn preview_adjustments(project: &Project) -> impl Iterator<Item = &crate::effects::Adjustment> + Clone {
    project.adjustments.iter().filter(|adjustment| {
        project.show_adjustments && !adjustment.filters(project.export_width, project.export_height).is_empty()
    })
}

fn plain_video(project: &Project) -> bool {
    project.show_video && !project.motion_blur && project.slows.is_empty()
        && (!project.show_images || project.images.is_empty())
        && (!project.show_lyrics || project.lyrics.is_empty())
        && preview_adjustments(project).next().is_none()
        && project.cinema_layers().all(|bars| bars.range(project.duration()).is_none())
        && project.video_effects.filters(project.export_width, project.export_height).is_empty()
}

fn native_fit(project: &Project, clip: &crate::model::Clip) -> bool {
    (clip.width, clip.height) == (project.export_width, project.export_height)
        && clip.chroma_key.is_none()
        && clip.fade_in <= 0.01 && clip.fade_out <= 0.01
}

pub(crate) fn direct_source(project: &Project) -> Option<&crate::model::Clip> {
    let [clip] = project.clips.as_slice() else { return None; };
    let plain = project.export_width >= 64 && project.export_height >= 64
        && project.export_width % 2 == 0 && project.export_height % 2 == 0
        && project.fps.is_finite() && project.fps > 0.0 && project.fps <= 240.0
        && native_fit(project, clip)
        && project.duration() <= clip.duration()
        && clip.timeline_start.unwrap_or(0.0) == 0.0 && clip.effective_speed() == 1.0
        && plain_video(project);
    plain.then_some(clip)
}

#[cfg(windows)]
fn native_source(project: &Project, at: f64) -> Option<(&crate::model::Clip, f64)> {
    // Timed captions and images do not affect the underlying frame outside their range.
    let visible = |start: f64, end: f64| start - 0.02 <= at && at < end + 0.02;
    if !project.show_video || project.motion_blur || !project.slows.is_empty()
        || (project.show_images && project.images.iter().any(|image| visible(image.start,image.end)))
        || (project.show_lyrics && project.lyrics.iter().any(|line| visible(line.start,line.end)))
        || preview_adjustments(project).any(|adjustment| adjustment.filter_range()
            .is_some_and(|(start, end)| {
                // The graph rounds bounds to milliseconds and may display the next FPS tick.
                start - 0.0005 <= at + 1.0 / project.fps.max(1.0) && at <= end + 0.0005
            }))
        || project.cinema_layers().any(|bars| bars.range(project.duration()).is_some_and(|(a,b)| visible(a,b)))
        || !project.video_effects.filters(project.export_width, project.export_height).is_empty()
    {
        return None;
    }
    let (index, source_time) = project.clip_at(at)?;
    let clip = &project.clips[index];
    native_fit(project, clip).then_some((clip,source_time))
}

fn preview_key(project: &Project) -> Vec<u8> {
    let mut rendered = Cow::Borrowed(project);
    let adjustments = preview_adjustments(project);
    if !project.show_adjustments || adjustments.clone().count() != project.adjustments.len() {
        let rendered = rendered.to_mut();
        rendered.adjustments = adjustments.cloned().collect();
        rendered.show_adjustments = true;
    }
    let mut key = serde_json::to_vec(rendered.as_ref()).unwrap_or_default();
    for path in project.clips.iter().map(|clip| &clip.path)
        .chain(project.images.iter().map(|image| &image.path)) {
        if let Ok(metadata) = std::fs::metadata(path) {
            key.extend_from_slice(format!("{:?}:{}",metadata.modified(),metadata.len()).as_bytes());
        }
    }
    key
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameSource { Raw, Live, Proxy, Native, NativeCached, Draft, Edit }

#[derive(Clone, Copy, Default)]
struct FrameToken {
    generation: u64,
    draft: Option<u64>,
}

pub struct VideoFrame {
    token: FrameToken,
    pub source: FrameSource,
    pub complete: bool,
    pub timeline_time: f64,
    pub image: Arc<ColorImage>,
}

struct DragPreview {
    session: u64,
    project: Arc<Project>,
    last_target: f64,
    direction: std::cmp::Ordering,
}

struct DraftRequest {
    id: u64,
    serial: u64,
    at: f64,
    file: Option<Arc<crate::preview_proxy::ProxyFile>>,
    project: Option<Arc<Project>>,
    size: [usize; 2],
    dragging: bool,
    ctx: eframe::egui::Context,
}

enum DraftTask {
    Picture(DraftRequest),
    #[cfg(windows)]
    AdjustmentSource(AdjustmentSource),
    #[cfg(windows)]
    NeighborFrames(NeighborFrames),
}

#[cfg(windows)]
struct NeighborFrames {
    generation: u64,
    path: PathBuf,
    dimensions: [usize; 2],
    size: [usize; 2],
    times: Vec<(f64, f64)>,
}

#[cfg(windows)]
impl NeighborFrames {
    fn new(project: &Project, at: f64, lite: bool, generation: u64,
           proxy: Option<Arc<crate::preview_proxy::ProxyFile>>) -> Option<Self> {
        let fps = project.fps;
        // Still drafts follow the project frame grid, independent of the playback cap.
        if !fps.is_finite() || !(1.0..=240.0).contains(&fps) { return None; }
        let (center_clip, _) = native_source(project, at)?;
        let center = (at * fps).round() as i64;
        let times = [-2, -1, 1, 2].into_iter().filter_map(|offset| {
            let time = (center + offset) as f64 / fps;
            let (clip, source_time) = native_source(project, time)?;
            (std::ptr::eq(center_clip, clip) && !proxy.as_ref().is_some_and(|file| file.contains(time)))
                .then_some((time, source_time))
        }).collect::<Vec<_>>();
        if times.is_empty() { return None; }
        let (width, height) = scrub_dimensions(project, lite);
        Some(Self { generation, path: center_clip.path.clone(),
            dimensions: [center_clip.width as usize, center_clip.height as usize],
            size: [width, height], times })
    }
}

#[cfg(windows)]
struct AdjustmentSource {
    path: PathBuf,
    dimensions: [usize; 2],
    source_time: f64,
    token: FrameToken,
    at: f64,
    size: [usize; 2],
    layers: Option<Vec<crate::effects::Adjustment>>,
    ctx: eframe::egui::Context,
}

#[cfg(windows)]
impl AdjustmentSource {
    fn new(project: &Project, at: f64, size: [usize; 2], token: FrameToken,
           layers: Option<Vec<crate::effects::Adjustment>>, ctx: &eframe::egui::Context) -> Option<Self> {
        let frame = adjustment_frame(at, project.fps);
        let (index, source_time) = project.clip_at(frame)?;
        let clip = &project.clips[index];
        Some(Self {
            path: clip.path.clone(), dimensions: [clip.width as usize, clip.height as usize],
            source_time, token, at, size, layers, ctx: ctx.clone(),
        })
    }
}

struct EditDraft {
    token: FrameToken,
    at: f64,
    image: Arc<ColorImage>,
    layers: Vec<crate::effects::Adjustment>,
    size: [usize; 2],
    ctx: eframe::egui::Context,
}

#[derive(Default)]
struct FrameCache {
    key: Vec<u8>,
    frames: VecDeque<(f64, Arc<ColorImage>, FrameSource)>,
    native_neighbors: VecDeque<(f64, Arc<ColorImage>)>,
    bytes: usize,
    // Held independently so slider changes always sample the unadjusted picture.
    clean: Option<(f64, Arc<ColorImage>)>,
    adjustment_revision: Option<(Vec<u8>, Vec<crate::effects::Adjustment>)>,
}

impl FrameCache {
    fn revise(&mut self, project: &Project, key: Vec<u8>) {
        if self.key == key { return; }
        self.native_neighbors.clear();
        let revision = adjustment_revision(project, &key);
        match (&self.adjustment_revision, &revision) {
            (Some((previous_base, previous)), Some((base, next))) if previous_base == base => {
                let margin = 1.0 / project.fps.max(1.0) + 0.0005;
                self.frames.retain(|(time, _, _)| {
                    (0..previous.len().max(next.len())).all(|i| {
                        let a = previous.get(i);
                        let b = next.get(i);
                        a == b || !a.into_iter().chain(b).any(|layer| adjustment_touches(layer, *time, margin))
                    })
                });
                self.bytes = self.frames.iter().map(|(_, image, _)| image.pixels.len() * 4).sum();
            }
            _ => {
                self.frames.clear();
                self.bytes = 0;
                self.clean = None;
            }
        }
        self.key = key;
        self.adjustment_revision = revision;
    }

    fn remember_clean(&mut self, at: f64, fps: f64, image: &Arc<ColorImage>) {
        if self.adjustment_revision.as_ref().is_some_and(|(_, layers)| {
            !layers.iter().any(|layer| adjustment_touches(layer, at, 1.0 / fps.max(1.0) + 0.0005))
        }) && image.pixels.len() * 4 <= 32 * 1024 * 1024 {
            self.clean = Some((at, image.clone()));
        }
    }

    fn insert(&mut self, at: f64, image: Arc<ColorImage>, source: FrameSource) {
        self.bytes += image.pixels.len() * 4;
        self.frames.push_back((at, image, source));
        self.evict();
    }

    #[cfg(windows)]
    fn add_native_neighbor(&mut self, at: f64, image: Arc<ColorImage>) {
        self.native_neighbors.retain(|(stamp, _)| *stamp != at);
        if self.native_neighbors.len() == 4 { self.native_neighbors.pop_front(); }
        self.native_neighbors.push_back((at, image));
        self.evict();
    }

    fn evict(&mut self) {
        let reserved = self.clean.as_ref().map_or(0, |(_, image)| image.pixels.len() * 4);
        let neighbors = self.native_neighbors.iter().map(|(_, image)| image.pixels.len() * 4).sum::<usize>();
        // Leave room for the draft worker's three decoded proxy neighbors.
        while self.bytes + reserved + neighbors > 56 * 1024 * 1024 {
            let Some((_, old, _)) = self.frames.pop_front() else { break; };
            self.bytes -= old.pixels.len() * 4;
        }
    }

    fn get_native_neighbor(&self, at: f64, size: [usize; 2], fps: f64) -> Option<VideoFrame> {
        let time = (at * fps).round() / fps;
        let (_, image) = self.native_neighbors.iter()
            .find(|(stamp, image)| *stamp == time && image.size == size)?;
        Some(VideoFrame { token: FrameToken::default(), source: FrameSource::NativeCached,
            timeline_time: time, image: image.clone(), complete: false })
    }

    fn get(&self, at: f64, size: [usize;2], tolerance: f64) -> Option<VideoFrame> {
        let complete = |image: &ColorImage, source| {
            source == FrameSource::Raw && image.size[0] >= size[0] && image.size[1] >= size[1]
        };
        let (time, image, source) = self.frames.iter().rev()
            .filter(|(time, _, _)| (time-at).abs() <= tolerance)
            .min_by(|(a, ia, sa), (b, ib, sb)| {
                let rank = |image: &ColorImage, source| (!complete(image, source), image.size != size);
                rank(ia, *sa).cmp(&rank(ib, *sb)).then_with(|| (a-at).abs().total_cmp(&(b-at).abs()))
            })?;
        Some(VideoFrame { token: FrameToken::default(), source: *source, timeline_time: *time,
            image: image.clone(), complete: complete(image, *source) })
    }
}

fn adjustment_touches(layer: &crate::effects::Adjustment, at: f64, margin: f64) -> bool {
    layer.filter_range().is_some_and(|(start, end)| start - margin <= at && at <= end + margin)
}

#[cfg(windows)]
fn read_native_draft(platform: &crate::source_preview::MediaFoundation,
                     reader: &mut Option<(PathBuf, [usize; 2], Option<crate::source_preview::SourceReader>)>,
                     path: &Path, dimensions: [usize; 2], at: f64, size: [usize; 2],
                     cancelled: impl Fn() -> bool) -> Option<ColorImage> {
    if cancelled() { return None; }
    if reader.as_ref().is_none_or(|(file, raster, _)| file != path || *raster != dimensions) {
        *reader = Some((path.to_owned(), dimensions,
            crate::source_preview::SourceReader::open_draft(platform, path, dimensions, size).ok()));
    }
    let source = &mut reader.as_mut()?.2;
    let draft = source.as_mut()?;
    let nv12 = draft.uses_nv12();
    let picture = if draft.supports_size(size) { draft.frame(at, size, &cancelled) } else { None };
    if picture.is_some() || !nv12 || cancelled() { return picture; }
    // The actual sample can change format after opening, or a larger draft can be requested.
    *source = crate::source_preview::SourceReader::open(platform, path, dimensions).ok();
    source.as_mut()?.frame(at, size, cancelled)
}

fn adjustment_revision(project: &Project, key: &[u8]) -> Option<(Vec<u8>, Vec<crate::effects::Adjustment>)> {
    use crate::effects::Adjustment;
    let mut layers: Vec<_> = preview_adjustments(project).cloned().collect();
    if layers.iter().any(|a| [a.start, a.end, a.brightness, a.contrast, a.saturation, a.hue, a.blur]
        .iter().any(|v| !v.is_finite())) { return None; }

    let effects = &project.video_effects;
    if !(0.0..=20.0).contains(&effects.blur) || !(50.0..=200.0).contains(&effects.contrast)
        || !(0.0..=300.0).contains(&effects.saturation) || !(-180.0..=180.0).contains(&effects.hue)
    {
        return None;
    }
    let global_color = effects.contrast != 100.0 || effects.saturation != 100.0 || effects.hue.abs() > 0.5;
    let global_blur = effects.blur > 0.0;
    if layers.is_empty() && !global_blur && !global_color {
        return direct_source(project).is_some().then(|| (key.to_vec(), layers));
    }

    let mut base = project.clone();
    base.adjustments.clear();
    base.show_adjustments = true;
    base.video_effects.blur = 0.0;
    base.video_effects.contrast = 100.0;
    base.video_effects.saturation = 100.0;
    base.video_effects.hue = 0.0;
    direct_source(&base)?;

    // The composition applies project blur and color before the timed adjustments.
    let end = project.duration().max(1.0);
    if global_color {
        layers.insert(0, Adjustment { end, contrast: effects.contrast, saturation: effects.saturation,
            hue: if effects.hue.abs() > 0.5 { effects.hue } else { 0.0 }, ..Adjustment::default() });
    }
    if global_blur {
        layers.insert(0, Adjustment { end, blur: effects.blur, ..Adjustment::default() });
    }
    Some((preview_key(&base), layers))
}

fn adjustment_frame(at: f64, fps: f64) -> f64 {
    (at * fps - 0.000001).ceil() / fps
}

fn active_adjustments(layers: &[crate::effects::Adjustment], frame: f64) -> Vec<crate::effects::Adjustment> {
    layers.iter().filter(|layer| adjustment_touches(layer, frame, 0.0005)).cloned().collect()
}

fn adjustment_edit_picture(image: &ColorImage, layers: &[crate::effects::Adjustment],
                           size: [usize; 2]) -> Option<Arc<ColorImage>> {
    use image::{Rgba, RgbaImage};
    let [source_w, source_h] = image.size;
    let [w, h] = size;
    let mut picture = RgbaImage::from_raw(source_w as u32, source_h as u32,
        image.pixels.iter().flat_map(|color| color.to_array()).collect())?;
    if image.size != size {
        picture = image::imageops::thumbnail(&picture, w as u32, h as u32);
    }
    for layer in layers {
        // Approximate the YUV grade in RGB for interaction. Refinement uses FFmpeg's
        // color metadata, chroma subsampling, and exact filter parameters.
        if layer.brightness != 0.0 || layer.contrast != 100.0
            || layer.saturation != 100.0 || layer.hue != 0.0
        {
            let contrast = (layer.contrast / 100.0).clamp(0.0, 2.0) as f32;
            let brightness = (layer.brightness / 100.0).clamp(-1.0, 1.0) as f32 * 255.0;
            let saturation = (layer.saturation / 100.0).clamp(0.0, 3.0) as f32;
            let (sin, cos) = (layer.hue.clamp(-180.0, 180.0) as f32).to_radians().sin_cos();
            for pixel in picture.pixels_mut() {
                let [r, g, b, _] = pixel.0.map(f32::from);
                let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                let u = (b - luma) * (saturation / 1.8556);
                let v = (r - luma) * (saturation / 1.5748);
                let rotated_u = u * cos - v * sin;
                let rotated_v = u * sin + v * cos;
                let y = ((luma - 127.5) * contrast + 127.5 + brightness).clamp(0.0, 255.0);
                pixel.0 = [y + 1.5748 * rotated_v, y - 0.18732 * rotated_u - 0.46812 * rotated_v,
                    y + 1.8556 * rotated_u, 255.0].map(|v| v.round().clamp(0.0, 255.0) as u8);
            }
        }
        let sigma = layer.blur.clamp(0.0, 60.0) as f32 * h as f32 / 1080.0;
        if sigma > 0.01 { picture = image::imageops::fast_blur::<Rgba<u8>>(&picture, sigma); }
    }
    Some(Arc::new(ColorImage::from_rgba_unmultiplied([w, h], picture.as_raw())))
}

#[derive(Default)]
struct PlaybackState {
    paused: bool,
    live: bool,
    at: f64,
    fps: f64,
    size: (usize,usize),
    started: Option<Instant>,
    paused_at: Option<Instant>,
    refined: bool,
    origin: f64,
}

impl PlaybackState {
    fn proxy_time(&self) -> Option<f64> {
        let time = self.origin + self.started.map_or(0.0, |start| start.elapsed().as_secs_f64());
        // Audio can move the running clock backward. Hold the displayed frame until it catches up.
        (time >= self.at).then_some(time)
    }
}

type SourceIdentity = (PathBuf, SystemTime, u64);

pub struct VideoPlayer {
    drafts: Arc<Mutex<Option<DraftTask>>>,
    edits: Arc<Mutex<Option<EditDraft>>>,
    wake_edit: mpsc::SyncSender<()>,
    refine_target: Mutex<Option<f64>>,
    wake_draft: mpsc::SyncSender<()>,
    draft_session: AtomicU64,
    draft_serial: Arc<AtomicU64>,
    drag_project: Mutex<Option<DragPreview>>,
    proxy: crate::preview_proxy::PreviewProxy,
    frame: Arc<Mutex<Option<VideoFrame>>>,
    cache: Arc<Mutex<FrameCache>>,
    playback: Arc<(Mutex<PlaybackState>,Condvar)>,
    generation: Arc<AtomicU64>,
    active: Arc<Mutex<Option<(u64, Child)>>>,
    preview_origin: Arc<Mutex<Option<(SourceIdentity, Option<f64>)>>>,
    probe_warm: Arc<Mutex<Option<std::path::PathBuf>>>,
    startup_ms: Arc<AtomicU64>,
    error_tx: mpsc::Sender<(u64,String)>,
    error_rx: Receiver<(u64,String)>,
}

impl VideoPlayer {
    pub fn new() -> Self {
        let (error_tx,error_rx)=mpsc::channel();
        let drafts: Arc<Mutex<Option<DraftTask>>> = Arc::default();
        let requests = drafts.clone();
        let (wake_draft, wake) = mpsc::sync_channel(1);
        let frame = Arc::new(Mutex::new(None));
        let generation = Arc::new(AtomicU64::new(0));
        let output = frame.clone();
        let current = generation.clone();
        let draft_serial = Arc::new(AtomicU64::new(0));
        let newest = draft_serial.clone();
        let active = Arc::new(Mutex::new(None));
        let draft_child = active.clone();
        let edits: Arc<Mutex<Option<EditDraft>>> = Arc::default();
        let pending_edits = edits.clone();
        let (wake_edit, edit_wait) = mpsc::sync_channel(1);
        let edit_output = frame.clone();
        let edit_generation = generation.clone();
        let edit_serial = draft_serial.clone();
        let cache: Arc<Mutex<FrameCache>> = Arc::default();
        #[cfg(windows)]
        let (source_cache, source_edits, source_wake) = (cache.clone(), edits.clone(), wake_edit.clone());
        thread::spawn(move || {
            while edit_wait.recv().is_ok() {
                let Some(edit) = pending_edits.lock().unwrap().take() else { continue; };
                let current = || edit.token.generation == edit_generation.load(Ordering::SeqCst)
                    && edit.token.draft == Some(edit_serial.load(Ordering::SeqCst));
                if !current() { continue; }
                let Some(image) = adjustment_edit_picture(&edit.image, &edit.layers, edit.size) else { continue; };
                let mut frame = edit_output.lock().unwrap();
                if current() {
                    *frame = Some(VideoFrame { token: edit.token, source: FrameSource::Edit,
                        complete: false, timeline_time: edit.at, image });
                    edit.ctx.request_repaint();
                }
            }
        });
        thread::spawn(move || {
            #[cfg(windows)]
            let platform = crate::source_preview::MediaFoundation::init();
            #[cfg(windows)]
            let mut reader = None;
            let mut proxy_window = VecDeque::<(usize, Arc<ColorImage>)>::new();
            let mut proxy_origin = None::<(u64, std::sync::Weak<crate::preview_proxy::ProxyFile>, usize)>;
            while wake.recv().is_ok() {
                let Some(task) = requests.lock().unwrap().take() else { continue; };
                let request = match task {
                    DraftTask::Picture(request) => request,
                    #[cfg(windows)]
                    DraftTask::NeighborFrames(neighbors) => {
                        let Some(platform) = platform.as_ref() else { continue; };
                        let cancelled = || current.load(Ordering::SeqCst) != neighbors.generation
                            || requests.lock().unwrap().is_some();
                        for (time, source_time) in neighbors.times {
                            if cancelled() { break; }
                            let Some(image) = read_native_draft(platform, &mut reader, &neighbors.path,
                                neighbors.dimensions, source_time, neighbors.size, &cancelled)
                            else { break; };
                            let mut cache = source_cache.lock().unwrap();
                            if cancelled() { break; }
                            cache.add_native_neighbor(time, Arc::new(image));
                        }
                        continue;
                    }
                    #[cfg(windows)]
                    DraftTask::AdjustmentSource(source) => {
                        let is_current = || current.load(Ordering::SeqCst) == source.token.generation
                            && source.token.draft == Some(newest.load(Ordering::SeqCst));
                        if !is_current() { continue; }
                        let Some(platform) = platform.as_ref() else { continue; };
                        let Some(image) = read_native_draft(platform, &mut reader, &source.path,
                            source.dimensions, source.source_time, source.size, || !is_current())
                        else { continue; };
                        let image = Arc::new(image);
                        let mut cache = source_cache.lock().unwrap();
                        if !is_current() { continue; }
                        cache.clean = Some((source.at, image.clone()));
                        cache.evict();
                        drop(cache);
                        if let Some(layers) = source.layers {
                            let mut pending = source_edits.lock().unwrap();
                            if !is_current() { continue; }
                            *pending = Some(EditDraft { token: source.token, at: source.at, image,
                                layers, size: source.size, ctx: source.ctx });
                            let _ = source_wake.try_send(());
                        }
                        continue;
                    }
                };
                if current.load(Ordering::SeqCst) != request.id
                    || newest.load(Ordering::SeqCst) != request.serial { continue; }
                #[cfg(test)]
                let draft_began = Instant::now();
                let mut next_proxy = None;
                let cached = request.file.as_ref().and_then(|file| {
                    let identity = Arc::downgrade(file);
                    let index = file.index(request.at);
                    let mut backward = false;
                    if let Some((generation, address, previous)) = &proxy_origin {
                        if *generation != request.id || !address.ptr_eq(&identity) { proxy_window.clear(); }
                        else { backward = index < *previous; }
                    }
                    proxy_origin = Some((request.id, identity, index));
                    next_proxy = Some((file, index, backward));
                    proxy_window.iter().find(|(frame, _)| *frame == index)
                        .map(|(_, image)| image.clone()).or_else(|| file.read_index(index))
                });
                let cancelled = || current.load(Ordering::SeqCst) != request.id
                    || newest.load(Ordering::SeqCst) != request.serial;
                let picture = cached.map(|image| (image, FrameSource::Proxy)).or_else(|| {
                    let project = request.project.as_ref()?;
                    #[cfg(windows)]
                    if let Some(platform) = platform.as_ref() {
                        if let Some((clip, source_time)) = native_source(project, request.at) {
                            let dimensions = [clip.width as usize, clip.height as usize];
                            let file = &clip.path;
                            let image = read_native_draft(platform, &mut reader, file, dimensions,
                                source_time, request.size, &cancelled);
                            if let Some(image) = image { return Some((Arc::new(image), FrameSource::Native)); }
                        }
                        if request.dragging {
                            let at = adjustment_frame(request.at, project.fps);
                            let layers = source_cache.lock().unwrap().adjustment_revision.as_ref()
                                .map(|(_, layers)| active_adjustments(layers, at))
                                .filter(|layers| !layers.is_empty());
                            if let (Some(layers), Some((index, source_time))) = (layers, project.clip_at(at)) {
                                let clip = &project.clips[index];
                                let dimensions = [clip.width as usize, clip.height as usize];
                                let [w, h] = request.size;
                                if let Some(image) = read_native_draft(platform, &mut reader, &clip.path,
                                    dimensions, source_time, [w, h], &cancelled).filter(|_| !cancelled())
                                {
                                    if let Some(image) = adjustment_edit_picture(&image, &layers, [w, h]) {
                                        return Some((image, FrameSource::Edit));
                                    }
                                }
                            }
                        }
                    }
                    (request.dragging && !cancelled()).then(||
                        cold_scrub_frame(project, &request, &current, &draft_child)).flatten()
                        .map(|image| (image, FrameSource::Draft))
                });
                #[cfg(test)]
                eprintln!("draft picture {:?} at {:.2}s: {:.1} ms", picture.as_ref().map(|(_, source)| *source), request.at, draft_began.elapsed().as_secs_f64() * 1e3);
                if let Some((image, source)) = picture {
                    let mut latest = output.lock().unwrap();
                    if current.load(Ordering::SeqCst) != request.id
                        || newest.load(Ordering::SeqCst) != request.serial { continue; }
                    *latest = Some(VideoFrame { token: FrameToken { generation: request.id, draft: Some(request.serial) }, source, timeline_time:request.at,image,complete:false });
                    drop(latest);
                    request.ctx.request_repaint();
                    if request.dragging {
                        if let Some((file, index, backward)) = next_proxy {
                            for distance in 1..=3 {
                                if cancelled() || requests.lock().unwrap().is_some() { break; }
                                let neighbor = if backward { index.checked_sub(distance) } else { index.checked_add(distance) };
                                let Some(neighbor) = neighbor else { break; };
                                if proxy_window.iter().any(|(frame, _)| *frame == neighbor) { continue; }
                                let Some(image) = file.read_index(neighbor) else { break; };
                                if proxy_window.len() == 3 { proxy_window.pop_front(); }
                                proxy_window.push_back((neighbor, image));
                            }
                        }
                    }
                }
            }
        });
        Self { proxy:Default::default(),
            drafts, edits, wake_edit, refine_target: Default::default(), wake_draft,
            draft_session:AtomicU64::new(0), draft_serial, drag_project:Default::default(),
            cache,
            playback:Arc::new((Mutex::new(PlaybackState::default()),Condvar::new())),
            frame,error_tx,error_rx,generation,
            active, preview_origin: Arc::default(), probe_warm: Arc::default(), startup_ms: Arc::default() }
    }

    pub fn pause(&self) {
        let mut state = self.playback.0.lock().unwrap();
        if !state.paused { state.paused_at = Some(Instant::now()); }
        state.paused = true;
        let preserve_playback = state.live;
        drop(state);
        if !preserve_playback {
            self.stop();
            return;
        }
        self.draft_serial.fetch_add(1, Ordering::SeqCst);
        self.drafts.lock().unwrap().take();
        *self.frame.lock().unwrap() = None;
    }

    #[cfg(test)]
    pub fn draft_ready(&self) -> bool {
        self.proxy.ready().is_some()
    }

    pub fn sync_clock(&self, position: f64) {
        let mut state=self.playback.0.lock().unwrap();
        if !state.live || state.paused || !position.is_finite() || position<state.origin {return;}
        let Some(started)=state.started else {return;};
        let elapsed=position-state.origin;
        if (started.elapsed().as_secs_f64()-elapsed).abs() > (0.5/state.fps.max(1.0)).max(0.005) {
            if let Some(start)=Instant::now().checked_sub(Duration::from_secs_f64(elapsed)) {
                state.started=Some(start);
                self.playback.1.notify_all();
            }
        }
    }

    pub fn clear(&self) {
        self.stop();
        *self.cache.lock().unwrap() = FrameCache::default();
        self.proxy.clear();
    }

    pub fn resume(&self, at: f64, project: &Project, lite: bool, panel: Option<[usize; 2]>) -> bool {
        let key = preview_key(project);
        if self.cache.lock().unwrap().key != key { return false; }
        let mut state = self.playback.0.lock().unwrap();
        if !state.live || !state.paused || state.size != live_dimensions(project, lite, panel)
            || (state.at-at).abs() > 2.0/state.fps.max(1.0) { return false; }
        state.paused = false;
        if let Some(paused) = state.paused_at.take() {
            if let Some(started) = state.started.as_mut() { *started += paused.elapsed(); }
        }
        self.playback.1.notify_all();
        true
    }

    pub fn stop(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.refine_target.lock().unwrap().take();
        self.edits.lock().unwrap().take();
        self.drafts.lock().unwrap().take();
        {
            let mut state = self.playback.0.lock().unwrap();
            state.live = false;
            state.paused = false;
            self.playback.1.notify_all();
        }
        let active = self.active.lock().unwrap().take();
        if let Some((_, mut child)) = active {
            let _ = child.kill();
            thread::spawn(move || { let _ = child.wait(); });
        }
        // A previous static frame must not trigger a newly requested playback.
        *self.frame.lock().unwrap() = None;
    }

    #[cfg(test)]
    pub fn request(&self, ctx: eframe::egui::Context, project: Project,
                   at: f64, playing: bool, lite: bool) {
        self.request_sized(ctx, project, at, playing, lite, None);
    }

    pub fn request_sized(&self, ctx: eframe::egui::Context, project: Project,
                         at: f64, playing: bool, lite: bool, panel: Option<[usize; 2]>) {
        let key = preview_key(&project);
        let prior_target = self.refine_target.lock().unwrap().take();
        let refine_draft = !playing && prior_target == Some(at)
            && self.cache.lock().unwrap().key == key;
        if !refine_draft { self.stop(); }
        let (w, h) = if playing { live_dimensions(&project, lite, panel) }
            else { still_dimensions(&project, lite, panel) };
        let id = self.generation.load(Ordering::SeqCst);
        let token = FrameToken { generation: id, draft: None };
        let proxy_key = key.clone();
        let mut has_cached_picture = false;
        {
            let mut cache = self.cache.lock().unwrap();
            cache.revise(&project, key);
            let clean_key = cache.adjustment_revision.as_ref().map(|(base, _)| base.as_slice());
            self.proxy.update_revision(&proxy_key, playing && project.fps > 60.0, clean_key);
            #[cfg(windows)]
            if !playing && !refine_draft
                && cache.clean.as_ref().is_none_or(|(time, _)| (time - at).abs() > 0.000001)
                && cache.adjustment_revision.as_ref().is_some_and(|(_, layers)| {
                    layers.iter().any(|layer| adjustment_touches(layer, at, 1.0 / project.fps + 0.0005))
                })
            {
                let token = FrameToken { generation: id, draft: Some(self.draft_serial.load(Ordering::SeqCst)) };
                if let Some(source) = AdjustmentSource::new(&project, at, edit_size(&project, (w, h)),
                    token, None, &ctx)
                {
                    *self.drafts.lock().unwrap() = Some(DraftTask::AdjustmentSource(source));
                    let _ = self.wake_draft.try_send(());
                }
            }
            if let Some(mut cached) = cache.get(at, [w, h], 0.5 / project.fps.max(1.0)) {
                cached.token = token;
                if !playing && cached.complete && (cached.timeline_time - at).abs() < 0.000001 {
                    let mut output = self.frame.lock().unwrap();
                    if refine_draft { self.draft_serial.fetch_add(1, Ordering::SeqCst); }
                    *output = Some(cached);
                    ctx.request_repaint();
                    return;
                }
                // A cache hit at the target can start playback, but the live stream still has to catch up.
                if playing { cached.timeline_time = at; }
                cached.complete = false;
                if !refine_draft {
                    *self.frame.lock().unwrap() = Some(cached);
                    has_cached_picture = true;
                    ctx.request_repaint();
                }
            }
        }
        let generation = self.generation.clone();
        let frame = self.frame.clone();
        let errors=self.error_tx.clone();
        let active = self.active.clone();
        let cache = self.cache.clone();
        let playback = self.playback.clone();
        let proxy = self.proxy.clone();
        let ready_proxy = proxy.ready();
        let startup_ms = self.startup_ms.clone();
        let draft_serial = self.draft_serial.clone();
        let preview_origin = self.preview_origin.clone();
        #[cfg(windows)]
        let (neighbor_tasks, wake_neighbors) = (self.drafts.clone(), self.wake_draft.clone());
        if !playing && !has_cached_picture && !refine_draft {
            let file = self.scrub_proxy(at, project.fps);
            #[cfg(windows)]
            let native = native_source(&project, at).is_some();
            #[cfg(not(windows))]
            let native = false;
            if file.is_some() || native {
                let (draft_w, draft_h) = preview_dimensions(&project, lite);
                *self.drafts.lock().unwrap() = Some(DraftTask::Picture(DraftRequest {
                    id, serial: draft_serial.load(Ordering::SeqCst), at, file,
                    project: Some(Arc::new(project.clone())), size: [draft_w, draft_h],
                    dragging: false, ctx: ctx.clone(),
                }));
                let _ = self.wake_draft.try_send(());
            }
        }
        if playing {
            *self.playback.0.lock().unwrap() = PlaybackState {
                live:true,at,origin:at,fps:project.fps.clamp(1.0,PREVIEW_MAX_FPS),size:(w,h),
                ..Default::default()
            };
            if let Some(file) = ready_proxy.clone() {
                let output = frame.clone();
                let current = generation.clone();
                let clock = playback.clone();
                let repaint = ctx.clone();
                let end = project.duration();
                thread::spawn(move || {
                    let interval = Duration::from_secs_f64(1.0/file.fps.max(1.0));
                    let mut last_index = None;
                    loop {
                        let mut state = clock.0.lock().unwrap();
                        while state.paused && current.load(Ordering::SeqCst) == id {
                            state = clock.1.wait(state).unwrap();
                        }
                        if current.load(Ordering::SeqCst) != id || state.refined { break; }
                        let Some(time) = state.proxy_time() else {
                            let _ = clock.1.wait_timeout(state, interval / 2).unwrap();
                            continue;
                        };
                        if time >= end { break; }
                        let index = file.index(time);
                        if last_index == Some(index) {
                            let _ = clock.1.wait_timeout(state, interval / 2).unwrap();
                            continue;
                        }
                        drop(state);
                        let Some(image) = file.read_index(index) else { break; };
                        let mut state = clock.0.lock().unwrap();
                        if current.load(Ordering::SeqCst) != id || state.refined { break; }
                        if state.paused { continue; }
                        state.started.get_or_insert_with(Instant::now);
                        state.at = time;
                        last_index = Some(index);
                        // Hold the clock through publication so a late proxy cannot replace a refined frame.
                        *output.lock().unwrap() = Some(VideoFrame {token,source:FrameSource::Proxy,timeline_time:time,image,complete:false});
                        repaint.request_repaint();
                        let _ = clock.1.wait_timeout(state,interval).unwrap();
                    }
                });
            }
        }
        // Decode ahead without pacing the FFmpeg pipe; only the presenter waits for frame deadlines.
        let (decoded,ready)=mpsc::sync_channel::<VideoFrame>(3);
        if playing {
            let clock=playback.clone();
            let current=generation.clone();
            let output=frame.clone();
            let repaint=ctx.clone();
            let interval=Duration::from_secs_f64(1.0/project.fps.clamp(1.0,PREVIEW_MAX_FPS));
            thread::spawn(move || {
                // Coarse Windows condition-variable timers otherwise turn 60 fps waits into ~31 ms gaps.
                let mut timer=Some(PlaybackTimer::new());
                for picture in ready {
                    let mut state=clock.0.lock().unwrap();
                    let offset=Duration::from_secs_f64((picture.timeline_time-at).max(0.0));
                    loop {
                        if current.load(Ordering::SeqCst)!=id {return;}
                        if state.paused {
                            timer.take();
                            state=clock.1.wait(state).unwrap();
                            continue;
                        }
                        if timer.is_none() {timer=Some(PlaybackTimer::new());}
                        let began=*state.started.get_or_insert_with(Instant::now);
                        let delay=(began+offset).saturating_duration_since(Instant::now());
                        if delay.is_zero() {break;}
                        state=clock.1.wait_timeout(state,delay).unwrap().0;
                    }
                    if picture.timeline_time<state.at
                        || (picture.timeline_time-state.at < 1.0/30.0 && state.started.is_some_and(|start|start.elapsed()>offset+interval)) {continue;}
                    state.at=picture.timeline_time;
                    state.refined=true;
                    *output.lock().unwrap()=Some(picture);
                    drop(state);
                    repaint.request_repaint();
                }
                let mut state=clock.0.lock().unwrap();
                if current.load(Ordering::SeqCst)==id {state.live=false;}
            });
        }
        thread::spawn(move || {
            let report=|message:String| {
                if generation.load(Ordering::SeqCst)==id {
                    let _=errors.send((id,message));
                    ctx.request_repaint();
                }
            };
            // A warm proxy covers the last observed decoder startup time.
            let began = Instant::now();
            let rate = project.fps.clamp(1.0, PREVIEW_MAX_FPS);
            let lead = startup_ms.load(Ordering::Relaxed).min(1500) as f64 / 1000.0;
            let at = if playing && ready_proxy.is_some() && at + lead + 0.5 < project.duration() {
                at + (lead * rate).round() / rate
            } else { at };
            let direct = direct_source(&project).filter(|clip| at < clip.duration());
            let input_seek = if !playing && direct.is_none() {
                render::paused_preview_input_seek(&project, at).filter(|_| {
                    let clip = &project.clips[0];
                    #[cfg(test)]
                    let probed = Instant::now();
                    let matched = preview_source_duration(&clip.path, &preview_origin, &active, &generation, id)
                        .is_some_and(|duration| (duration - clip.source_end).abs() < 0.001);
                    #[cfg(test)]
                    eprintln!("preview_source_duration probe: {:.1} ms", probed.elapsed().as_secs_f64() * 1e3);
                    matched
                })
            } else { None };
            if generation.load(Ordering::SeqCst) != id { return; }
            let job = if direct.is_some() {
                None
            } else {
                let prepared = if playing {
                    render::prepare_live_preview(&project, w as u32, h as u32, at, PREVIEW_MAX_FPS)
                } else {
                    render::prepare_preview(&project, w as u32, h as u32, at, input_seek)
                };
                match prepared {
                    Ok(job) => Some(job),
                    Err(error) => { report(error); return; }
                }
            };
            #[cfg(test)]
            eprintln!("worker prepare ({}): {:.1} ms", if playing { "playback" } else { "paused" }, began.elapsed().as_secs_f64() * 1e3);
            if generation.load(Ordering::SeqCst) != id { return; }
            let mut log=match tempfile::tempfile(){Ok(f)=>f, Err(e)=>{report(e.to_string());return;}};
            let stderr=match log.try_clone(){Ok(f)=>f,Err(e)=>{report(e.to_string());return;}};
            let mut cmd = background_ffmpeg();
            cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
            if let Some(clip) = direct {
                let hardware_decode = playing && cfg!(windows) && clip.fps >= 90.0
                    && clip.width.max(clip.height) >= 1280 && clip.width.min(clip.height) >= 720;
                if hardware_decode {
                    cmd.args(["-hwaccel", "d3d11va"]);
                }
                let fast_software = playing && !hardware_decode && rate >= 50.0 && clip.fps >= 50.0;
                cmd.args(["-threads", if fast_software { "4" } else { "2" }, "-ss"]).arg(format!("{:.6}", clip.source_start + at))
                    .arg("-i").arg(&clip.path)
                    .args(["-filter_threads", if fast_software { "2" } else { "1" }, "-map", "0:v:0", "-an", "-sn", "-vf"])
                    .arg(format!("fps={:.6},{},setsar=1",
                        if playing { project.fps.min(PREVIEW_MAX_FPS) } else { project.fps },
                        render::preview_scale(w, h, !playing)))
                    .arg("-t").arg(format!("{:.6}", (project.duration().min(clip.duration()) - at).max(0.001)));
            } else {
                cmd.args(["-filter_complex_threads", "4"]);
                render::add_preview_inputs(&mut cmd, &project, input_seek);
                cmd.arg(crate::media::graph_file_option()).arg(&job.as_ref().unwrap().script)
                    .args(["-map", "[vout]", "-an", "-ss"]).arg(format!("{:.6}", at.max(0.0)));
            }
            if !playing { cmd.args(["-frames:v", "1"]); }
            if crate::media::graph_file_option()=="-/filter_complex" {cmd.args(["-fps_mode","passthrough"]);}
            else {cmd.args(["-vsync","0"]);}
            cmd.args(["-threads:v", "1", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
                .stdout(Stdio::piped()).stderr(stderr);
            let mut stdout = match start_decoder(&mut cmd, &active, &generation, id) {
                Ok(Some(stdout)) => stdout,
                Ok(None) => return,
                Err(error) => { report(format!("Could not start FFmpeg: {error}")); return; }
            };
            let interval = Duration::from_secs_f64(1.0 / rate);
            let mut frame_index = 0u64;
            let mut pixels = vec![0u8; w * h * 3];
            let source = if playing { FrameSource::Live } else { FrameSource::Raw };
            loop {
                if generation.load(Ordering::SeqCst) != id { break; }
                if stdout.read_exact(&mut pixels).is_err() { break; }
                if generation.load(Ordering::SeqCst) != id { break; }
                frame_index += 1;
                if frame_index == 1 {
                    startup_ms.store(began.elapsed().as_millis() as u64, Ordering::Relaxed);
                    #[cfg(test)]
                    eprintln!("worker first frame ({}): {:.1} ms after start", if playing { "playback" } else { "paused" }, began.elapsed().as_secs_f64() * 1e3);
                }
                let image = Arc::new(ColorImage::from_rgb([w, h], &pixels));
                let at = at + interval.as_secs_f64() * (frame_index - 1) as f64;
                {
                    let mut saved = cache.lock().unwrap();
                    if generation.load(Ordering::SeqCst) != id { break; }
                    if !playing { saved.remember_clean(at, project.fps, &image); }
                    saved.insert(at, image.clone(), source);
                }
                if playing {
                    if decoded.send(VideoFrame {token,source,timeline_time:at,complete:true,image}).is_err() {break;}
                    // High-rate playback can saturate decoding and upload bandwidth.
                    // Start new proxy work on a still or scrub instead of competing here.
                    if frame_index == 4 && project.fps <= PREVIEW_MAX_FPS && ready_proxy.is_none() {
                        proxy.prepare(&ctx, &project, &proxy_key);
                    }
                    continue;
                }
                let mut state = playback.0.lock().unwrap();
                if generation.load(Ordering::SeqCst) != id { break; }
                state.at = at;
                {
                    let mut latest = frame.lock().unwrap();
                    if generation.load(Ordering::SeqCst) != id { break; }
                    draft_serial.fetch_add(1, Ordering::SeqCst);
                    *latest = Some(VideoFrame {
                        token,
                        source: FrameSource::Raw,
                        timeline_time: at,
                        complete: true,
                        image,
                    });
                }
                drop(state);
                ctx.request_repaint();
                #[cfg(windows)]
                if let Some(neighbors) = NeighborFrames::new(&project, at, lite, id, proxy.available()) {
                    let mut pending = neighbor_tasks.lock().unwrap();
                    // Replace the first draft if the exact frame already superseded it.
                    let obsolete = matches!(&*pending, Some(DraftTask::Picture(request))
                        if request.id == id && request.serial != draft_serial.load(Ordering::SeqCst));
                    if (pending.is_none() || obsolete) && generation.load(Ordering::SeqCst) == id {
                        *pending = Some(DraftTask::NeighborFrames(neighbors));
                        let _ = wake_neighbors.try_send(());
                    }
                }
                if ready_proxy.is_none() { proxy.prepare(&ctx, &project, &proxy_key); }
            }
            {
                let mut state = playback.0.lock().unwrap();
                if !playing && generation.load(Ordering::SeqCst) == id { state.live = false; }
            }
            if let Some(mut child) = take_decoder(&active, id) {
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

    pub fn request_adjustment_edit(&self, ctx: &eframe::egui::Context, project: &Project, at: f64,
                             panel: (usize, usize)) -> bool {
        let key = preview_key(project);
        if self.cache.lock().unwrap().key == key { return false; }
        self.stop();
        let serial = self.draft_serial.fetch_add(1, Ordering::SeqCst) + 1;
        let mut cache = self.cache.lock().unwrap();
        cache.revise(project, key.clone());
        let clean_key = cache.adjustment_revision.as_ref().map(|(base, _)| base.as_slice());
        self.proxy.update_revision(&key, false, clean_key);
        let Some((_, layers)) = cache.adjustment_revision.as_ref() else { return false; };
        let layers = active_adjustments(layers, adjustment_frame(at, project.fps));
        let token = FrameToken { generation: self.generation.load(Ordering::SeqCst), draft: Some(serial) };
        let size = edit_size(project, panel);
        let Some((_, image)) = cache.clean.as_ref().filter(|(time, _)| (time - at).abs() <= 0.000001) else {
            drop(cache);
            #[cfg(windows)]
            if let Some(source) = AdjustmentSource::new(project, at, size, token, Some(layers), ctx) {
                *self.refine_target.lock().unwrap() = Some(at);
                *self.drafts.lock().unwrap() = Some(DraftTask::AdjustmentSource(source));
                let _ = self.wake_draft.try_send(());
                return true;
            }
            return false;
        };
        let scale = (size[0] as f64 / image.size[0] as f64)
            .min(size[1] as f64 / image.size[1] as f64).min(1.0);
        let size = image.size.map(|n| ((n as f64 * scale / 2.0).round() as usize * 2).max(2));
        let edit = EditDraft {
            token,
            ctx: ctx.clone(), at, image: image.clone(), layers, size,
        };
        drop(cache);
        *self.refine_target.lock().unwrap() = Some(at);
        *self.edits.lock().unwrap() = Some(edit);
        let _ = self.wake_edit.try_send(());
        true
    }

    fn scrub_proxy(&self, at: f64, fps: f64) -> Option<Arc<crate::preview_proxy::ProxyFile>> {
        let current = self.proxy.available();
        if current.as_ref().is_some_and(|file| file.contains(at))
        {
            return current;
        }
        let cache = self.cache.lock().unwrap();
        if let Some((base, layers)) = &cache.adjustment_revision {
            if let Some(clean) = self.proxy.retained_clean(base).filter(|file| file.contains(at)) {
                let stamp = clean.index(at) as f64 / clean.fps;
                // Include the proxy output tick and the source-composition tick.
                let margin = 1.0 / clean.fps + 1.0 / fps.max(1.0) + 0.0005;
                if !layers.iter().any(|layer| layer.filter_range().is_some_and(|(start, end)| {
                    start - margin <= at && stamp <= end + margin
                })) {
                    return Some(clean);
                }
            }
        }
        current
    }

    pub fn request_draft(&self, ctx: &eframe::egui::Context, project: &Project, at: f64,
                         lite: bool, dragging: bool) {
        use std::cmp::Ordering::Equal;
        #[cfg(test)]
        let entered = Instant::now();

        if let Some(clip) = project.clips.first() {
            let mut warm = self.probe_warm.lock().unwrap();
            if warm.as_ref() != Some(&clip.path) {
                *warm = Some(clip.path.clone());
                let (path, origin) = (clip.path.clone(), self.preview_origin.clone());
                std::thread::spawn(move || {
                    let (generation, slot) = (AtomicU64::new(1), Mutex::new(None));
                    preview_source_duration(&path, &origin, &slot, &generation, 1);
                });
            }
        }

        let mut id = self.draft_session.load(Ordering::SeqCst);
        let current = self.generation.load(Ordering::SeqCst);
        let mut gesture = self.drag_project.lock().unwrap();
        let previous = gesture.as_mut().filter(|drag| dragging && drag.session == current && id == current);
        let (direction, reversed) = if let Some(drag) = previous {
            let direction = at.partial_cmp(&drag.last_target).unwrap_or(Equal);
            let reversed = direction != Equal && drag.direction != Equal && direction != drag.direction;
            drag.last_target = at;
            if direction != Equal { drag.direction = direction; }
            (drag.direction, reversed)
        } else if dragging {
            (at.partial_cmp(&self.playback.0.lock().unwrap().at).unwrap_or(Equal), false)
        } else {
            (Equal, false)
        };
        if id == 0 || id != current || reversed {
            // After a reversal the in-flight picture can be beyond the new cursor,
            // so cancel it before it can reach the monitor.
            self.stop();
            id = self.generation.load(Ordering::SeqCst);
            self.draft_session.store(id, Ordering::SeqCst);
        }
        // Earlier requests can warm the decoder while only the latest target can publish.
        let serial = self.draft_serial.fetch_add(1, Ordering::SeqCst) + 1;
        if reversed {
            gesture.as_mut().unwrap().session = id;
        } else if !dragging || gesture.as_ref().is_none_or(|drag| drag.session != id) {
            // Snapshot once per gesture to avoid probing files on each mouse event.
            let key = preview_key(project);
            let mut cache = self.cache.lock().unwrap();
            cache.revise(project, key.clone());
            let clean_key = cache.adjustment_revision.as_ref().map(|(base, _)| base.as_slice());
            self.proxy.update_revision(&key, false, clean_key);
            if dragging { self.proxy.prepare(ctx, project, &key); }
            *gesture = dragging.then(|| DragPreview {
                session: id, project: Arc::new(project.clone()), last_target: at, direction,
            });
        }
        let (draft_w, draft_h) = scrub_dimensions(project, lite);
        let (w, h) = if dragging { (draft_w, draft_h) } else { preview_dimensions(project, lite) };
        let cached = {
            let cache = self.cache.lock().unwrap();
            cache.get(at, [w, h], 0.5 / project.fps.max(1.0)).or_else(|| {
                let picture = cache.get_native_neighbor(at, [draft_w, draft_h], project.fps)?;
                #[cfg(windows)]
                {
                    let (requested, _) = native_source(project, at)?;
                    let (prefetched, _) = native_source(project, picture.timeline_time)?;
                    if !std::ptr::eq(requested, prefetched) { return None; }
                }
                Some(picture)
            })
        };
        if !dragging {
            *self.refine_target.lock().unwrap() = None;
        }
        if let Some(mut picture) = cached {
            let mut output = self.frame.lock().unwrap();
            picture.token = FrameToken { generation: id, draft: Some(serial) };
            *self.drafts.lock().unwrap() = None;
            *output = Some(picture);
            ctx.request_repaint();
            #[cfg(test)]
            eprintln!("request_draft cache hit at {at:.2}s: {:.1} ms", entered.elapsed().as_secs_f64() * 1e3);
            return;
        }
        #[cfg(test)]
        eprintln!("request_draft miss at {at:.2}s, dispatching: {:.1} ms", entered.elapsed().as_secs_f64() * 1e3);
        if !dragging {
            *self.frame.lock().unwrap() = None;
        }
        // Keep one in-flight draft and one replaceable target within a drag.
        // A reversal, cache hit, discrete seek, or settled render supersedes older work.
        let file = self.scrub_proxy(at, project.fps);
        #[cfg(windows)]
        let native = !dragging && native_source(project, at).is_some();
        #[cfg(not(windows))]
        let native = false;
        if dragging || file.is_some() || native {
            let project = gesture.as_ref().map(|drag| drag.project.clone())
                .or_else(|| native.then(|| Arc::new(project.clone())));
            if native {
                // Start exact rendering without interrupting the matching native draft.
                *self.refine_target.lock().unwrap() = Some(at);
            }
            *self.drafts.lock().unwrap() = Some(DraftTask::Picture(DraftRequest { id, serial, at, file,
                project, size: [draft_w, draft_h], dragging, ctx: ctx.clone() }));
            let _ = self.wake_draft.try_send(());
        }
    }

    pub fn error(&self)->Option<String>{
        self.error_rx.try_iter().filter(|(id,_)|*id==self.generation.load(Ordering::SeqCst)).map(|(_,e)|e).last()
    }

    pub fn latest(&self) -> Option<VideoFrame> {
        let frame = self.frame.lock().unwrap().take()?;
        (frame.token.generation == self.generation.load(Ordering::SeqCst)
            && frame.token.draft.is_none_or(|id| id == self.draft_serial.load(Ordering::SeqCst)))
            .then_some(frame)
    }

    #[cfg(test)]
    pub fn generation(&self) -> u64 { self.generation.load(Ordering::SeqCst) }
}

impl Drop for VideoPlayer {
    fn drop(&mut self) { self.stop(); self.proxy.clear(); }
}

fn start_decoder(cmd: &mut Command, active: &Mutex<Option<(u64, Child)>>,
                 generation: &AtomicU64, id: u64) -> std::io::Result<Option<ChildStdout>> {
    if generation.load(Ordering::SeqCst) != id { return Ok(None); }
    // Windows process creation can take hundreds of milliseconds.
    let mut child = cmd.spawn()?;
    let mut slot = active.lock().unwrap();
    if generation.load(Ordering::SeqCst) != id {
        drop(slot);
        let _ = child.kill();
        let _ = child.wait();
        return Ok(None);
    }
    let stdout = child.stdout.take().expect("decoder output is piped");
    *slot = Some((id,child));
    Ok(Some(stdout))
}

fn take_decoder(active: &Mutex<Option<(u64, Child)>>, id: u64) -> Option<Child> {
    let mut slot = active.lock().unwrap();
    if slot.as_ref()?.0 != id { return None; }
    slot.take().map(|(_, child)| child)
}

fn preview_source_duration(path: &Path, cached: &Mutex<Option<(SourceIdentity, Option<f64>)>>,
                           active: &Mutex<Option<(u64, Child)>>, generation: &AtomicU64,
                           id: u64) -> Option<f64> {
    let metadata = std::fs::metadata(path).ok()?;
    let identity = (path.to_owned(), metadata.modified().ok()?, metadata.len());
    if let Some((key, duration)) = cached.lock().unwrap().as_ref() {
        if *key == identity { return *duration; }
    }
    let mut log = tempfile::tempfile().ok()?;
    let mut cmd = background_ffmpeg();
    cmd.args(["-hide_banner", "-nostdin", "-loglevel", "info", "-copyts", "-threads", "2", "-i"])
        .arg(path).args(["-map", "0:v:0", "-an", "-vf", "showinfo@preview_origin=checksum=0",
                         "-frames:v", "1", "-f", "null", "-"])
        .stdout(Stdio::piped()).stderr(log.try_clone().ok()?);
    let mut output = start_decoder(&mut cmd, active, generation, id).ok()??;
    let drained = std::io::copy(&mut output, &mut std::io::sink());
    let status = take_decoder(active, id)?.wait().ok()?;
    if drained.is_err() || !status.success() || generation.load(Ordering::SeqCst) != id { return None; }
    log.seek(SeekFrom::Start(0)).ok()?;
    let mut probe = Vec::new();
    log.take(64 * 1024).read_to_end(&mut probe).ok()?;
    let duration = crate::media::zero_origin_video_duration(&String::from_utf8_lossy(&probe));
    *cached.lock().unwrap() = Some((identity, duration));
    duration
}

// Keep one in-flight composed frame and one replaceable target. Finishing the
// in-flight frame gives continuous motion even when input outruns the decoder.
fn cold_scrub_frame(project: &Project, request: &DraftRequest, generation: &AtomicU64,
                    active: &Mutex<Option<(u64, Child)>>) -> Option<Arc<ColorImage>> {
    let [w,h] = request.size;
    let mut cmd = background_ffmpeg();
    cmd.args(["-v","error","-nostdin"]);
    let _job;
    if let Some(clip) = direct_source(project) {
        cmd.args(["-threads","2","-ss"]).arg(format!("{:.6}", clip.source_start + request.at))
            .arg("-i").arg(&clip.path).args(["-filter_threads","1","-map","0:v:0","-vf"])
            .arg(render::preview_scale(w,h,false));
    } else {
        _job = render::prepare_preview(project,w as u32,h as u32,request.at,None).ok()?;
        cmd.args(["-filter_complex_threads","2"]);
        render::add_inputs(&mut cmd,project);
        cmd.arg(crate::media::graph_file_option()).arg(&_job.script)
            .args(["-map","[vout]","-ss"]).arg(format!("{:.6}",request.at));
    }
    cmd.args(["-an","-frames:v","1","-threads:v","1","-pix_fmt","rgb24","-f","rawvideo","-"])
        .stdout(Stdio::piped()).stderr(Stdio::null());
    let mut pipe = start_decoder(&mut cmd, active, generation, request.id).ok()??;
    let mut pixels = vec![0;w*h*3];
    let read = pipe.read_exact(&mut pixels);
    drop(pipe);
    let mut slot = active.lock().unwrap();
    if slot.as_ref().is_some_and(|(id,_)| *id == request.id) {
        let (_,mut child) = slot.take()?;
        drop(slot);
        child.wait().ok()?;
    }
    read.ok()?;
    Some(Arc::new(ColorImage::from_rgb([w,h],&pixels)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    #[ignore = "requires real Medal source and Media Foundation"]
    fn uncached_discrete_seek_gets_a_native_draft_before_exact_refinement() {
        let path = PathBuf::from(std::env::var_os("SL_ENVY_PLAYBACK_SAMPLE").unwrap());
        let clip = crate::media::probe(&path).unwrap();
        let project = Project { fps: clip.fps, export_width: clip.width, export_height: clip.height,
            clips: vec![clip], ..Default::default() };
        let ctx = eframe::egui::Context::default();
        let player = VideoPlayer::new();
        assert!(player.proxy.available().is_none());
        player.request_draft(&ctx, &project, 18.6, false, false);
        player.request_draft(&ctx, &project, 23.3, false, false);
        let id = player.generation();
        let target = 23.3;
        let wait_for = |complete| {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                if let Some(err) = player.error() { panic!("{err}"); }
                if let Some(picture) = player.latest() {
                    assert_eq!(picture.timeline_time, target);
                    if picture.complete == complete { break picture; }
                }
                assert!(Instant::now() < deadline, "unavailable seek picture at {target}");
                thread::sleep(Duration::from_millis(1));
            }
        };
        let draft = wait_for(false);
        assert_eq!(draft.source, FrameSource::Native);
        assert_eq!(draft.image.size, [960,540]);
        player.request_sized(ctx, project, target, false, false, Some([1016,572]));
        assert_eq!(player.generation(), id, "exact refinement cancelled the matching request");
        let exact = wait_for(true);
        assert_eq!(exact.source, FrameSource::Raw);
        assert_eq!(exact.image.size, [1280,720]);
    }

    #[test]
    fn same_direction_scrub_rejects_superseded_completion() {
        let ctx = eframe::egui::Context::default();
        let project = Project::default();
        let player = VideoPlayer::new();
        player.request_draft(&ctx, &project, 2.0, false, true);
        let generation = player.generation();
        let prior = player.draft_serial.load(Ordering::SeqCst);
        player.request_draft(&ctx, &project, 3.0, false, true);
        assert_eq!(player.generation(), generation);
        let current = player.draft_serial.load(Ordering::SeqCst);
        assert_ne!(prior, current);
        let image = Arc::new(ColorImage::filled([2, 2], eframe::egui::Color32::WHITE));
        let picture = |serial, timeline_time| VideoFrame {
            token: FrameToken { generation, draft: Some(serial) },
            source: FrameSource::Draft, complete: false, timeline_time, image: image.clone(),
        };
        *player.frame.lock().unwrap() = Some(picture(prior, 2.0));
        assert!(player.latest().is_none());
        *player.frame.lock().unwrap() = Some(picture(current, 3.0));
        assert_eq!(player.latest().unwrap().timeline_time, 3.0);
    }

    #[test]
    fn reversing_a_cold_drag_rejects_a_late_picture_from_the_previous_direction() {
        let ctx = eframe::egui::Context::default();
        let project = Project::default();
        let player = VideoPlayer::new();
        player.request_draft(&ctx, &project, 2.0, false, true);
        let forward = player.generation();
        player.request_draft(&ctx, &project, 3.0, false, true);
        assert_eq!(player.generation(), forward);
        player.request_draft(&ctx, &project, 1.0, false, true);
        assert_ne!(player.generation(), forward);
        let mut frame = player.frame.lock().unwrap();
        *frame = Some(VideoFrame {
            token: FrameToken { generation: forward,
                draft: Some(player.draft_serial.load(Ordering::SeqCst)) },
            source: FrameSource::Draft, complete: false, timeline_time: 3.0,
            image: Arc::new(ColorImage::filled([2, 2], eframe::egui::Color32::WHITE)),
        });
        drop(frame);
        assert!(player.latest().is_none());
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires real Medal source and FFmpeg"]
    fn same_base_edit_reuses_unaffected_proxy_frames() {
        let path = PathBuf::from(std::env::var_os("SL_ENVY_PLAYBACK_SAMPLE").unwrap());
        let clip = crate::media::probe(&path).unwrap();
        let mut project = Project {
            export_width: clip.width, export_height: clip.height, fps: clip.fps,
            clips: vec![clip], ..Default::default()
        };
        let player = VideoPlayer::new();
        let ctx = eframe::egui::Context::default();
        let unaffected = 45.0;
        let active = 41.0;
        player.request_sized(ctx.clone(), project.clone(), 2.0, false, false, Some([1016,572]));
        let deadline = Instant::now() + Duration::from_secs(30);
        let warmed = loop {
            player.latest();
            if let Some(err) = player.error() { panic!("{err}"); }
            if let Some(file) = player.proxy.available().filter(|file| file.contains(unaffected)) {
                break file;
            }
            assert!(Instant::now() < deadline, "proxy failed to reach test position");
            thread::sleep(Duration::from_millis(2));
        };
        let baseline_pixels = warmed.read(unaffected).unwrap();
        assert!(warmed.contains(active));
        assert!(warmed.contains(44.005));
        let begin = Instant::now();
        project.adjustments.push(crate::effects::Adjustment { start: 38.0, end: 44.0,
            saturation: 40.0, ..Default::default() });
        assert!(player.request_adjustment_edit(&ctx, &project, active, (1016,572)));
        let clean_key = adjustment_revision(&project, &preview_key(&project)).unwrap().0;
        let retained = player.proxy.retained_clean(&clean_key).unwrap();
        assert!(Arc::ptr_eq(&retained, &warmed));
        assert!(player.proxy.available().is_none());
        assert!(player.scrub_proxy(active, project.fps).is_none());
        assert!(player.scrub_proxy(44.005, project.fps).is_none());
        player.stop();
        let input = Instant::now();
        player.request_draft(&ctx, &project, unaffected, false, true);
        let deadline = input + Duration::from_secs(6);
        let picture = loop {
            if let Some(picture) = player.latest() {
                assert_eq!(picture.timeline_time, unaffected);
                assert!(!picture.complete);
                break picture;
            }
            if let Some(err) = player.error() { panic!("{err}"); }
            assert!(Instant::now() < deadline, "scrub timed out");
            thread::sleep(Duration::from_millis(1));
        };
        println!("edit dispatch {:.2} ms, worker delivery {:.2} ms via {:?}, proxy fps {:.2}",
            input.duration_since(begin).as_secs_f64()*1000.0, input.elapsed().as_secs_f64()*1000.0,
            picture.source, warmed.fps);
        assert_eq!(picture.source, FrameSource::Proxy);
        assert_eq!(picture.image.pixels, baseline_pixels.pixels);
        project.clips[0].source_start += 1.0;
        player.request_sized(ctx, project, unaffected, false, false, Some([1016,572]));
        assert!(player.proxy.retained_clean(&clean_key).is_none());
    }

    #[test]
    fn cached_frames_respect_time_quality_and_byte_accounting() {
        let mut cache = FrameCache::default();
        let pixels=Arc::new(ColorImage::filled([4,4],eframe::egui::Color32::BLACK));
        cache.insert(1.0, pixels.clone(), FrameSource::Raw);
        assert!(Arc::ptr_eq(&pixels,&cache.get(1.0,[4,4],0.02).unwrap().image));
        assert!(cache.get(1.5,[4,4],0.02).is_none());
        assert!(cache.get(1.0,[2,2],0.02).unwrap().complete);
        assert!(!cache.get(1.0,[8,8],0.02).unwrap().complete);
        assert_eq!(cache.bytes,64);
        cache.insert(1.0, Arc::new(ColorImage::filled([2, 2], eframe::egui::Color32::WHITE)), FrameSource::Live);
        assert_eq!(cache.get(1.0, [2, 2], 0.02).unwrap().source, FrameSource::Raw);
        cache.insert(2.0, pixels, FrameSource::Live);
        assert!(!cache.get(2.0, [4, 4], 0.02).unwrap().complete);
    }

    #[test]
    fn proxy_waits_for_audio_to_catch_up_after_clock_correction() {
        let player = VideoPlayer::new();
        *player.playback.0.lock().unwrap() = PlaybackState {
            live: true, at: 5.3, origin: 5.0, fps: 30.0,
            started: Some(Instant::now() - Duration::from_millis(400)),
            ..Default::default()
        };
        assert!(player.playback.0.lock().unwrap().proxy_time().is_some());
        player.sync_clock(5.0);
        assert!(player.playback.0.lock().unwrap().proxy_time().is_none());
        player.sync_clock(5.5);
        assert!(player.playback.0.lock().unwrap().proxy_time().unwrap() >= 5.5);
    }

    #[test]
    fn video_clock_tracks_audio_without_moving_a_paused_decoder() {
        let player=VideoPlayer::new();
        *player.playback.0.lock().unwrap()=PlaybackState {
            live:true,origin:5.0,fps:60.0,started:Some(Instant::now()-Duration::from_secs(1)),
            ..Default::default()
        };
        player.sync_clock(5.2);
        let clock=player.playback.0.lock().unwrap().started.unwrap();
        assert!((clock.elapsed().as_secs_f64()-0.2).abs()<0.03);
        player.pause();
        player.sync_clock(8.0);
        assert_eq!(player.playback.0.lock().unwrap().started,Some(clock));
    }

    #[test]
    #[ignore = "requires FFmpeg and SL_ENVY_QA_PROJECT"]
    fn warm_resume_and_proxy_seeks_preserve_current_revision() {
        let path = std::env::var_os("SL_ENVY_QA_PROJECT").unwrap();
        let project: Project = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let ctx = eframe::egui::Context::default();
        let player = VideoPlayer::new();
        let wait = |complete:bool| {
            let start = Instant::now();
            loop {
                if let Some(frame) = player.latest() {
                    if !complete || frame.complete { return frame; }
                }
                if let Some(error) = player.error() { panic!("{error}"); }
                assert!(start.elapsed() < Duration::from_secs(20));
                thread::sleep(Duration::from_millis(2));
            }
        };
        player.request(ctx.clone(),project.clone(),1.0,true,true);
        let first = wait(true);
        player.pause();
        let pid = player.active.lock().unwrap().as_ref().unwrap().1.id();
        thread::sleep(Duration::from_millis(120));
        assert!(player.resume(first.timeline_time, &project, true, None));
        let resumed = wait(true);
        assert!(resumed.timeline_time >= first.timeline_time);
        assert_eq!(player.active.lock().unwrap().as_ref().unwrap().1.id(),pid);

        player.request(ctx.clone(),project.clone(),5.0,false,false);
        wait(true);
        let start = Instant::now();
        while player.proxy.ready().is_none() {
            assert!(start.elapsed() < Duration::from_secs(30),"proxy did not complete");
            thread::sleep(Duration::from_millis(10));
        }
        let began = Instant::now();
        player.request(ctx.clone(),project.clone(),13.4,false,false);
        let draft = wait(false);
        println!("uncached proxy picture={:.2} ms",began.elapsed().as_secs_f64()*1000.0);
        assert!(!draft.complete);
        assert_eq!(draft.image.size, [960,540]);
        let full = wait(true);
        println!("full-quality refinement={:.2} ms",began.elapsed().as_secs_f64()*1000.0);
        assert_eq!(full.timeline_time,13.4);
        assert!(full.complete && full.image.size[0] >= draft.image.size[0]);
        let proxy = player.proxy.ready().unwrap();
        let mut neutral = project.clone();
        neutral.adjustments.push(crate::effects::Adjustment { start: 13.4, end: 15.0, ..Default::default() });
        player.request(ctx.clone(), neutral, 13.4, false, false);
        let cached = player.latest().expect("neutral adjustment must return a frame immediately");
        assert!(cached.complete && Arc::ptr_eq(&cached.image, &full.image));
        assert!(player.active.lock().unwrap().is_none());
        assert!(Arc::ptr_eq(&proxy, &player.proxy.ready().unwrap()));
        player.request(ctx.clone(),project.clone(),7.3,false,true);
        player.request_draft(&ctx, &project, 9.6, false, false);
        assert!((wait(false).timeline_time-9.6).abs() < 0.04);
        let mut changed = project;
        changed.show_lyrics = false;
        player.request(ctx,changed,9.6,false,false);
        assert!(player.proxy.ready().is_none());
        assert!(!player.cache.lock().unwrap().frames.iter().any(|(at, _, _)| *at == 13.4));
        player.stop();
    }

    #[test]
    #[ignore = "requires FFmpeg"]
    fn live_presenter_keeps_up_with_the_configured_cap_on_high_rate_media() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("120fps.mkv");
        assert!(background_ffmpeg().args(["-v","error","-f","lavfi","-i","testsrc2=s=320x180:r=120:d=4",
            "-c:v","ffv1"]).arg(&path).status().unwrap().success());
        let project = Project { clips: vec![crate::media::probe(&path).unwrap()], fps:120.0,
            export_width:320, export_height:180, ..Default::default() };
        let player = VideoPlayer::new();
        let _timer = PlaybackTimer::new();
        player.request(Default::default(),project,0.0,true,false);
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut start = None;
        let mut last = None;
        let mut distinct = 0;
        while start.is_none_or(|t: Instant| t.elapsed() < Duration::from_secs(1)) {
            assert!(Instant::now() < deadline, "first frame timed out");
            if let Some(frame) = player.latest() {
                start.get_or_insert_with(Instant::now);
                if last.as_ref().is_none_or(|prior: &Arc<ColorImage>| prior.pixels != frame.image.pixels) {
                    distinct += 1;
                }
                last = Some(frame.image);
            }
            thread::sleep(Duration::from_millis(1));
        }
        println!("120 fps source: {distinct} distinct presented pictures in one second");
        let cap = PREVIEW_MAX_FPS as usize;
        assert!(distinct >= cap * 5 / 6 && distinct <= cap + 2,
            "{distinct} distinct frames with playback capped at {cap} fps");
    }

    #[test]
    #[ignore = "requires a two-minute high-motion HEVC clip in SL_ENVY_PLAYBACK_SAMPLE"]
    fn long_scrubs_show_sharp_distinct_frames_and_a_fast_first_picture() {
        let path = std::env::var_os("SL_ENVY_PLAYBACK_SAMPLE").unwrap();
        let clip = crate::media::probe(std::path::Path::new(&path)).unwrap();
        let project = Project { fps: clip.fps, export_width: clip.width, export_height: clip.height,
            clips: vec![clip], ..Default::default() };
        assert!(project.duration() >= 100.0);
        let player = VideoPlayer::new();
        let ctx = eframe::egui::Context::default();
        let (w, h) = scrub_dimensions(&project, false);
        let initial = Instant::now();
        player.request(ctx.clone(), project.clone(), 0.0, false, false);
        loop {
            assert!(initial.elapsed() < Duration::from_millis(700), "first picture took {:?}", initial.elapsed());
            if let Some(frame) = player.latest() {
                assert!(frame.image.size[0] >= w && frame.image.size[1] >= h);
                println!("cold first picture: {:.1?} at {:?}", initial.elapsed(), frame.image.size);
                break;
            }
            thread::sleep(Duration::from_millis(2));
        }
        let end = project.duration() - 5.0;
        assert!(player.proxy.ready().is_none());
        let cold_start = Instant::now();
        let mut cold_count = 0;
        for target in [end - 3.0, end - 2.7, end - 1.8, end - 2.4, end] {
            let sent = Instant::now();
            player.request_draft(&ctx, &project, target, false, true);
            assert!(sent.elapsed() < Duration::from_millis(100), "seek dispatch blocked for {:?}", sent.elapsed());
            while sent.elapsed() < Duration::from_millis(180) {
                if let Some(frame) = player.latest().filter(|frame| (frame.timeline_time-target).abs() < 0.01) {
                    assert!(frame.image.size[0] >= w && frame.image.size[1] >= h);
                    cold_count += 1;
                    break;
                }
                thread::sleep(Duration::from_millis(2));
            }
        }
        assert!(cold_count >= 4, "only {cold_count}/5 cold seeks completed");
        println!("uncached end-of-timeline seeks: {cold_count}/5 in {:.1?}", cold_start.elapsed());
        let start = Instant::now();
        while player.proxy.ready().is_none() {
            assert!(start.elapsed() < Duration::from_secs(90), "long proxy did not cover the timeline");
            thread::sleep(Duration::from_millis(20));
        }
        assert!(player.proxy.ready().unwrap().read(end).is_some());
        println!("full timeline available after {:.1?}", start.elapsed());
        for targets in [(20.0, end), (end, 20.0)] {
            let mut previous = None;
            let mut updated = 0;
            let mut delays = Vec::new();
            for step in 0..35 {
                let at = targets.0 + (targets.1-targets.0)*(step as f64/35.0);
                player.request_draft(&ctx, &project, at, false, true);
                let sent = Instant::now();
                while sent.elapsed() < Duration::from_millis(25) {
                    if let Some(frame) = player.latest().filter(|frame| (frame.timeline_time-at).abs() < 0.01) {
                        assert!(frame.image.size[0] >= w && frame.image.size[1] >= h);
                        if previous.as_ref().is_none_or(|prior: &Arc<ColorImage>| prior.pixels != frame.image.pixels) {
                            updated += 1;
                        }
                        previous = Some(frame.image);
                        delays.push(sent.elapsed());
                        break;
                    }
                    thread::sleep(Duration::from_millis(1));
                }
                thread::sleep(Duration::from_millis(30).saturating_sub(sent.elapsed()));
            }
            delays.sort();
            assert!(updated >= 30, "only {updated}/35 sharp, distinct pictures");
            println!("long scrub {targets:?}: {updated}/35 distinct frames, p95 {:.1?}", delays[delays.len()*95/100]);
        }
    }

    #[test]
    fn preview_keeps_portrait_resolution_and_respects_lite_mode() {
        let mut project = Project::default();
        project.export_width = 1080;
        project.export_height = 1920;
        assert_eq!(preview_dimensions(&project, false), (1080, 1920));
        assert_eq!(preview_dimensions(&project, true), (360, 640));
        assert_eq!(live_dimensions(&project, false, Some([500, 800])), (720, 1280));
        project.export_width = 3840;
        project.export_height = 2160;
        assert_eq!(preview_dimensions(&project, false), (1920, 1080));
        assert_eq!(live_dimensions(&project, false, Some([1280, 760])), (1280, 720));
        assert_eq!(live_dimensions(&project, false, Some([640, 360])), (1280, 720));
        assert_eq!(live_dimensions(&project, true, Some([1280, 760])), (640, 360));
    }

    #[test]
    fn preview_key_ignores_adjustments_that_generate_no_filters() {
        let mut project = Project { export_width: 320, export_height: 180, ..Default::default() };
        project.clips.push(serde_json::from_value(serde_json::json!({
            "path": "clip.mp4", "name": "Clip", "source_start": 0.0, "source_end": 8.0,
            "width": 320, "height": 180, "fps": 30.0, "has_audio": false
        })).unwrap());
        let original = preview_key(&project);
        project.adjustments.push(crate::effects::Adjustment { start: 2.0, end: 4.0, ..Default::default() });
        assert_eq!(preview_key(&project), original);
        assert!(direct_source(&project).is_some());
        project.adjustments[0].blur = 12.0;
        assert_ne!(preview_key(&project), original);
        assert!(direct_source(&project).is_none());
        #[cfg(windows)]
        {
            assert!(native_source(&project, 1.0).is_some());
            assert!(native_source(&project, 2.0).is_none());
            assert!(native_source(&project, 4.0).is_none());
            assert!(native_source(&project, 4.05).is_some());
        }
        project.show_adjustments = false;
        assert_eq!(preview_key(&project), original);
        assert!(direct_source(&project).is_some());
        assert_eq!(project.adjustments[0].blur, 12.0);
    }

    #[test]
    fn warm_blur_reuses_clean_frame_and_only_invalidates_affected_raw_cache() {
        let mut project: Project = serde_json::from_value(serde_json::json!({
            "export_width": 320, "export_height": 180, "fps": 30.0,
            "clips":[{"path":"clip.mp4","name":"Clip","source_start":0.0,"source_end":10.0,
                "width":320,"height":180,"fps":30.0,"has_audio":false}]
        })).unwrap();
        let player = VideoPlayer::new();
        let clean = Arc::new(ColorImage::new([320,180], (0..320*180)
            .map(|i| if i % 320 < 160 { eframe::egui::Color32::WHITE } else { eframe::egui::Color32::BLACK }).collect()));
        {
            let mut cache = player.cache.lock().unwrap();
            cache.revise(&project, preview_key(&project));
            cache.remember_clean(4.0, 30.0, &clean);
            cache.insert(4.0, clean.clone(), FrameSource::Raw);
            cache.insert(1.0, clean.clone(), FrameSource::Raw);
        }
        project.adjustments.push(crate::effects::Adjustment { start:3.0, end:5.0, blur:30.0, ..Default::default() });
        let ctx = eframe::egui::Context::default();
        assert!(player.request_adjustment_edit(&ctx, &project, 4.0, (320, 180)));
        project.adjustments[0].blur = 45.0;
        project.adjustments[0].brightness = 15.0;
        let start = Instant::now();
        assert!(player.request_adjustment_edit(&ctx, &project, 4.0, (320, 180)));
        let draft = loop {
            if let Some(frame) = player.latest() { break frame; }
            assert!(start.elapsed() < Duration::from_secs(2), "warm edit timed out");
            thread::sleep(Duration::from_millis(1));
        };
        println!("Warm adjustment edit to RGB frame at 320x180: {:.1?}", start.elapsed());
        assert_eq!(draft.source, FrameSource::Edit);
        assert!(draft.image.pixels != clean.pixels);
        let expected = adjustment_edit_picture(&clean, &project.adjustments, [320,180]).unwrap();
        assert_eq!(draft.image.pixels, expected.pixels);
        assert!(draft.image.pixels[319].r() > 0, "brightness should lift black pixels");
        assert!(player.active.lock().unwrap().is_none());
        let cache = player.cache.lock().unwrap();
        assert!(cache.get(4.0, [320, 180], 0.001).is_none());
        assert!(Arc::ptr_eq(&cache.get(1.0, [320, 180], 0.001).unwrap().image, &clean));
    }

    #[test]
    fn project_grade_reuses_clean_frame_and_invalidates_the_full_rendered_range() {
        let mut project: Project = serde_json::from_value(serde_json::json!({
            "export_width": 320, "export_height": 180, "fps": 30.0,
            "clips":[{"path":"clip.mp4","name":"Clip","source_start":0.0,"source_end":10.0,
                "width":320,"height":180,"fps":30.0,"has_audio":false}]
        })).unwrap();
        let clean = Arc::new(ColorImage::new([320,180], (0..320*180)
            .map(|i| if i % 320 < 160 {
                eframe::egui::Color32::from_rgb(216, 93, 30)
            } else {
                eframe::egui::Color32::from_rgb(30, 117, 156)
            }).collect()));
        let player = VideoPlayer::new();
        let ctx = eframe::egui::Context::default();
        {
            let mut cache = player.cache.lock().unwrap();
            cache.revise(&project, preview_key(&project));
            cache.remember_clean(4.0, 30.0, &clean);
            cache.insert(4.0, clean.clone(), FrameSource::Raw);
            cache.insert(1.0, clean.clone(), FrameSource::Raw);
        }
        project.video_effects.blur = 16.0;
        project.video_effects.contrast = 175.0;
        project.video_effects.saturation = 60.0;
        project.video_effects.hue = 20.0;
        project.adjustments.push(crate::effects::Adjustment { start:3.0, end:5.0, brightness:15.0,
            ..Default::default() });
        assert!(player.request_adjustment_edit(&ctx, &project, 4.0, (320, 180)));
        let wait = || {
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                if let Some(frame) = player.latest() {
                    assert_eq!(frame.source, FrameSource::Edit);
                    assert_eq!(frame.timeline_time, 4.0);
                    return frame.image;
                }
                assert!(Instant::now() < deadline, "project grade draft timed out");
                thread::sleep(Duration::from_millis(1));
            }
        };
        let draft = wait();
        {
            let cache = player.cache.lock().unwrap();
            assert!(cache.get(1.0, [320,180], 0.001).is_none());
            assert!(cache.get(4.0, [320,180], 0.001).is_none());
            assert!(Arc::ptr_eq(&cache.clean.as_ref().unwrap().1, &clean));
            let layers = &cache.adjustment_revision.as_ref().unwrap().1;
            assert_eq!(layers.len(), 3);
            assert_eq!(layers[0].blur, 16.0);
            assert_eq!(layers[1].contrast, 175.0);
            assert_eq!(layers[2].brightness, 15.0);
        }
        assert_ne!(draft.pixels, clean.pixels);
        project.video_effects = Default::default();
        project.adjustments.clear();
        assert!(player.request_adjustment_edit(&ctx, &project, 4.0, (320, 180)));
        assert_eq!(wait().pixels, clean.pixels);
        project.video_effects.grain = 12.0;
        assert!(!player.request_adjustment_edit(&ctx, &project, 4.0, (320, 180)));
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires a Media Foundation decodable file in SL_ENVY_PLAYBACK_SAMPLE"]
    fn paused_preview_prefetches_neighbors_and_discards_them_on_edit() {
        let path = PathBuf::from(std::env::var_os("SL_ENVY_PLAYBACK_SAMPLE").unwrap());
        let clip = crate::media::probe(&path).unwrap();
        let mut project = Project::default();
        project.fps = clip.fps;
        project.export_width = clip.width;
        project.export_height = clip.height;
        project.clips.push(clip);
        let player = VideoPlayer::new();
        let ctx = eframe::egui::Context::default();
        let center = (75.0 * project.fps).round() / project.fps;
        let target = ((center * project.fps).round() + 1.0) / project.fps;
        player.request_sized(ctx.clone(), project.clone(), center, false, false, Some([1280, 720]));
        let started = Instant::now();
        while player.cache.lock().unwrap().native_neighbors.len() < 4 {
            if let Some(error) = player.error() { panic!("{error}"); }
            assert!(started.elapsed() < Duration::from_secs(15), "native neighbors were not prepared");
            thread::sleep(Duration::from_millis(3));
        }
        assert!(player.latest().unwrap().complete);
        player.request_draft(&ctx, &project, target, false, true);
        let draft = player.latest().expect("the waited-for neighbor should be immediately available");
        assert_eq!(draft.source, FrameSource::NativeCached);
        assert!(!draft.complete);
        assert_eq!(draft.timeline_time, target);
        player.stop();
        project.video_effects.blur = 20.0;
        player.request_draft(&ctx, &project, target, false, true);
        assert!(player.cache.lock().unwrap().native_neighbors.is_empty());
        assert!(player.latest().is_none_or(|frame| frame.source != FrameSource::NativeCached));
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires a Media Foundation decodable file in SL_ENVY_PLAYBACK_SAMPLE"]
    fn uncached_scrub_applies_timed_grade_to_the_requested_source_frame() {
        let path = PathBuf::from(std::env::var_os("SL_ENVY_PLAYBACK_SAMPLE").unwrap());
        let clip = crate::media::probe(&path).unwrap();
        let mut project = Project { fps: clip.fps, export_width: clip.width, export_height: clip.height,
            clips: vec![clip], ..Default::default() };
        let at = (75.0 * project.fps).round() / project.fps;
        let player = VideoPlayer::new();
        let ctx = eframe::egui::Context::default();
        let read_draft = |project: &Project| {
            player.request_draft(&ctx, project, at, false, true);
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                if let Some(frame) = player.latest() {
                    assert_eq!(frame.timeline_time, at);
                    assert!(!frame.complete);
                    return frame;
                }
                assert!(Instant::now() < deadline, "missing scrub draft");
                thread::sleep(Duration::from_millis(2));
            }
        };
        let ungraded = read_draft(&project);
        assert_eq!(ungraded.source, FrameSource::Native);
        project.adjustments.push(crate::effects::Adjustment {
            start: at - 1.0, end: at + 1.0, saturation: 0.0, ..Default::default()
        });
        player.stop();
        let graded = read_draft(&project);
        assert_eq!(graded.source, FrameSource::Edit);
        assert_eq!(graded.image.size, ungraded.image.size);
        assert_ne!(graded.image.pixels, ungraded.image.pixels);
        let expected = adjustment_edit_picture(&ungraded.image, &project.adjustments,
            ungraded.image.size).unwrap();
        assert_eq!(graded.image.pixels, expected.pixels);
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires a Media Foundation decodable file in SL_ENVY_PLAYBACK_SAMPLE"]
    fn adjustment_without_clean_frame_decodes_source_and_refines() {
        let path = PathBuf::from(std::env::var_os("SL_ENVY_PLAYBACK_SAMPLE").unwrap());
        let clip = crate::media::probe(&path).unwrap();
        let mut project = Project::default();
        project.fps = clip.fps;
        project.export_width = clip.width;
        project.export_height = clip.height;
        project.clips.push(clip);
        project.adjustments.push(crate::effects::Adjustment {
            start: 0.0, end: 25.0, brightness: 20.0, ..Default::default()
        });
        let player = VideoPlayer::new();
        let ctx = eframe::egui::Context::default();
        let at = 18.6;
        let panel = [960, 540];
        let wait = |complete| {
            let began = Instant::now();
            loop {
                if let Some(error) = player.error() { panic!("{error}"); }
                if let Some(frame) = player.latest().filter(|frame| frame.complete == complete) {
                    assert_eq!(frame.timeline_time, at);
                    return frame;
                }
                assert!(began.elapsed() < Duration::from_secs(12), "missing picture");
                thread::sleep(Duration::from_millis(2));
            }
        };
        assert!(player.cache.lock().unwrap().clean.is_none());
        assert!(player.request_adjustment_edit(&ctx, &project, at, (panel[0], panel[1])));
        let draft = wait(false);
        assert_eq!(draft.source, FrameSource::Edit);
        assert_eq!(draft.image.size, panel);
        assert!(player.active.lock().unwrap().is_none());
        project.adjustments[0].brightness = 35.0;
        assert!(player.request_adjustment_edit(&ctx, &project, at, (panel[0], panel[1])));
        let generation = player.generation();
        player.request_sized(ctx, project, at, false, false, Some(panel));
        assert_eq!(player.generation(), generation, "same adjustment should share its render generation");
        assert_ne!(draft.image.pixels, wait(false).image.pixels);
        assert_eq!(player.cache.lock().unwrap().clean.as_ref().unwrap().0, at);
        let exact = wait(true);
        assert_eq!(exact.source, FrameSource::Raw);
        assert_eq!(exact.image.size, [1280, 720]);
        assert!(player.latest().is_none(), "an edit draft must not replace the exact image");
    }

    #[test]
    #[ignore = "requires FFmpeg with libx264 and libass"]
    fn paused_input_seek_matches_vfr_effect_and_caption_boundaries() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("vfr.mp4");
        let made = background_ffmpeg().args([
            "-v", "error", "-f", "lavfi", "-i", "testsrc2=s=160x90:r=30:d=13",
            "-vf", r"select=not(eq(mod(n\,5)\,1))*not(between(t\,4.5\,7.5))", "-fps_mode", "vfr",
            "-g", "30", "-c:v", "libx264", "-preset", "ultrafast",
        ]).arg(&source).output().unwrap();
        assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
        let mut project: Project = serde_json::from_value(serde_json::json!({
            "fps": 30.0, "export_width": 320, "export_height": 180,
            "motion_blur": true, "motion_samples": 12,
            "style": {"animation": "rise", "size": 26},
            "lyrics": [{"start": 7.8, "end": 9.2, "text": "Timestamp"}]
        })).unwrap();
        project.clips.push(crate::media::probe(&source).unwrap());
        project.adjustments.push(crate::effects::Adjustment {
            start: 8.0, end: 9.0, blur: 25.0, ..Default::default()
        });
        let player = VideoPlayer::new();
        let id = player.generation.load(Ordering::SeqCst);
        let probe = |path: &Path| preview_source_duration(path, &player.preview_origin, &player.active, &player.generation, id);
        assert_eq!(probe(&source), Some(project.clips[0].source_end));
        let frame = |project: &Project, at:f64, seek: Option<f64>| {
            let job = render::prepare_preview(project, 320, 180, at, seek).unwrap();
            let mut cmd = background_ffmpeg();
            cmd.args(["-v", "error", "-filter_complex_threads", "2"]);
            render::add_preview_inputs(&mut cmd, project, seek);
            let out = cmd.arg(crate::media::graph_file_option()).arg(&job.script)
                .args(["-map", "[vout]", "-an", "-ss"]).arg(format!("{at:.6}"))
                .args(["-frames:v", "1", "-fps_mode", "passthrough", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
                .output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            assert_eq!(out.stdout.len(), 320 * 180 * 3);
            out.stdout
        };
        assert!(render::paused_preview_input_seek(&project, 5.0).is_none());
        for at in [7.0, 7.5, 8.0 - 1.0/30.0, 8.0, 8.0 + 1.0/30.0, 9.0 - 1.0/30.0, 9.0, 9.0 + 1.0/30.0] {
            let seek = render::paused_preview_input_seek(&project, at).unwrap();
            assert!(frame(&project, at, Some(seek)) == frame(&project, at, None), "frame mismatch at {at}");
        }
        let mut neutral = project.clone();
        neutral.adjustments[0].blur = 0.0;
        assert_ne!(frame(&project, 8.0, None), frame(&neutral, 8.0, None));
        neutral.clips[0].source_start = 0.3;
        assert!(render::paused_preview_input_seek(&neutral, 8.0).is_none());
        neutral.clips[0].source_start = 0.0;
        neutral.clips[0].speed = 0.8;
        assert!(render::paused_preview_input_seek(&neutral, 8.0).is_none());
        neutral.clips.push(neutral.clips[0].clone());
        assert!(render::paused_preview_input_seek(&neutral, 8.0).is_none());

        let shifted = directory.path().join("shifted.mp4");
        let made = background_ffmpeg().args(["-v", "error", "-i"]).arg(&source)
            .args(["-c", "copy", "-output_ts_offset", "0.4"]).arg(&shifted).output().unwrap();
        assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
        assert!(probe(&shifted).is_none());

        let expected = ColorImage::from_rgb([320, 180], &frame(&project, 8.0, None));
        let mut superseded = project.clone();
        superseded.adjustments[0].blur = 0.0;
        player.request(Default::default(), superseded, 10.0, false, false);
        player.request(Default::default(), project, 8.0, false, false);
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if let Some(error) = player.error() { panic!("{error}"); }
            if let Some(frame) = player.latest() {
                assert_eq!(frame.timeline_time, 8.0);
                if frame.complete {
                    assert!(frame.image.pixels == expected.pixels);
                    break;
                }
            }
            assert!(Instant::now() < deadline, "edited still timed out");
            thread::sleep(Duration::from_millis(2));
        }
    }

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

        project.video_effects.contrast = 110.0;
        project.video_effects.flicker = 18.0;
        project.video_effects.shake = 1.0;
        let at = 9.31;
        let target = render::RenderTarget::Preview { width: 160, height: 90 };
        let full = render::prepare(&project, target, false).unwrap();
        let skipped = render::prepare_preview(&project, 160, 90, at, None).unwrap();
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
        let stateful = render::prepare_preview(&project, 160, 90, at, None).unwrap();
        let graph = std::fs::read_to_string(&stateful.script).unwrap();
        assert!(!graph.contains("fps=29.970000,trim=start="));
    }
}
