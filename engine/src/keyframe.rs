//! Per-lyric motion. These keyframes are evaluated once into ASS instructions
//! in the shared rendering pass; the native preview does NOT reimplement them.
use crate::model::{Lyric, LyricKeyframe};

fn finite(x: f32, fallback: f32) -> f32 {
    if x.is_finite() { x } else { fallback }
}

pub fn clean(line: &Lyric) -> Vec<LyricKeyframe> {
    let length = (line.end - line.start).max(0.0);
    let mut items: Vec<_> = line.keyframes.iter().take(64)
        .filter(|k| k.time.is_finite())
        .map(|k| {
            let mut v = k.clone();
            v.time = v.time.clamp(0.0, length);
            v.x_pct = finite(v.x_pct, 50.0).clamp(-100.0, 200.0);
            v.y_pct = finite(v.y_pct, 50.0).clamp(-100.0, 200.0);
            v.scale_pct = finite(v.scale_pct, 100.0).clamp(1.0, 500.0);
            v.opacity_pct = finite(v.opacity_pct, 100.0).clamp(0.0, 100.0);
            v.rotation_deg = finite(v.rotation_deg, 0.0).clamp(-1440.0, 1440.0);
            v
        }).collect();
    items.sort_by(|a,b| a.time.total_cmp(&b.time));
    items.dedup_by(|b,a| (a.time - b.time).abs() < 0.0001);
    items
}

fn eased(easing: &str, u: f64) -> f64 {
    let u = u.clamp(0.0, 1.0);
    match easing {
        "in" => u*u,
        "out" => u*(2.0-u),
        "inout" => u*u*(3.0-2.0*u),
        "hold" => 0.0,
        _ => u,
    }
}

fn mix(a: &LyricKeyframe, b: &LyricKeyframe, t: f64) -> LyricKeyframe {
    let u = eased(&a.easing, t) as f32;
    let interp = |x: f32,y: f32| x + (y-x)*u;
    LyricKeyframe { time: a.time + (b.time - a.time) * t,
        x_pct: interp(a.x_pct,b.x_pct), y_pct: interp(a.y_pct,b.y_pct),
        scale_pct: interp(a.scale_pct,b.scale_pct),
        opacity_pct: interp(a.opacity_pct,b.opacity_pct),
        rotation_deg: interp(a.rotation_deg,b.rotation_deg), easing: "linear".into() }
}

fn sample(keys: &[LyricKeyframe], at: f64, before: bool) -> LyricKeyframe {
    if keys.len() == 1 || at <= keys[0].time { return keys[0].clone(); }
    for pair in keys.windows(2) {
        let (a,b) = (&pair[0],&pair[1]);
        if at < b.time || (before && (at-b.time).abs() < 0.00001) {
            let delta = b.time-a.time;
            if delta <= 0.00001 { return b.clone(); }
            let u = ((at-a.time)/delta).clamp(0.0,1.0);
            return mix(a,b,if before && a.easing == "hold" { 0.0 } else { u });
        }
    }
    keys[keys.len()-1].clone()
}

/// Continuous slices; eased tracks use intermediate pieces so FFmpeg's linear
/// ASS transforms approximate the exact ease curve without a second renderer.
pub fn motion_slices(line: &Lyric, extra_cuts: &[f64]) -> Vec<(f64,f64,LyricKeyframe,LyricKeyframe)> {
    let keys = clean(line);
    let dur = (line.end - line.start).max(0.0);
    if keys.is_empty() || dur <= 0.0 { return Vec::new(); }
    let mut points = vec![0.0, dur];
    points.extend(extra_cuts.iter().copied().filter(|at| *at > 0.0 && *at < dur));
    for k in &keys { points.push(k.time); }
    for pair in keys.windows(2) {
        if matches!(pair[0].easing.as_str(), "in" | "out" | "inout") {
            for i in 1..6 {
                points.push(pair[0].time+(pair[1].time-pair[0].time)*i as f64/6.0);
            }
        }
    }
    points.sort_by(|a,b| a.total_cmp(b));
    points.dedup_by(|a,b| (*a-*b).abs() < 0.0001);
    points.windows(2)
        .map(|w| (w[0],w[1],sample(&keys,w[0],false),sample(&keys,w[1],true)))
        .collect()
}

/// Sample the same linear pieces used by ASS for preview pointer hit testing.
pub fn pose(line: &Lyric, at: f64) -> Option<LyricKeyframe> {
    let parts = motion_slices(line,&[]);
    let (start,end,from,to) = parts.iter().find(|(start,end,_,_)| at >= *start && at < *end)
        .or_else(|| parts.last())?;
    let mut linear = from.clone();
    linear.easing = "linear".into();
    Some(mix(&linear,to,((at-start)/(end-start)).clamp(0.0,1.0)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keyframes_split_duration_correctly() {
        let mut line = Lyric { confidence: None, reviewed: false, color: None, start: 2.0, end: 4.0,
            text: "TEST".into(), look: None, look_overrides: Default::default(), keyframes: vec![] };
        line.keyframes.push(LyricKeyframe { time: 0.0, x_pct: 10.0,
            easing: "inout".into(), ..Default::default() });
        line.keyframes.push(LyricKeyframe { time: 1.0, x_pct: 50.0,
            ..Default::default() });
        let parts = motion_slices(&line, &[]);
        assert!(parts.len() >= 7);
        assert!((parts[0].0 - 0.0).abs() < 1e-6);
        assert!((parts.last().unwrap().1 - 2.0).abs() < 1e-6);
        assert!((parts[0].2.x_pct - 10.0).abs() < 1e-6);
        assert!((parts.last().unwrap().3.x_pct - 50.0).abs() < 1e-6);
    }
    #[test]
    fn hold_ease_jumps_at_next_key() {
        let line = Lyric { confidence: None, reviewed: false, color: None, start: 0.0, end: 2.0, text: "HOLD".into(),
            look: None, look_overrides: Default::default(), keyframes: vec![LyricKeyframe { time: 0.0, x_pct: 10.0,
                easing: "hold".into(), ..Default::default() },
                LyricKeyframe { time: 1.0, x_pct: 90.0, ..Default::default() }] };
        let parts = motion_slices(&line, &[]);
        assert!((parts[0].3.x_pct - 10.0).abs() < 1e-5);
        assert!((parts[1].2.x_pct - 90.0).abs() < 1e-5);
    }
}
