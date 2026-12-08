use eframe::egui::{Color32, ColorImage};
use std::{os::windows::ffi::OsStrExt, path::Path, ptr};
use windows::{
    core::{Interface, GUID, HRESULT, PCWSTR, PROPVARIANT},
    Win32::{Graphics::{Direct3D::D3D_DRIVER_TYPE_HARDWARE, Direct3D11::*}, Media::MediaFoundation::*, System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED}},
};

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const TICKS: f64 = 10_000_000.0;

fn half_size(source: [usize; 2], target: [usize; 2]) -> bool {
    target[0].checked_mul(2) == Some(source[0]) && target[1].checked_mul(2) == Some(source[1])
}

fn supports_nv12_color(media: &IMFMediaType) -> bool {
    unsafe {
        let attribute = |key: &GUID| media.GetUINT32(key).unwrap_or(0) as i32;
        let (matrix, range, transfer) = (attribute(&MF_MT_YUV_MATRIX),
            attribute(&MF_MT_VIDEO_NOMINAL_RANGE), attribute(&MF_MT_TRANSFER_FUNCTION));
        let scan = attribute(&MF_MT_INTERLACE_MODE);
        attribute(&MF_MT_VIDEO_ROTATION) == 0
            && (matrix == 0 || matrix == MFVideoTransferMatrix_BT709.0)
            && (range == 0 || range == MFNominalRange_16_235.0)
            && (transfer == 0 || transfer == MFVideoTransFunc_709.0 || transfer == MFVideoTransFunc_sRGB.0)
            && (scan == 0 || scan == MFVideoInterlace_Progressive.0)
    }
}

fn display_offset(media: &IMFMediaType, coded: [usize; 2], display: [usize; 2], nv12: bool) -> Option<[usize; 2]> {
    if coded == display { return Some([0, 0]); }
    // The decoder can pad 1080 visible lines to a 1088-line surface.
    [&MF_MT_MINIMUM_DISPLAY_APERTURE, &MF_MT_GEOMETRIC_APERTURE].into_iter().find_map(|key| {
        let mut blob = [0; 16];
        unsafe { media.GetBlob(key, &mut blob, None).ok()?; }
        let width = u32::from_ne_bytes(blob[8..12].try_into().ok()?) as usize;
        let height = u32::from_ne_bytes(blob[12..16].try_into().ok()?) as usize;
        if [width, height] != display { return None; }
        let x = usize::try_from(i16::from_ne_bytes([blob[2], blob[3]])).ok()?;
        let y = usize::try_from(i16::from_ne_bytes([blob[6], blob[7]])).ok()?;
        if nv12 && (x % 2 != 0 || y % 2 != 0 || [blob[0], blob[1], blob[4], blob[5]] != [0; 4]) {
            return None;
        }
        (x.checked_add(width)? <= coded[0] && y.checked_add(height)? <= coded[1]).then_some([x, y])
    })
}

pub struct MediaFoundation {
    device: Option<IMFDXGIDeviceManager>,
    _platform: libloading::Library,
    _source: libloading::Library,
    shutdown: unsafe extern "system" fn() -> HRESULT,
    attributes: unsafe extern "system" fn(*mut Option<IMFAttributes>, u32) -> HRESULT,
    media_type: unsafe extern "system" fn(*mut Option<IMFMediaType>) -> HRESULT,
    open: unsafe extern "system" fn(PCWSTR, *mut std::ffi::c_void, *mut Option<IMFSourceReader>) -> HRESULT,
}

impl MediaFoundation {
    pub fn init() -> Option<Self> {
        unsafe {
            // Windows N can run the FFmpeg path without the optional media components.
            use libloading::os::windows::{Library, LOAD_LIBRARY_SEARCH_SYSTEM32};
            let mf = Library::load_with_flags("mfplat.dll", LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
            let read = Library::load_with_flags("mfreadwrite.dll", LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
            let start = *mf.get::<unsafe extern "system" fn(u32, u32) -> HRESULT>(b"MFStartup").ok()?;
            let shutdown = *mf.get(b"MFShutdown").ok()?;
            let attributes = *mf.get(b"MFCreateAttributes").ok()?;
            let media_type = *mf.get(b"MFCreateMediaType").ok()?;
            let open = *read.get(b"MFCreateSourceReaderFromURL").ok()?;
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().ok()?;
            if start(MF_VERSION, MFSTARTUP_LITE).is_err() {
                CoUninitialize();
                return None;
            }
            let device = (|| {
                let create = mf.get::<unsafe extern "system" fn(*mut u32, *mut Option<IMFDXGIDeviceManager>) -> HRESULT>(b"MFCreateDXGIDeviceManager").ok()?;
                let mut device = None;
                D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, None,
                    D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None, D3D11_SDK_VERSION, Some(&mut device), None, None).ok()?;
                let device = device?;
                let _ = device.cast::<ID3D11Multithread>().ok()?.SetMultithreadProtected(true);
                let (mut token, mut manager) = (0, None);
                create(&mut token, &mut manager).ok().ok()?;
                let manager = manager?;
                manager.ResetDevice(&device, token).ok()?;
                Some(manager)
            })();
            Some(Self { device, _platform: mf.into(), _source: read.into(), shutdown, attributes, media_type, open })
        }
    }
}

impl Drop for MediaFoundation {
    fn drop(&mut self) {
        unsafe {
            self.device.take();
            let _ = (self.shutdown)();
            CoUninitialize();
        }
    }
}

pub struct SourceReader {
    reader: IMFSourceReader,
    current: Option<(i64, IMFSample)>,
    previous: Option<(i64, IMFSample)>,
    dimensions: [usize; 2],
    offset: [usize; 2],
    coded_height: usize,
    stride: i32,
    nv12: bool,
}

impl SourceReader {
    pub fn open(platform: &MediaFoundation, path: &Path, dimensions: [usize; 2]) -> windows::core::Result<Self> {
        Self::open_format(platform, path, dimensions, false)
    }

    pub fn open_draft(platform: &MediaFoundation, path: &Path, dimensions: [usize; 2], target: [usize; 2]) -> windows::core::Result<Self> {
        if platform.device.is_some() && dimensions[0].max(dimensions[1]) >= 1280
            && dimensions[0].min(dimensions[1]) >= 720 && half_size(dimensions, target)
        {
            if let Ok(source) = Self::open_format(platform, path, dimensions, true) {
                return Ok(source);
            }
        }
        Self::open(platform, path, dimensions)
    }

    pub fn uses_nv12(&self) -> bool { self.nv12 }

    pub fn supports_size(&self, size: [usize; 2]) -> bool {
        !self.nv12 || half_size(self.dimensions, size)
    }

    fn open_format(platform: &MediaFoundation, path: &Path, dimensions: [usize; 2], nv12: bool) -> windows::core::Result<Self> {
        let url: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        unsafe {
            let mut attributes = None;
            (platform.attributes)(&mut attributes, 1).ok()?;
            let attributes = attributes.ok_or(windows::core::Error::from_hresult(HRESULT(0x80004003u32 as i32)))?;
            if !nv12 { attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?; }
            let _ = attributes.SetUINT32(&MF_LOW_LATENCY, 1);
            if let Some(device) = &platform.device {
                attributes.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, device)?;
                attributes.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
            }
            let mut reader = None;
            (platform.open)(PCWSTR(url.as_ptr()), attributes.as_raw(), &mut reader).ok()?;
            let reader = reader.ok_or(windows::core::Error::from_hresult(HRESULT(0x80004003u32 as i32)))?;
            reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            reader.SetStreamSelection(VIDEO, true)?;
            if nv12 {
                let native = reader.GetNativeMediaType(VIDEO, 0)?;
                let subtype = native.GetGUID(&MF_MT_SUBTYPE)?;
                if (subtype != MFVideoFormat_H264 && subtype != MFVideoFormat_HEVC) || !supports_nv12_color(&native) {
                    return Err(windows::core::Error::from_hresult(HRESULT(0x80070057u32 as i32)));
                }
            }
            let mut output = None;
            (platform.media_type)(&mut output).ok()?;
            let output = output.ok_or(windows::core::Error::from_hresult(HRESULT(0x80004003u32 as i32)))?;
            output.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            let format = if nv12 { MFVideoFormat_NV12 } else { MFVideoFormat_RGB32 };
            output.SetGUID(&MF_MT_SUBTYPE, &format)?;
            output.SetUINT64(&MF_MT_FRAME_SIZE, (dimensions[0] as u64) << 32 | dimensions[1] as u64)?;
            reader.SetCurrentMediaType(VIDEO, None, &output)?;
            let media = reader.GetCurrentMediaType(VIDEO)?;
            let size = media.GetUINT64(&MF_MT_FRAME_SIZE)?;
            let coded = [(size >> 32) as usize, size as u32 as usize];
            let offset = display_offset(&media, coded, dimensions, nv12)
                .ok_or_else(|| windows::core::Error::new(HRESULT(0x80070057u32 as i32),
                    format!("Unexpected decoded size {}x{}", coded[0], coded[1])))?;
            if nv12 && (media.GetGUID(&MF_MT_SUBTYPE)? != format || !supports_nv12_color(&media)) {
                return Err(windows::core::Error::from_hresult(HRESULT(0x80070057u32 as i32)));
            }
            let stride = media.GetUINT32(&MF_MT_DEFAULT_STRIDE)
                .map_or(coded[0] as i32 * if nv12 { 1 } else { 4 }, |stride| stride as i32);
            Ok(Self { reader, current: None, previous: None, dimensions, offset, coded_height: coded[1], stride, nv12 })
        }
    }

    pub fn frame(&mut self, seconds: f64, size: [usize; 2], cancelled: impl Fn() -> bool) -> Option<ColorImage> {
        self.frame_with_time(seconds, size, cancelled).map(|(_, image)| image)
    }

    fn frame_with_time(&mut self, seconds: f64, size: [usize; 2], cancelled: impl Fn() -> bool) -> Option<(i64, ColorImage)> {
        let target = (seconds * TICKS).round() as i64;
        let can_read_forward = self.current.as_ref().is_some_and(|(stamp, _)| {
            target <= *stamp + (TICKS * 0.28) as i64
                && self.previous.as_ref().map_or(*stamp, |(stamp, _)| *stamp) <= target
        });
        unsafe {
            if !can_read_forward {
                self.current = None;
                self.previous = None;
                self.reader.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(target)).ok()?;
            }
            // A seek decodes from a keyframe. Check cancellation between samples.
            while self.current.as_ref().is_none_or(|(stamp, _)| *stamp < target) {
                if cancelled() { return None; }
                let (mut flags, mut stamp, mut sample) = (0, 0, None);
                self.reader.ReadSample(VIDEO, 0, None, Some(&mut flags), Some(&mut stamp), Some(&mut sample)).ok()?;
                if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 { return None; }
                if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
                    let media = self.reader.GetCurrentMediaType(VIDEO).ok()?;
                    let size = media.GetUINT64(&MF_MT_FRAME_SIZE).ok()?;
                    let width = (size >> 32) as usize;
                    let height = size as u32 as usize;
                    if self.nv12 {
                        if media.GetGUID(&MF_MT_SUBTYPE).ok()? != MFVideoFormat_NV12 || !supports_nv12_color(&media) {
                            return None;
                        }
                        self.offset = display_offset(&media, [width, height], self.dimensions, true)?;
                        self.coded_height = height;
                    } else {
                        if height != self.coded_height || width < self.offset[0] + self.dimensions[0]
                            || media.GetGUID(&MF_MT_SUBTYPE).ok()? != MFVideoFormat_RGB32
                        {
                            return None;
                        }
                    }
                    self.stride = media.GetUINT32(&MF_MT_DEFAULT_STRIDE)
                        .map_or(width as i32 * if self.nv12 { 1 } else { 4 }, |stride| stride as i32);
                    self.previous = None;
                    self.current = None;
                }
                if let Some(sample) = sample {
                    self.previous = self.current.replace((stamp, sample));
                }
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 { break; }
            }
            if cancelled() { return None; }
            let current = self.current.as_ref()?;
            let (stamp, sample) = self.previous.as_ref()
                .filter(|(prev, _)| (target - prev).abs() < (target - current.0).abs())
                .unwrap_or(current);
            Some((*stamp, self.pixels(sample, size)?))
        }
    }

    unsafe fn pixels(&self, sample: &IMFSample, size: [usize; 2]) -> Option<ColorImage> {
        let buffer = sample.ConvertToContiguousBuffer().ok()?;
        if let Ok(buffer2d) = buffer.cast::<IMF2DBuffer2>() {
            let (mut first, mut stride, mut start, mut length) = (ptr::null_mut(), 0, ptr::null_mut(), 0);
            if buffer2d.Lock2DSize(MF2DBuffer_LockFlags_Read, &mut first, &mut stride, &mut start, &mut length).is_ok() {
                let image = if first.is_null() || start.is_null() { None } else {
                    let base = first.addr().checked_sub(start.addr());
                    base.and_then(|base| self.copy_pixels(std::slice::from_raw_parts(start, length as usize), base, stride, size))
                };
                let _ = buffer2d.Unlock2D();
                return image;
            }
        }
        let (mut bytes, mut length) = (ptr::null_mut(), 0);
        buffer.Lock(&mut bytes, None, Some(&mut length)).ok()?;
        let image = if bytes.is_null() { None } else {
            let base = if self.stride < 0 { (self.coded_height-1) * self.stride.unsigned_abs() as usize } else { 0 };
            self.copy_pixels(std::slice::from_raw_parts(bytes, length as usize), base, self.stride, size)
        };
        let _ = buffer.Unlock();
        image
    }

    fn copy_pixels(&self, bytes: &[u8], base: usize, stride: i32, [width, height]: [usize; 2]) -> Option<ColorImage> {
        let [source_w, source_h] = self.dimensions;
        if self.nv12 {
            if !self.supports_size([width, height]) { return None; }
            let pitch = usize::try_from(stride).ok()?;
            if self.offset[0] + source_w > pitch { return None; }
            let chroma = base.checked_add(pitch.checked_mul(self.coded_height)?)?;
            let row = |plane: usize, y: usize| {
                let start = plane.checked_add(y.checked_mul(pitch)?)?.checked_add(self.offset[0])?;
                bytes.get(start..start.checked_add(source_w)?)
            };
            let mut pixels = Vec::with_capacity(width * height);
            for y in 0..height {
                let source_y = self.offset[1] + y * 2;
                let top = row(base, source_y)?;
                let bottom = row(base, source_y + 1)?;
                let uv = row(chroma, source_y / 2)?;
                for ((a, b), uv) in top.chunks_exact(2).zip(bottom.chunks_exact(2)).zip(uv.chunks_exact(2)) {
                    let y = ((i32::from(a[0]) + i32::from(a[1]) + i32::from(b[0]) + i32::from(b[1]) + 2) / 4 - 16) * 298;
                    let u = i32::from(uv[0]) - 128;
                    let v = i32::from(uv[1]) - 128;
                    let channel = |chroma: i32| ((y + chroma + 128) >> 8).clamp(0, 255) as u8;
                    pixels.push(Color32::from_rgb(channel(459 * v), channel(-55 * u - 136 * v), channel(541 * u)));
                }
            }
            return Some(ColorImage::new([width, height], pixels));
        }
        let row_at = |row: usize| {
            let offset = base.checked_add_signed((self.offset[1] + row) as isize * stride as isize)?
                .checked_add(self.offset[0] * 4)?;
            bytes.get(offset..offset.checked_add(source_w * 4)?)
        };
        let mut pixels = Vec::with_capacity(width * height);
        if [width, height] == self.dimensions {
            for y in 0..height {
                pixels.extend(row_at(y)?.chunks_exact(4).map(|p| Color32::from_rgb(p[2], p[1], p[0])));
            }
            return Some(ColorImage::new([width, height], pixels));
        }
        if width.checked_mul(2) == Some(source_w) && height.checked_mul(2) == Some(source_h) {
            for y in 0..height {
                let top = row_at(y * 2)?;
                let bottom = row_at(y * 2 + 1)?;
                for (top, bottom) in top.chunks_exact(8).zip(bottom.chunks_exact(8)) {
                    let avg = |c: usize| ((u16::from(top[c]) + u16::from(top[c + 4])
                        + u16::from(bottom[c]) + u16::from(bottom[c + 4]) + 2) / 4) as u8;
                    pixels.push(Color32::from_rgb(avg(2), avg(1), avg(0)));
                }
            }
            return Some(ColorImage::new([width, height], pixels));
        }
        let axis = |target: usize, source: usize, dest: usize| {
            let position = ((target as f32 + 0.5) * source as f32 / dest as f32 - 0.5)
                .clamp(0.0, (source - 1) as f32);
            let low = position.floor() as usize;
            (low, (low + 1).min(source - 1), position - low as f32)
        };
        let columns: Vec<_> = (0..width).map(|x| axis(x, source_w, width)).collect();
        for y in 0..height {
            let (top, bottom, v) = axis(y, source_h, height);
            let (top, bottom) = (row_at(top)?, row_at(bottom)?);
            for &(left, right, u) in &columns {
                let sample = |channel| {
                    let a = f32::from(top[left * 4 + channel]) * (1.0 - u) + f32::from(top[right * 4 + channel]) * u;
                    let b = f32::from(bottom[left * 4 + channel]) * (1.0 - u) + f32::from(bottom[right * 4 + channel]) * u;
                    (a * (1.0 - v) + b * v).round() as u8
                };
                pixels.push(Color32::from_rgb(sample(2), sample(1), sample(0)));
            }
        }
        Some(ColorImage::new([width, height], pixels))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    #[ignore = "requires a hardware-decodable SDR file in SL_ENVY_PLAYBACK_SAMPLE"]
    fn native_half_size_draft_matches_nearest_source_frame() {
        let path = std::env::var_os("SL_ENVY_PLAYBACK_SAMPLE").unwrap();
        let path = Path::new(&path);
        let clip = crate::media::probe(path).unwrap();
        let size = [clip.width as usize, clip.height as usize];
        let half = [size[0] / 2, size[1] / 2];
        let platform = MediaFoundation::init().unwrap();
        let mut draft = SourceReader::open_draft(&platform, path, size, half).unwrap();
        println!("native half-size NV12 negotiated: {}", draft.uses_nv12());
        if !draft.uses_nv12() {
            assert_eq!(draft.frame(0.0, half, || false).unwrap().size, half);
            return;
        }
        for fraction in [0.0, 0.16, 0.63, 0.91] {
            let at = clip.duration() * fraction;
            let start = (at - 0.04).max(0.0);
            let end = at + 0.04;
            let result = crate::media::background_ffmpeg()
                .args(["-hide_banner", "-loglevel", "info", "-nostdin", "-threads", "2",
                    "-copyts", "-noaccurate_seek", "-ss"]).arg(format!("{start:.6}"))
                .arg("-i").arg(path).args(["-map", "0:v:0", "-an", "-vf"])
                .arg(format!("trim=start={start:.6}:end={end:.6},showinfo=checksum=0,scale={}:{}:in_color_matrix=bt709:flags=area,format=rgb24",
                    half[0], half[1]))
                .args(["-fps_mode", "passthrough", "-threads:v", "1", "-f", "rawvideo", "-"])
                .output().unwrap();
            assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
            let times: Vec<f64> = String::from_utf8_lossy(&result.stderr).lines()
                .filter_map(|line| line.split_once("pts_time:")?.1.split_whitespace().next()?.parse().ok())
                .collect();
            let (nearest, &source_time) = times.iter().enumerate()
                .min_by(|(_, a), (_, b)| (**a - at).abs().total_cmp(&(**b - at).abs())).unwrap();
            let (stamp, actual) = draft.frame_with_time(at, half, || false).unwrap();
            assert!((stamp as f64 / TICKS - source_time).abs() < 0.0001,
                "native chose {:.6}s for {at:.6}s, nearest source PTS is {source_time:.6}s",
                stamp as f64 / TICKS);
            assert_eq!(actual.size, half);
            let frame_bytes = half[0] * half[1] * 3;
            let expected = &result.stdout[nearest * frame_bytes..(nearest + 1) * frame_bytes];
            let squared_error: u64 = expected.iter().copied().zip(actual.pixels.iter()
                .flat_map(|pixel| pixel.to_array().into_iter().take(3)))
                .map(|(a, b)| (i32::from(a) - i32::from(b)).pow(2) as u64).sum();
            let mse = squared_error as f64 / (half[0] * half[1] * 3) as f64;
            let psnr = 10.0 * (255.0_f64.powi(2) / mse).log10();
            assert!(psnr >= 30.0, "half-size frame mismatch at {at:.3}s ({psnr:.2} dB)");
        }
    }

    #[test]
    #[ignore = "requires a Media Foundation decodable file in SL_ENVY_PLAYBACK_SAMPLE"]
    fn native_reader_seeks_without_spawning_a_decoder_process() {
        let clip = crate::media::probe(Path::new(&std::env::var_os("SL_ENVY_PLAYBACK_SAMPLE").unwrap())).unwrap();
        let platform = MediaFoundation::init().unwrap();
        let began = Instant::now();
        let mut reader = SourceReader::open(&platform, &clip.path, [clip.width as usize, clip.height as usize])
            .expect("could not open source with Media Foundation");
        for fraction in [0.0, 0.73, 0.731, 0.725, 0.60, 0.11] {
            let seek = Instant::now();
            let frame = reader.frame(clip.duration()*fraction, [960,540], || false).unwrap();
            assert!(frame.pixels.iter().any(|pixel| pixel.r() > 40 || pixel.g() > 40 || pixel.b() > 40));
            println!("source frame at {fraction:.3}: {:.1?}, total {:.1?}",seek.elapsed(),began.elapsed());
        }
    }
}
