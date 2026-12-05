//! Perceptual OKLab color naming (backed by the MIT-licensed `meodai/color-names`
//! curated `bestOf` list) and HEX / OKLCH / RGB formatting helpers.

use std::sync::OnceLock;

const COLOR_NAMES_CSV: &str = include_str!("../../assets/colornames_bestof.csv");

struct NamedColor {
    name: &'static str,
    l: f32,
    a: f32,
    b: f32,
}

static COLOR_TABLE: OnceLock<Vec<NamedColor>> = OnceLock::new();

#[inline]
fn srgb_to_linear(c: u8) -> f32 {
    let x = c as f32 / 255.0;
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

/// Convert sRGB `[0..=255]` into Björn Ottosson's perceptual OKLab `(L, a, b)`.
#[inline]
pub fn rgb_to_oklab(rgb: [u8; 3]) -> (f32, f32, f32) {
    let r = srgb_to_linear(rgb[0]);
    let g = srgb_to_linear(rgb[1]);
    let b = srgb_to_linear(rgb[2]);

    let l = 0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b;
    let m = 0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b;
    let s = 0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b;

    let l_ = l.cbrt();
    let m_ = m.cbrt();
    let s_ = s.cbrt();

    let ok_l = 0.2104542553 * l_ + 0.7936177850 * m_ - 0.0040720468 * s_;
    let ok_a = 1.9779984951 * l_ - 2.4285922050 * m_ + 0.4505937099 * s_;
    let ok_b = 0.0259040371 * l_ + 0.7827717662 * m_ - 0.8086757660 * s_;
    (ok_l, ok_a, ok_b)
}

/// Convert sRGB `[0..=255]` into OKLCH `(L, C, H_deg)`.
#[inline]
pub fn rgb_to_oklch(rgb: [u8; 3]) -> (f32, f32, f32) {
    let (l, a, b) = rgb_to_oklab(rgb);
    let c = (a * a + b * b).sqrt();
    let mut h = b.atan2(a).to_degrees();
    if h < 0.0 {
        h += 360.0;
    }
    if c < 1e-4 {
        h = 0.0;
    }
    (l, c, h)
}

fn parse_hex_rgb(hex: &str) -> Option<[u8; 3]> {
    let s = hex.trim().strip_prefix('#').unwrap_or(hex.trim());
    if s.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&s[0..2], 16).ok()?;
    let g = u8::from_str_radix(&s[2..4], 16).ok()?;
    let b = u8::from_str_radix(&s[4..6], 16).ok()?;
    Some([r, g, b])
}

fn color_table() -> &'static [NamedColor] {
    COLOR_TABLE
        .get_or_init(|| {
            let mut out = Vec::with_capacity(5000);
            for line in COLOR_NAMES_CSV.lines().skip(1) {
                let Some((name, hex)) = line.rsplit_once(',') else {
                    continue;
                };
                let name = name.trim().trim_matches('"');
                if name.is_empty() {
                    continue;
                }
                if let Some(rgb) = parse_hex_rgb(hex) {
                    let (l, a, b) = rgb_to_oklab(rgb);
                    out.push(NamedColor { name, l, a, b });
                }
            }
            out
        })
        .as_slice()
}

/// Return the perceptually closest curated color name for an sRGB triple.
pub fn nearest_color_name(rgb: [u8; 3]) -> &'static str {
    let (l, a, b) = rgb_to_oklab(rgb);
    let mut best_name = "Unknown";
    let mut best_dist = f32::MAX;
    for entry in color_table() {
        let dl = entry.l - l;
        let da = entry.a - a;
        let db = entry.b - b;
        let d = dl * dl + da * da + db * db;
        if d < best_dist {
            best_dist = d;
            best_name = entry.name;
        }
    }
    best_name
}

pub fn format_hex(rgb: [u8; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2])
}

pub fn format_rgb(rgb: [u8; 3]) -> String {
    format!("rgb({}, {}, {})", rgb[0], rgb[1], rgb[2])
}

pub fn format_oklch(rgb: [u8; 3]) -> String {
    let (l, c, h) = rgb_to_oklch(rgb);
    format!("oklch({:.3} {:.3} {:.1})", l, c, h)
}

#[inline]
pub fn rgb_to_rgba_u32(rgb: [u8; 3]) -> u32 {
    ((rgb[0] as u32) << 24) | ((rgb[1] as u32) << 16) | ((rgb[2] as u32) << 8) | 0xff
}

/// Choose crisp, harmonizing `(title_rgba, hex_rgba, pill_bg_rgba, pill_fg_rgba)`
/// for text overlaid directly on a solid color swatch.
pub fn swatch_text_colors(rgb: [u8; 3]) -> (u32, u32, u32, u32) {
    let (ok_l, _, _) = rgb_to_oklab(rgb);
    if ok_l > 0.78 {
        // Light swatch (e.g. Frost #E6F1FA): use a deep tinted ink derived from the swatch.
        let r = ((rgb[0] as f32) * 0.32).round().clamp(0.0, 255.0) as u8;
        let g = ((rgb[1] as f32) * 0.32).round().clamp(0.0, 255.0) as u8;
        let b = ((rgb[2] as f32) * 0.32).round().clamp(0.0, 255.0) as u8;
        let primary = ((r as u32) << 24) | ((g as u32) << 16) | ((b as u32) << 8) | 0xee;
        let secondary = ((r as u32) << 24) | ((g as u32) << 16) | ((b as u32) << 8) | 0xb8;
        (primary, secondary, 0x0000001c, primary)
    } else {
        // Medium / dark swatch (e.g. Pistachio #B9C255, Iced Denim #5798D7): soft bright off-white.
        (0xfafaf8f0, 0xfafaf8c4, 0x00000038, 0xfafaf8f2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_table_loads_and_matches() {
        assert!(color_table().len() > 4000);
        assert_eq!(format_hex([0xb9, 0xc2, 0x55]), "#B9C255");
        assert_eq!(format_rgb([0xb9, 0xc2, 0x55]), "rgb(185, 194, 85)");
        let oklch = format_oklch([0xb9, 0xc2, 0x55]);
        assert!(oklch.starts_with("oklch("));
        let name = nearest_color_name([0xb9, 0xc2, 0x55]);
        assert!(!name.is_empty() && name != "Unknown");
    }
}
