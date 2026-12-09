use crate::{media, model::Project};
use std::{
    io::{self, BufReader, Read},
    path::Path,
    process::Stdio,
};

const HOP_SECONDS: f64 = 0.01;
pub const SNAP_SECONDS: f64 = 0.12;

pub struct Source<'a> {
    pub path: &'a Path,
    start: f64,
    end: f64,
    source_start: f64,
    speed: f64,
}

impl<'a> Source<'a> {
    pub fn active(project: &'a Project, selected: Option<usize>) -> Option<Self> {
        let duration = project.full_duration();
        let track = match selected.and_then(|i| project.audio_tracks.get(i)) {
            Some(track) => track,
            None => {
                if let Some(path) = &project.song {
                    return (duration > 0.0).then_some(Self {
                        path,
                        start: 0.0,
                        end: duration,
                        source_start: 0.0,
                        speed: 1.0,
                    });
                }
                project
                    .audio_tracks
                    .iter()
                    .find(|track| track.range(duration).is_some())?
            }
        };
        let (start, end) = track.range(duration)?;
        Some(Self {
            path: &track.path,
            start,
            end,
            source_start: track.source_start.max(0.0),
            speed: track.effective_speed(),
        })
    }
}

/// Beats of one audio source, mapped onto the timeline.
#[derive(Clone, Copy, Default)]
pub struct Marks<'a> {
    pub times: &'a [f64],
    pub offset: f64,
    pub speed: f64,
}

impl<'a> Marks<'a> {
    fn new(times: &'a [f64], source: &Source<'_>) -> Self {
        let offset = source.start - source.source_start / source.speed;
        let start = times.partition_point(|t| *t < source.source_start);
        let source_end = source.source_start + (source.end - source.start) * source.speed;
        let end = times.partition_point(|t| *t < source_end);
        Self {
            times: &times[start..end],
            offset,
            speed: source.speed,
        }
    }

    pub fn is_empty(self) -> bool {
        self.times.is_empty()
    }

    pub fn within(self, start: f64, end: f64) -> impl Iterator<Item = f64> + 'a {
        let start = self.times.partition_point(|t| *t / self.speed + self.offset < start);
        self.times[start..]
            .iter()
            .map(move |t| *t / self.speed + self.offset)
            .take_while(move |&t| t <= end)
    }

    pub fn nearest(self, time: f64, tolerance: f64, start: f64, end: f64) -> Option<f64> {
        self.within(start.max(time - tolerance), end.min(time + tolerance))
            .min_by(|a, b| (a - time).abs().total_cmp(&(b - time).abs()))
    }
}

/// The detected beats of `source` on the timeline (empty until it is scanned).
pub fn marks<'a>(project: &'a Project, source: &Source<'_>) -> Marks<'a> {
    match project.detected_beats.get(source.path) {
        Some(times) => Marks::new(times, source),
        _ => Marks::default(),
    }
}

/// Detected beats of the main song (or first music track) in timeline time.
pub fn timeline_beats(project: &Project) -> Vec<f64> {
    let Some(source) = Source::active(project, None) else { return Vec::new() };
    let end = project.full_duration();
    marks(project, &source).within(0.0, end).collect()
}

/// Splits the video on every `every`-th beat from `from` on. Returns the number of cuts.
pub fn cut_on_beats(project: &mut Project, every: usize, from: f64) -> usize {
    let beats = timeline_beats(project);
    let end = project.video_duration();
    let mut cuts = 0;
    for (i, beat) in beats.iter().copied().filter(|b| *b > from + 0.05 && *b < end - 0.1).enumerate() {
        if i % every.max(1) == 0 && project.split_at(beat) { cuts += 1; }
    }
    cuts
}

/// Moves each cut between sequential clips onto the nearest beat (within
/// 0.6 s) by trimming or extending the outgoing clip. Returns how many moved.
pub fn snap_cuts_to_beats(project: &mut Project) -> usize {
    if project.clips.iter().any(|c| c.timeline_start.is_some()) { return 0; }
    let beats = timeline_beats(project);
    let mut moved = 0;
    for i in 0..project.clips.len().saturating_sub(1) {
        let cut: f64 = project.clips[..=i].iter().map(|c| c.duration()).sum();
        let Some(beat) = beats.iter().copied().filter(|b| (b - cut).abs() <= 0.6).min_by(|a, b| (a - cut).abs().total_cmp(&(b - cut).abs())) else { continue };
        let clip = &mut project.clips[i];
        let speed = clip.effective_speed();
        let limit = clip.media_duration.unwrap_or(clip.source_end);
        let target = (clip.source_end + (beat - cut) * speed).clamp(clip.source_start + 0.1, limit);
        if (target - clip.source_end).abs() > 0.005 { clip.source_end = target; moved += 1; }
    }
    moved
}

pub fn detect(path: &Path) -> Result<Vec<f64>, String> {
    let mut ffmpeg = media::background_ffmpeg()
        .args(["-nostdin", "-v", "error", "-threads", "1", "-i"])
        .arg(path)
        .args([
            "-map", "0:a:0", "-vn", "-ac", "1", "-ar", "16000", "-f", "s16le", "-",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("Could not start FFmpeg: {error}"))?;
    let envelope = onset_envelope(ffmpeg.stdout.take().expect("piped FFmpeg stdout"));
    if envelope.is_err() {
        let _ = ffmpeg.kill();
    }
    let status = ffmpeg
        .wait()
        .map_err(|error| format!("Could not finish reading audio: {error}"))?;
    let envelope = envelope.map_err(|error| format!("Could not read audio samples: {error}"))?;
    if !status.success() {
        return Err("FFmpeg could not decode the selected audio file.".into());
    }
    Ok(track_beats(&envelope))
}

fn onset_envelope(pcm: impl Read) -> io::Result<Vec<f32>> {
    let mut input = BufReader::new(pcm);
    let mut block = [0; 160 * 2];
    let mut low = 0.0;
    let mut previous = [0.0; 2];
    let mut baseline = [0.0; 2];
    let mut onsets = Vec::new();
    loop {
        match input.read_exact(&mut block) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(error) => return Err(error),
        }
        let mut energy = [0.0_f32; 2];
        for bytes in block.chunks_exact(2) {
            let value = i16::from_le_bytes([bytes[0], bytes[1]]) as f32 / 32768.0;
            low += 0.06 * (value - low);
            energy[0] += low * low;
            energy[1] += (value - low).powi(2);
        }
        let mut strength = 0.0;
        for (band, weight) in [1.0, 0.4].into_iter().enumerate() {
            let level = (energy[band] / 160.0).sqrt();
            let rise = (level - previous[band]).max(0.0);
            strength += weight * rise / (baseline[band] + 0.012 + 0.5 * level);
            baseline[band] += 0.04 * (level - baseline[band]);
            previous[band] = level;
        }
        onsets.push(strength);
    }
    Ok(onsets)
}

fn track_beats(onsets: &[f32]) -> Vec<f64> {
    let strongest = onsets.iter().copied().fold(0.0, f32::max);
    let threshold = (0.11_f32).max(strongest * 0.13);
    let peaks: Vec<_> = onsets
        .windows(3)
        .enumerate()
        .filter_map(|(i, w)| (w[1] >= threshold && w[1] > w[0] && w[1] >= w[2]).then_some(i + 1))
        .chain(
            (strongest >= threshold
                && onsets.first().is_some_and(|s| {
                    *s >= threshold && *s >= onsets.get(1).copied().unwrap_or(0.0)
                }))
            .then_some(0),
        )
        .collect();
    if peaks.len() < 3 {
        return Vec::new();
    }

    // Spread each attack by two hops so a little timing variation still votes for the same tempo.
    let mut spread = vec![0.0_f32; onsets.len()];
    for &i in &peaks {
        for (j, value) in spread
            .iter_mut()
            .enumerate()
            .take(i + 3)
            .skip(i.saturating_sub(2))
        {
            *value = value.max(onsets[i] * (1.0 - 0.25 * j.abs_diff(i) as f32));
        }
    }
    let correlation = |lag| {
        peaks
            .iter()
            .map(|&i| onsets[i] * spread.get(i + lag).copied().unwrap_or(0.0))
            .sum::<f32>()
    };
    let energy = peaks.iter().map(|&i| onsets[i].powi(2)).sum::<f32>();
    let scores: Vec<_> = (29..=101).map(correlation).collect();
    let best = scores[1..scores.len() - 1]
        .iter()
        .copied()
        .fold(0.0, f32::max);
    if best < 0.18 * energy {
        return Vec::new();
    }
    // Choose the first similarly strong local maximum to avoid marking every other beat.
    let Some(i) = scores
        .windows(3)
        .position(|w| w[1] >= 0.95 * best && w[1] >= w[0] && w[1] >= w[2])
    else {
        return Vec::new();
    };
    let [left, middle, right] = [scores[i], scores[i + 1], scores[i + 2]];
    let curve = left - 2.0 * middle + right;
    let fraction = if curve < 0.0 {
        (0.5 * (left - right) / curve).clamp(-0.5, 0.5)
    } else {
        0.0
    };
    let period = (i + 30) as f64 + fraction as f64;

    let mut attacks = vec![0.0_f32; onsets.len()];
    for i in peaks {
        attacks[i] = onsets[i];
    }
    let radius = (period * 0.15).clamp(4.0, 10.0);
    let nearby = |target: f64| {
        let start = (target - radius).ceil().max(0.0) as usize;
        let end = ((target + radius).floor() + 1.0).max(0.0) as usize;
        let rank =
            |i: usize| attacks[i] * (1.0 - 0.55 * (i as f64 - target).abs() as f32 / radius as f32);
        (start..end.min(attacks.len()))
            .filter(|&i| attacks[i] > 0.0)
            .max_by(|&a, &b| rank(a).total_cmp(&rank(b)))
    };
    let seed_strength = |i: usize| {
        let at = i as f64;
        let before = nearby(at - period).map_or(0.0, |j| attacks[j]);
        let after = nearby(at + period).map_or(0.0, |j| attacks[j]);
        attacks[i] * (before + after)
    };
    let Some(seed) = (0..attacks.len())
        .filter(|&i| attacks[i] > 0.0)
        .max_by(|&a, &b| seed_strength(a).total_cmp(&seed_strength(b)))
    else {
        return Vec::new();
    };
    let mut beats = vec![seed];
    for step in [-period, period] {
        let mut target = seed as f64 + step;
        while (-radius..attacks.len() as f64 + radius).contains(&target) {
            if let Some(beat) = nearby(target) {
                beats.push(beat);
                target = beat as f64;
            }
            target += step;
        }
    }
    if beats.len() < 3 {
        return Vec::new();
    }
    beats.sort_unstable();
    beats.into_iter().map(|i| i as f64 * HOP_SECONDS).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rhythmic_attacks_are_tracked_without_adding_beats_to_silence() {
        let mut onsets = vec![0.0; 700];
        let expected = [50, 101, 150, 200, 250, 450, 499, 550, 600];
        for index in expected {
            onsets[index] = 2.0;
        }
        onsets[325] = 1.5;
        assert_eq!(
            track_beats(&onsets),
            expected.map(|i| i as f64 * HOP_SECONDS)
        );
        assert!(track_beats(&[0.0; 600]).is_empty());
    }

    #[test]
    fn saved_beats_reopen_on_the_same_audio_and_follow_speed() {
        let mut project: Project = serde_json::from_value(serde_json::json!({
            "audio_tracks": [{"path":"music.wav","start":2.0,"length":3.0,"source_start":1.0,"speed":2.0}]
        })).unwrap();
        project.detected_beats.insert("music.wav".into(), vec![0.5, 1.0, 3.0, 4.0]);
        let mut reopened: Project = serde_json::from_slice(&serde_json::to_vec(&project).unwrap()).unwrap();
        let source = Source::active(&reopened, Some(0)).unwrap();
        assert_eq!(marks(&reopened, &source).within(0.0, 6.0).collect::<Vec<_>>(),
            [2.0, 3.0, 3.5]);
        reopened.audio_tracks[0].path = "replacement.wav".into();
        let source = Source::active(&reopened, Some(0)).unwrap();
        assert!(marks(&reopened, &source).is_empty());
    }

    #[test]
    fn trimmed_track_maps_only_visible_source_beats_to_timeline() {
        let source = Source {
            path: Path::new("click.wav"),
            start: 4.0,
            end: 6.0,
            source_start: 0.5,
            speed: 1.0,
        };
        let marks = Marks::new(&[0.0, 0.5, 1.0, 2.0, 2.5], &source);
        assert_eq!(marks.within(0.0, 10.0).collect::<Vec<_>>(), [4.0, 4.5, 5.5]);
        assert_eq!(marks.nearest(4.06, SNAP_SECONDS, 0.0, 6.0), Some(4.0));
        assert_eq!(marks.nearest(4.06, SNAP_SECONDS, 4.02, 6.0), None);
        assert_eq!(marks.nearest(4.15, SNAP_SECONDS, 0.0, 6.0), None);
    }

    #[test]
    #[ignore = "requires FFmpeg"]
    fn ffmpeg_decodes_a_click_track_into_beat_markers() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("click track.wav");
        let status = media::background_ffmpeg()
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                r"aevalsrc=if(lt(mod(t\,0.5)\,0.025)\,0.8*sin(2*PI*100*t)\,0):s=16000:d=6",
            ])
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success());
        let beats = detect(&path).unwrap();
        assert_eq!(beats.len(), 12, "{beats:?}");
        for (i, beat) in beats.into_iter().enumerate() {
            assert!((beat - i as f64 * 0.5).abs() <= 0.025, "beat {i}: {beat}");
        }
    }
}
