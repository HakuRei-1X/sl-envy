//! Color helpers for the engine. They give exactly the bytes egui gives for the
//! same input, so renders keep the colors the editor shows.

/// Parses `#rgb`, `#rgba`, `#rrggbb` or `#rrggbbaa` into premultiplied sRGBA,
/// the same result as `egui::Color32::from_hex(..).to_array()`.
pub fn from_hex(hex: &str) -> Option<[u8; 4]> {
    let s = hex.strip_prefix('#')?;
    let double = |u: u8| (u << 4) | u;
    let [r, g, b, a] = match s.len() {
        3 => {
            let [r, gb] = u16::from_str_radix(s, 16).ok()?.to_be_bytes();
            [r, gb >> 4, gb & 0x0f, 0x0f].map(double)
        }
        4 => {
            let [rg, ba] = u16::from_str_radix(s, 16).ok()?.to_be_bytes();
            [rg >> 4, rg & 0x0f, ba >> 4, ba & 0x0f].map(double)
        }
        6 => {
            let [_, r, g, b] = u32::from_str_radix(s, 16).ok()?.to_be_bytes();
            [r, g, b, 255]
        }
        8 => u32::from_str_radix(s, 16).ok()?.to_be_bytes(),
        _ => return None,
    };
    Some(match a {
        0 => [0; 4],
        255 => [r, g, b, 255],
        a => {
            let alpha = f32::from(a) / 255.0;
            let [r, g, b] = [r, g, b].map(|v| round(f32::from(v) * alpha));
            [r, g, b, a]
        }
    })
}

/// Opaque sRGB for a hue, saturation and value in 0..1, the same result as
/// `egui::Color32::from(Hsva::new(h, s, v, 1.0))`.
pub fn from_hsv(h: f32, s: f32, v: f32) -> [u8; 3] {
    let h = (h.fract() + 1.0).fract();
    let s = s.clamp(0.0, 1.0);
    let f = h * 6.0 - (h * 6.0).floor();
    let p = v * (1.0 - s);
    let q = v * (1.0 - f * s);
    let t = v * (1.0 - (1.0 - f) * s);
    let linear = match (h * 6.0).floor() as i32 % 6 {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    };
    linear.map(gamma_u8)
}

fn gamma_u8(l: f32) -> u8 {
    if l <= 0.0 {
        0
    } else if l <= 0.003_130_8 {
        round(3294.6 * l)
    } else if l <= 1.0 {
        round(269.025 * l.powf(1.0 / 2.4) - 14.025)
    } else {
        255
    }
}

fn round(r: f32) -> u8 {
    (r + 0.5) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_colors_parse_like_the_editor() {
        assert_eq!(from_hex("#6e263d"), Some([0x6e, 0x26, 0x3d, 255]));
        assert_eq!(from_hex("#f0a"), Some([255, 0, 170, 255]));
        assert_eq!(from_hex("#ff000080"), Some([128, 0, 0, 128]));
        assert_eq!(from_hex("#0000"), Some([0; 4]));
        assert_eq!(from_hex("6e263d"), None);
        assert_eq!(from_hex("#12345"), None);
        assert_eq!(from_hex("#zzzzzz"), None);
    }

    #[test]
    fn hsv_matches_known_colors() {
        assert_eq!(from_hsv(0.0, 1.0, 1.0), [255, 0, 0]);
        assert_eq!(from_hsv(1.0 / 3.0, 1.0, 1.0), [0, 255, 0]);
        assert_eq!(from_hsv(0.5, 0.0, 0.5), [188, 188, 188]);
        assert_eq!(from_hsv(-0.25, 1.0, 1.0), from_hsv(0.75, 1.0, 1.0));
    }
}
