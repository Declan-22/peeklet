//! Image/PDF asset loading and ink annotation rasterization/culling helpers.

use std::io::Cursor;
use std::sync::Arc;

use gpui::Path;
use image::{ImageDecoder, ImageEncoder};

use super::ink::{self, InkStroke};

pub(super) type InkPath = (u32, Path<gpui::Pixels>);
pub(super) const MAX_CACHED_INK_VERTICES: usize = 50_000;

pub(super) struct InkRenderCache {
    pub path: String,
    pub key: (u64, u32, u32, u32, u32, u32, u32),
    pub pen: Vec<InkPath>,
    pub highlighter: Vec<InkPath>,
}

pub(super) struct LoadedImage {
    pub image: Arc<gpui::Image>,
    pub width: u32,
    pub height: u32,
}

/// Non-destructive Camera Raw adjustments for an image tab.
/// Every slider lives in `-1.0..=1.0` with `0.0` as neutral/identity.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub(crate) struct ImageAdjustments {
    // Light
    pub brightness: f32,
    pub exposure: f32,
    pub contrast: f32,
    pub highlights: f32,
    pub shadows: f32,
    pub vignette: f32,
    // Color
    pub saturation: f32,
    pub vibrance: f32,
    pub temperature: f32,
    pub tint: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum RawSliderField {
    Brightness,
    Exposure,
    Contrast,
    Highlights,
    Shadows,
    Vignette,
    Saturation,
    Vibrance,
    Temperature,
    Tint,
}

impl RawSliderField {
    pub const LIGHT: [Self; 6] = [
        Self::Brightness,
        Self::Exposure,
        Self::Contrast,
        Self::Highlights,
        Self::Shadows,
        Self::Vignette,
    ];

    pub const COLOR: [Self; 4] = [
        Self::Saturation,
        Self::Vibrance,
        Self::Temperature,
        Self::Tint,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Brightness => "raw-slider-brightness",
            Self::Exposure => "raw-slider-exposure",
            Self::Contrast => "raw-slider-contrast",
            Self::Highlights => "raw-slider-highlights",
            Self::Shadows => "raw-slider-shadows",
            Self::Vignette => "raw-slider-vignette",
            Self::Saturation => "raw-slider-saturation",
            Self::Vibrance => "raw-slider-vibrance",
            Self::Temperature => "raw-slider-temperature",
            Self::Tint => "raw-slider-tint",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Brightness => "Brightness",
            Self::Exposure => "Exposure",
            Self::Contrast => "Contrast",
            Self::Highlights => "Highlights",
            Self::Shadows => "Shadows",
            Self::Vignette => "Vignette",
            Self::Saturation => "Saturation",
            Self::Vibrance => "Vibrance",
            Self::Temperature => "Temperature",
            Self::Tint => "Tint",
        }
    }

    pub fn format_value(self, v: f32) -> String {
        if matches!(self, Self::Exposure) {
            let ev = v * 2.0;
            if ev.abs() < 0.005 {
                "0.00".to_string()
            } else if ev > 0.0 {
                format!("+{ev:.2}")
            } else {
                format!("{ev:.2}")
            }
        } else {
            let pct = (v * 100.0).round() as i32;
            if pct == 0 {
                "0".to_string()
            } else if pct > 0 {
                format!("+{pct}")
            } else {
                format!("{pct}")
            }
        }
    }
}

impl ImageAdjustments {
    pub fn is_identity(&self) -> bool {
        let eps = 0.0005;
        self.brightness.abs() < eps
            && self.exposure.abs() < eps
            && self.contrast.abs() < eps
            && self.highlights.abs() < eps
            && self.shadows.abs() < eps
            && self.vignette.abs() < eps
            && self.saturation.abs() < eps
            && self.vibrance.abs() < eps
            && self.temperature.abs() < eps
            && self.tint.abs() < eps
    }

    pub fn get(&self, field: RawSliderField) -> f32 {
        match field {
            RawSliderField::Brightness => self.brightness,
            RawSliderField::Exposure => self.exposure,
            RawSliderField::Contrast => self.contrast,
            RawSliderField::Highlights => self.highlights,
            RawSliderField::Shadows => self.shadows,
            RawSliderField::Vignette => self.vignette,
            RawSliderField::Saturation => self.saturation,
            RawSliderField::Vibrance => self.vibrance,
            RawSliderField::Temperature => self.temperature,
            RawSliderField::Tint => self.tint,
        }
    }

    pub fn set(&mut self, field: RawSliderField, val: f32) {
        let v = val.clamp(-1.0, 1.0);
        match field {
            RawSliderField::Brightness => self.brightness = v,
            RawSliderField::Exposure => self.exposure = v,
            RawSliderField::Contrast => self.contrast = v,
            RawSliderField::Highlights => self.highlights = v,
            RawSliderField::Shadows => self.shadows = v,
            RawSliderField::Vignette => self.vignette = v,
            RawSliderField::Saturation => self.saturation = v,
            RawSliderField::Vibrance => self.vibrance = v,
            RawSliderField::Temperature => self.temperature = v,
            RawSliderField::Tint => self.tint = v,
        }
    }
}

/// Downscaled RGBA proxy cached per open image for real-time 60fps Camera Raw
/// slider previews without decoding or processing full 4K+ originals on every tick.
#[derive(Clone)]
pub(super) struct ImagePreviewProxy {
    pub rgba: Arc<Vec<u8>>,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, Default)]
pub(super) struct PdfMetadata {
    pub page_count: usize,
    pub version: String,
    pub title: Option<String>,
    pub author: Option<String>,
}

/// A positioned text run on a PDF page, stored in normalized top-down `[0..1]`
/// page coordinates so hit-testing and highlight overlays scale cleanly.
#[derive(Clone, Debug)]
pub(super) struct PdfTextSpan {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub text: String,
}

use crate::theme::ThemeMode;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PdfColorPalette {
    pub bg: [u8; 3],
    pub text: [u8; 3],
}

impl PdfColorPalette {
    pub fn bg_rgba(self) -> u32 {
        ((self.bg[0] as u32) << 24)
            | ((self.bg[1] as u32) << 16)
            | ((self.bg[2] as u32) << 8)
            | 0xff
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PdfColorPreset {
    Default,
    Theme,
    Red,
    Orange,
    Yellow,
    Green,
    Blue,
    Purple,
    Pink,
}

impl PdfColorPreset {
    pub const ALL: [Self; 9] = [
        Self::Default,
        Self::Theme,
        Self::Red,
        Self::Orange,
        Self::Yellow,
        Self::Green,
        Self::Blue,
        Self::Purple,
        Self::Pink,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Theme => "theme",
            Self::Red => "red",
            Self::Orange => "orange",
            Self::Yellow => "yellow",
            Self::Green => "green",
            Self::Blue => "blue",
            Self::Purple => "purple",
            Self::Pink => "pink",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "theme" => Self::Theme,
            "red" => Self::Red,
            "orange" => Self::Orange,
            "yellow" => Self::Yellow,
            "green" => Self::Green,
            "blue" => Self::Blue,
            "purple" => Self::Purple,
            "pink" => Self::Pink,
            _ => Self::Default,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::Theme => "Theme",
            Self::Red => "Red",
            Self::Orange => "Orange",
            Self::Yellow => "Yellow",
            Self::Green => "Green",
            Self::Blue => "Blue",
            Self::Purple => "Purple",
            Self::Pink => "Pink",
        }
    }

    /// 0xRRGGBB swatch preview color for the color picker chip.
    pub fn chip_rgb(self) -> u32 {
        match self {
            Self::Default => 0xffffff,
            Self::Theme => 0xf9f8f6,
            Self::Red => 0xe05252,
            Self::Orange => 0xe68a3e,
            Self::Yellow => 0xd9b44a,
            Self::Green => 0x5ca368,
            Self::Blue => 0x5289d6,
            Self::Purple => 0x946ad6,
            Self::Pink => 0xd96b9e,
        }
    }

    /// Resolve the `(bg, text)` recolor palette for the current light/dark mode.
    /// Returns `None` for `Default` (render original unmodified PDF pixels).
    pub fn palette(self, mode: ThemeMode) -> Option<PdfColorPalette> {
        let dark = mode == ThemeMode::Dark;
        match (self, dark) {
            (Self::Default, _) => None,
            (Self::Theme, false) => Some(PdfColorPalette {
                bg: [0xf9, 0xf8, 0xf6],
                text: [0x20, 0x1f, 0x1c],
            }),
            (Self::Theme, true) => Some(PdfColorPalette {
                bg: [0x1c, 0x1c, 0x19],
                text: [0xe2, 0xe1, 0xdd],
            }),
            (Self::Red, false) => Some(PdfColorPalette {
                bg: [0xfd, 0xf2, 0xf2],
                text: [0x4a, 0x15, 0x18],
            }),
            (Self::Red, true) => Some(PdfColorPalette {
                bg: [0x26, 0x18, 0x19],
                text: [0xf6, 0xd8, 0xd8],
            }),
            (Self::Orange, false) => Some(PdfColorPalette {
                bg: [0xfd, 0xf4, 0xec],
                text: [0x47, 0x24, 0x0e],
            }),
            (Self::Orange, true) => Some(PdfColorPalette {
                bg: [0x26, 0x1c, 0x15],
                text: [0xf6, 0xe1, 0xd0],
            }),
            (Self::Yellow, false) => Some(PdfColorPalette {
                bg: [0xfc, 0xf8, 0xe8],
                text: [0x3d, 0x30, 0x10],
            }),
            (Self::Yellow, true) => Some(PdfColorPalette {
                bg: [0x24, 0x21, 0x16],
                text: [0xf2, 0xe9, 0xc9],
            }),
            (Self::Green, false) => Some(PdfColorPalette {
                bg: [0xf1, 0xf8, 0xf2],
                text: [0x16, 0x36, 0x1d],
            }),
            (Self::Green, true) => Some(PdfColorPalette {
                bg: [0x17, 0x23, 0x1a],
                text: [0xd5, 0xeb, 0xd9],
            }),
            (Self::Blue, false) => Some(PdfColorPalette {
                bg: [0xf0, 0xf5, 0xfd],
                text: [0x12, 0x29, 0x4a],
            }),
            (Self::Blue, true) => Some(PdfColorPalette {
                bg: [0x16, 0x1e, 0x29],
                text: [0xd6, 0xe4, 0xf7],
            }),
            (Self::Purple, false) => Some(PdfColorPalette {
                bg: [0xf5, 0xf2, 0xfd],
                text: [0x2b, 0x18, 0x4a],
            }),
            (Self::Purple, true) => Some(PdfColorPalette {
                bg: [0x1f, 0x19, 0x29],
                text: [0xe4, 0xd9, 0xf7],
            }),
            (Self::Pink, false) => Some(PdfColorPalette {
                bg: [0xfd, 0xf1, 0xf7],
                text: [0x4a, 0x16, 0x31],
            }),
            (Self::Pink, true) => Some(PdfColorPalette {
                bg: [0x28, 0x18, 0x21],
                text: [0xf7, 0xd8, 0xe8],
            }),
        }
    }
}

/// Halo-free PDF pixel recolor + RGBA→BGRA8 swizzle in a single pass.
///
/// Near-achromatic pixels (`sat < 0.12`, including antialiased glyph fringe)
/// are lerped cleanly between `palette.text` and `palette.bg` by luminance so
/// dark-mode text never gets a dark halo. Genuinely saturated pixels (photos,
/// charts, logos) blend smoothly back toward their original color above the
/// saturation threshold.
pub(super) fn recolor_rgba_to_bgra(buf: &mut [u8], palette: Option<PdfColorPalette>) {
    let Some(p) = palette else {
        for px in buf.chunks_exact_mut(4) {
            px.swap(0, 2);
        }
        return;
    };
    let (bg_r, bg_g, bg_b) = (p.bg[0] as f32, p.bg[1] as f32, p.bg[2] as f32);
    let (tx_r, tx_g, tx_b) = (p.text[0] as f32, p.text[1] as f32, p.text[2] as f32);
    const SAT_THRESHOLD: f32 = 0.12;
    const INV_SAT_RANGE: f32 = 1.0 / (1.0 - SAT_THRESHOLD);

    for px in buf.chunks_exact_mut(4) {
        let r = px[0] as f32;
        let g = px[1] as f32;
        let b = px[2] as f32;
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let lum = (max + min) * (1.0 / 510.0);
        let sat = if max == 0.0 { 0.0 } else { (max - min) / max };

        let mapped_r = tx_r + (bg_r - tx_r) * lum;
        let mapped_g = tx_g + (bg_g - tx_g) * lum;
        let mapped_b = tx_b + (bg_b - tx_b) * lum;

        let (out_r, out_g, out_b) = if sat < SAT_THRESHOLD {
            (mapped_r, mapped_g, mapped_b)
        } else {
            let blend = ((sat - SAT_THRESHOLD) * INV_SAT_RANGE).min(1.0);
            (
                mapped_r + (r - mapped_r) * blend,
                mapped_g + (g - mapped_g) * blend,
                mapped_b + (b - mapped_b) * blend,
            )
        };
        px[0] = out_b.round().clamp(0.0, 255.0) as u8;
        px[1] = out_g.round().clamp(0.0, 255.0) as u8;
        px[2] = out_r.round().clamp(0.0, 255.0) as u8;
    }
}

#[derive(Clone)]
pub(super) struct RenderedPdfPage {
    pub image: Arc<gpui::RenderImage>,
    pub width: u32,
    pub height: u32,
}

pub(super) struct PdfDocState {
    pub meta: PdfMetadata,
    /// Shared raw PDF bytes for on-demand virtualized page rasterization.
    pub bytes: Arc<Vec<u8>>,
    /// Intrinsic `(width_pt, height_pt)` for each page.
    pub page_sizes: Vec<(f32, f32)>,
    /// Bounded window of full-resolution rendered pages around the current
    /// viewport (off-screen pages are evicted to keep RAM low).
    pub pages: std::collections::HashMap<usize, RenderedPdfPage>,
    /// Page indices currently being rasterized on a background thread.
    pub pending_pages: std::collections::HashSet<usize>,
    /// Lightweight low-res (`<= 240px`) thumbnails for the sidebar panel.
    pub thumbnails: Vec<Option<RenderedPdfPage>>,
    /// Whether the background thumbnail streamer is currently running.
    pub thumbs_loading: bool,
    /// Positioned text spans per page for selection and copying.
    pub page_texts: Vec<Vec<PdfTextSpan>>,
    /// Vertical scroll offset (px) in the virtualized PDF viewport.
    pub scroll_offset: f32,
    /// Vertical scroll offset (px) in the virtualized sidebar thumbnail strip.
    pub thumb_scroll_offset: f32,
    /// Currently visible / selected page index (0-based).
    pub active_page: usize,
    /// Evicted GPU images queued for `window.drop_image(...)` on next paint.
    pub evicted_images: Vec<Arc<gpui::RenderImage>>,
    /// Display-to-source page index mapping (`page_order[display_slot] = src_idx`).
    pub page_order: Vec<usize>,
    /// Last saved page order (on disk); used to compute dirty state.
    pub saved_page_order: Vec<usize>,
    /// Undo stack of previous `page_order` snapshots.
    pub order_undo: Vec<Vec<usize>>,
    /// Redo stack of undone `page_order` snapshots.
    pub order_redo: Vec<Vec<usize>>,
    /// Currently selected display slot indices in the PDF Pages sidebar.
    pub selected_pages: std::collections::BTreeSet<usize>,
    /// Anchor display slot index for Shift+Click range selection.
    pub selection_anchor: Option<usize>,
    /// True when `bytes` were mutated in memory (e.g. cross-PDF paste) and
    /// haven't been saved to disk yet.
    pub saved_bytes_dirty: bool,
    /// The `PdfColorPalette` used for currently cached `pages` and `thumbnails`.
    pub rendered_palette: Option<PdfColorPalette>,
}

pub(super) struct PdfDocSummary {
    pub meta: PdfMetadata,
    pub page_sizes: Vec<(f32, f32)>,
    pub page_texts: Vec<Vec<PdfTextSpan>>,
    pub bytes: Arc<Vec<u8>>,
}

fn lopdf_info_string(doc: &lopdf::Document, key: &[u8]) -> Option<String> {
    let info_ref = doc.trailer.get(b"Info").ok()?;
    let info_dict = match info_ref {
        lopdf::Object::Reference(id) => doc.get_object(*id).ok()?.as_dict().ok()?,
        lopdf::Object::Dictionary(dict) => dict,
        _ => return None,
    };
    let obj = info_dict.get(key).ok()?;
    let bytes = match obj {
        lopdf::Object::String(b, _) => b.as_slice(),
        _ => return None,
    };
    let s = if bytes.len() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    };
    let trimmed = s.trim().to_string();
    (!trimmed.is_empty()).then_some(trimmed)
}

fn obj_as_f32(obj: &lopdf::Object) -> Option<f32> {
    match obj {
        lopdf::Object::Real(v) => Some(*v),
        lopdf::Object::Integer(v) => Some(*v as f32),
        _ => None,
    }
}

fn page_media_box(doc: &lopdf::Document, page_id: lopdf::ObjectId) -> (f32, f32, f32, f32) {
    let mut cur = Some(page_id);
    let mut depth = 0;
    while let Some(id) = cur {
        if depth > 16 {
            break;
        }
        depth += 1;
        let Ok(dict) = doc.get_object(id).and_then(|o| o.as_dict()) else {
            break;
        };
        if let Ok(arr) = dict.get(b"CropBox").or_else(|_| dict.get(b"MediaBox")) {
            let resolved = match arr {
                lopdf::Object::Reference(r) => doc.get_object(*r).ok(),
                other => Some(other),
            };
            if let Some(lopdf::Object::Array(items)) = resolved {
                if items.len() == 4 {
                    if let (Some(x0), Some(y0), Some(x1), Some(y1)) = (
                        obj_as_f32(&items[0]),
                        obj_as_f32(&items[1]),
                        obj_as_f32(&items[2]),
                        obj_as_f32(&items[3]),
                    ) {
                        if (x1 - x0).abs() > 1.0 && (y1 - y0).abs() > 1.0 {
                            return (x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1));
                        }
                    }
                }
            }
        }
        cur = dict
            .get(b"Parent")
            .ok()
            .and_then(|p| p.as_reference().ok());
    }
    (0.0, 0.0, 612.0, 792.0)
}

fn mat_mul(a: [f32; 6], b: [f32; 6]) -> [f32; 6] {
    [
        a[0] * b[0] + a[2] * b[1],
        a[1] * b[0] + a[3] * b[1],
        a[0] * b[2] + a[2] * b[3],
        a[1] * b[2] + a[3] * b[3],
        a[0] * b[4] + a[2] * b[5] + a[4],
        a[1] * b[4] + a[3] * b[5] + a[5],
    ]
}

fn decode_pdf_text_bytes(bytes: &[u8]) -> String {
    if bytes.len() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    // Filter out non-printable control bytes while preserving readable Latin/UTF-8 text.
    match std::str::from_utf8(bytes) {
        Ok(s) => s.chars().filter(|&c| !c.is_control() || c == '\t').collect(),
        Err(_) => bytes
            .iter()
            .filter_map(|&b| {
                if b >= 0x20 && b != 0x7f {
                    Some(b as char)
                } else {
                    None
                }
            })
            .collect(),
    }
}

/// Parsed PDF `/ToUnicode` CMap (ISO 32000 §9.10.2).
///
/// Per the PDF spec, text extraction must consult `/ToUnicode` *before*
/// `/Encoding`, because subset fonts frequently store shifted glyph/char codes
/// in the content stream and rely on `/ToUnicode` for the true Unicode mapping.
struct PdfToUnicodeMap {
    /// Allowed byte lengths for character codes (from `codespacerange`), ordered longest-first.
    code_lengths: Vec<usize>,
    /// Map from `(code_byte_len, code_value)` to decoded Unicode string.
    map: std::collections::HashMap<(usize, u32), String>,
}

impl PdfToUnicodeMap {
    fn from_font_dict(doc: &lopdf::Document, font_dict: &lopdf::Dictionary) -> Option<Self> {
        let obj = font_dict.get(b"ToUnicode").ok()?;
        let stream = match obj {
            lopdf::Object::Reference(id) => doc.get_object(*id).ok()?.as_stream().ok()?,
            lopdf::Object::Stream(s) => s,
            _ => return None,
        };
        let raw = stream
            .decompressed_content()
            .unwrap_or_else(|_| stream.content.clone());
        let text = String::from_utf8_lossy(&raw);
        Self::parse(&text)
    }

    fn parse(cmap: &str) -> Option<Self> {
        let mut code_lengths: Vec<usize> = Vec::new();
        let mut map: std::collections::HashMap<(usize, u32), String> =
            std::collections::HashMap::new();

        // Parse `begincodespacerange` .. `endcodespacerange`
        for section in cmap_sections(cmap, "begincodespacerange", "endcodespacerange") {
            let hexes = extract_hex_tokens(section);
            for pair in hexes.chunks_exact(2) {
                let byte_len = (pair[0].len() / 2).clamp(1, 4);
                if !code_lengths.contains(&byte_len) {
                    code_lengths.push(byte_len);
                }
            }
        }

        // Parse `beginbfchar` .. `endbfchar`
        for section in cmap_sections(cmap, "beginbfchar", "endbfchar") {
            let hexes = extract_hex_tokens(section);
            for pair in hexes.chunks_exact(2) {
                if let (Some((len, code)), Some(decoded)) =
                    (parse_hex_code(pair[0]), decode_utf16_hex(pair[1]))
                {
                    if !code_lengths.contains(&len) {
                        code_lengths.push(len);
                    }
                    map.insert((len, code), decoded);
                }
            }
        }

        // Parse `beginbfrange` .. `endbfrange`
        for section in cmap_sections(cmap, "beginbfrange", "endbfrange") {
            let mut pos = 0;
            let bytes = section.as_bytes();
            while let Some((start_hex, p1)) = next_hex_token(section, pos) {
                let Some((end_hex, p2)) = next_hex_token(section, p1) else {
                    break;
                };
                pos = p2;
                let Some((len, start_code)) = parse_hex_code(start_hex) else {
                    continue;
                };
                let Some((_, end_code)) = parse_hex_code(end_hex) else {
                    continue;
                };
                if !code_lengths.contains(&len) {
                    code_lengths.push(len);
                }
                // Skip whitespace to see if destination is `[<...> <...>]` or `<...>`.
                while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
                    pos += 1;
                }
                if pos < bytes.len() && bytes[pos] == b'[' {
                    let Some(close) = section[pos..].find(']') else {
                        break;
                    };
                    let arr_slice = &section[pos + 1..pos + close];
                    let dsts = extract_hex_tokens(arr_slice);
                    for (offset, dst_hex) in dsts.into_iter().enumerate() {
                        let code = start_code.saturating_add(offset as u32);
                        if code > end_code {
                            break;
                        }
                        if let Some(decoded) = decode_utf16_hex(dst_hex) {
                            map.insert((len, code), decoded);
                        }
                    }
                    pos += close + 1;
                } else if let Some((dst_hex, p3)) = next_hex_token(section, pos) {
                    pos = p3;
                    let count = end_code.saturating_sub(start_code).min(4096);
                    if let Ok(base_val) = u32::from_str_radix(dst_hex, 16) {
                        for offset in 0..=count {
                            let code = start_code + offset;
                            let target = base_val.wrapping_add(offset);
                            if let Some(ch) = char::from_u32(target) {
                                map.insert((len, code), ch.to_string());
                            }
                        }
                    }
                }
            }
        }

        if map.is_empty() {
            return None;
        }
        code_lengths.sort_unstable_by(|a, b| b.cmp(a));
        Some(Self { code_lengths, map })
    }

    fn decode(&self, bytes: &[u8]) -> Option<String> {
        let mut out = String::new();
        let mut i = 0;
        let mut mapped_any = false;
        while i < bytes.len() {
            let mut matched = false;
            for &len in &self.code_lengths {
                if i + len <= bytes.len() {
                    let mut code = 0u32;
                    for &b in &bytes[i..i + len] {
                        code = (code << 8) | (b as u32);
                    }
                    if let Some(s) = self.map.get(&(len, code)) {
                        out.push_str(s);
                        i += len;
                        matched = true;
                        mapped_any = true;
                        break;
                    }
                }
            }
            if !matched {
                let step = self.code_lengths.last().copied().unwrap_or(1).min(bytes.len() - i);
                if step == 1 && bytes[i] >= 0x20 && bytes[i] != 0x7f {
                    out.push(bytes[i] as char);
                }
                i += step.max(1);
            }
        }
        mapped_any.then_some(out)
    }
}

fn cmap_sections<'a>(text: &'a str, start_kw: &str, end_kw: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(s) = rest.find(start_kw) {
        let after_start = &rest[s + start_kw.len()..];
        let Some(e) = after_start.find(end_kw) else {
            break;
        };
        out.push(&after_start[..e]);
        rest = &after_start[e + end_kw.len()..];
    }
    out
}

fn next_hex_token<'a>(s: &'a str, from: usize) -> Option<(&'a str, usize)> {
    let rel_start = s[from..].find('<')?;
    let start = from + rel_start + 1;
    let rel_end = s[start..].find('>')?;
    let end = start + rel_end;
    Some((s[start..end].trim(), end + 1))
}

fn extract_hex_tokens(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some((tok, next)) = next_hex_token(s, pos) {
        if !tok.is_empty() {
            out.push(tok);
        }
        pos = next;
    }
    out
}

fn parse_hex_code(hex: &str) -> Option<(usize, u32)> {
    let clean: String = hex.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if clean.is_empty() || clean.len() > 8 {
        return None;
    }
    let byte_len = clean.len().div_ceil(2);
    let val = u32::from_str_radix(&clean, 16).ok()?;
    Some((byte_len, val))
}

fn decode_utf16_hex(hex: &str) -> Option<String> {
    let clean: String = hex.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if clean.is_empty() {
        return None;
    }
    if clean.len() <= 4 {
        let val = u32::from_str_radix(&clean, 16).ok()?;
        return char::from_u32(val).map(|c| c.to_string());
    }
    let mut units = Vec::with_capacity(clean.len() / 4);
    let bytes = clean.as_bytes();
    let mut i = 0;
    while i + 4 <= bytes.len() {
        if let Ok(u) = u16::from_str_radix(std::str::from_utf8(&bytes[i..i + 4]).ok()?, 16) {
            units.push(u);
        }
        i += 4;
    }
    if units.is_empty() {
        None
    } else {
        Some(String::from_utf16_lossy(&units))
    }
}

/// Extract positioned text spans for a single page using `/ToUnicode` CMaps
/// first (per ISO 32000 §9.10.2), falling back to `lopdf` font encodings.
fn extract_lopdf_page_spans(doc: &lopdf::Document, page_id: lopdf::ObjectId) -> Vec<PdfTextSpan> {
    let (mb_x0, mb_y0, mb_x1, mb_y1) = page_media_box(doc, page_id);
    let page_w = (mb_x1 - mb_x0).max(1.0);
    let page_h = (mb_y1 - mb_y0).max(1.0);

    let raw_content = doc.get_page_content(page_id);
    if raw_content.is_empty() {
        return Vec::new();
    }
    let Ok(content) = lopdf::content::Content::decode(&raw_content) else {
        return Vec::new();
    };

    let fonts = doc.get_page_fonts(page_id).unwrap_or_default();
    let mut to_unicode_maps: std::collections::HashMap<Vec<u8>, PdfToUnicodeMap> =
        std::collections::HashMap::new();
    let mut encodings: std::collections::HashMap<Vec<u8>, lopdf::Encoding> =
        std::collections::HashMap::new();
    for (name, font_dict) in &fonts {
        if let Some(cmap) = PdfToUnicodeMap::from_font_dict(doc, font_dict) {
            to_unicode_maps.insert(name.clone(), cmap);
        }
        if let Ok(enc) = font_dict.get_font_encoding(doc) {
            encodings.insert(name.clone(), enc);
        }
    }

    let mut spans: Vec<PdfTextSpan> = Vec::new();
    let mut ctm_stack: Vec<[f32; 6]> = Vec::new();
    let mut ctm: [f32; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let mut tm: [f32; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let mut tlm: [f32; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let mut font_size: f32 = 12.0;
    let mut leading: f32 = 14.0;
    let mut cur_font: Vec<u8> = Vec::new();

    let decode_with_font = |bytes: &[u8],
                            cur_font: &[u8],
                            to_unicode_maps: &std::collections::HashMap<Vec<u8>, PdfToUnicodeMap>,
                            encodings: &std::collections::HashMap<Vec<u8>, lopdf::Encoding>|
     -> String {
        if let Some(cmap) = to_unicode_maps.get(cur_font) {
            if let Some(decoded) = cmap.decode(bytes) {
                let cleaned: String = decoded
                    .chars()
                    .filter(|&c| !c.is_control() || c == '\t')
                    .collect();
                if !cleaned.is_empty() {
                    return cleaned;
                }
            }
        }
        if let Some(enc) = encodings.get(cur_font) {
            if let Ok(decoded) = lopdf::Document::decode_text(enc, bytes) {
                let cleaned: String = decoded
                    .chars()
                    .filter(|&c| !c.is_control() || c == '\t')
                    .collect();
                if !cleaned.is_empty() {
                    return cleaned;
                }
            }
        }
        decode_pdf_text_bytes(bytes)
    };

    for op in &content.operations {
        match op.operator.as_str() {
            "q" => ctm_stack.push(ctm),
            "Q" => {
                if let Some(prev) = ctm_stack.pop() {
                    ctm = prev;
                }
            }
            "cm" if op.operands.len() == 6 => {
                if let (Some(a), Some(b), Some(c), Some(d), Some(e), Some(f)) = (
                    obj_as_f32(&op.operands[0]),
                    obj_as_f32(&op.operands[1]),
                    obj_as_f32(&op.operands[2]),
                    obj_as_f32(&op.operands[3]),
                    obj_as_f32(&op.operands[4]),
                    obj_as_f32(&op.operands[5]),
                ) {
                    ctm = mat_mul(ctm, [a, b, c, d, e, f]);
                }
            }
            "BT" => {
                tm = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
                tlm = tm;
            }
            "ET" => {}
            "Tf" if op.operands.len() >= 2 => {
                if let Ok(name) = op.operands[0].as_name() {
                    cur_font = name.to_vec();
                }
                if let Some(sz) = obj_as_f32(&op.operands[1]) {
                    if sz.abs() > 0.1 {
                        font_size = sz.abs();
                    }
                }
            }
            "TL" if !op.operands.is_empty() => {
                if let Some(l) = obj_as_f32(&op.operands[0]) {
                    leading = l;
                }
            }
            "Tm" if op.operands.len() == 6 => {
                if let (Some(a), Some(b), Some(c), Some(d), Some(e), Some(f)) = (
                    obj_as_f32(&op.operands[0]),
                    obj_as_f32(&op.operands[1]),
                    obj_as_f32(&op.operands[2]),
                    obj_as_f32(&op.operands[3]),
                    obj_as_f32(&op.operands[4]),
                    obj_as_f32(&op.operands[5]),
                ) {
                    tm = [a, b, c, d, e, f];
                    tlm = tm;
                }
            }
            "Td" if op.operands.len() >= 2 => {
                if let (Some(tx), Some(ty)) = (
                    obj_as_f32(&op.operands[0]),
                    obj_as_f32(&op.operands[1]),
                ) {
                    tlm = mat_mul(tlm, [1.0, 0.0, 0.0, 1.0, tx, ty]);
                    tm = tlm;
                }
            }
            "TD" if op.operands.len() >= 2 => {
                if let (Some(tx), Some(ty)) = (
                    obj_as_f32(&op.operands[0]),
                    obj_as_f32(&op.operands[1]),
                ) {
                    leading = -ty;
                    tlm = mat_mul(tlm, [1.0, 0.0, 0.0, 1.0, tx, ty]);
                    tm = tlm;
                }
            }
            "T*" => {
                tlm = mat_mul(tlm, [1.0, 0.0, 0.0, 1.0, 0.0, -leading]);
                tm = tlm;
            }
            "Tj" | "'" | "\"" | "TJ" => {
                if op.operator == "'" || op.operator == "\"" {
                    tlm = mat_mul(tlm, [1.0, 0.0, 0.0, 1.0, 0.0, -leading]);
                    tm = tlm;
                }
                let mut text = String::new();
                let mut kern_shift_pt = 0.0_f32;
                match op.operator.as_str() {
                    "TJ" => {
                        if let Some(lopdf::Object::Array(items)) = op.operands.first() {
                            for item in items {
                                match item {
                                    lopdf::Object::String(b, _) => {
                                        text.push_str(&decode_with_font(
                                            b,
                                            &cur_font,
                                            &to_unicode_maps,
                                            &encodings,
                                        ));
                                    }
                                    _ => {
                                        if let Some(adj) = obj_as_f32(item) {
                                            // Large negative kerning in PDF TJ arrays represents a word space.
                                            if adj < -180.0 && !text.ends_with(' ') && !text.is_empty() {
                                                text.push(' ');
                                            }
                                            kern_shift_pt -= (adj / 1000.0) * font_size;
                                        }
                                    }
                                }
                            }
                        }
                    }
                    _ => {
                        let str_idx = if op.operator == "\"" { 2 } else { 0 };
                        if let Some(lopdf::Object::String(b, _)) = op.operands.get(str_idx) {
                            text.push_str(&decode_with_font(
                                b,
                                &cur_font,
                                &to_unicode_maps,
                                &encodings,
                            ));
                        }
                    }
                }
                if text.trim().is_empty() {
                    continue;
                }
                let combined = mat_mul(ctm, tm);
                let scale_x = (combined[0].hypot(combined[1])).max(0.01);
                let scale_y = (combined[2].hypot(combined[3])).max(0.01);
                let eff_h = (font_size * scale_y).clamp(4.0, page_h * 0.5);
                let px_x = combined[4];
                let px_y = combined[5];
                let est_w = (text.chars().count() as f32 * font_size * 0.52 + kern_shift_pt)
                    .max(font_size * 0.4)
                    * scale_x;

                let nx0 = ((px_x - mb_x0) / page_w).clamp(0.0, 1.0);
                let nx1 = ((px_x + est_w - mb_x0) / page_w).clamp(nx0, 1.0);
                let ny0 = (1.0 - (px_y + eff_h * 0.88 - mb_y0) / page_h).clamp(0.0, 1.0);
                let ny1 = (1.0 - (px_y - eff_h * 0.22 - mb_y0) / page_h).clamp(ny0, 1.0);

                // Advance text matrix horizontally by the rendered text width.
                tm = mat_mul(
                    tm,
                    [1.0, 0.0, 0.0, 1.0, est_w / scale_x.max(0.01), 0.0],
                );

                // Merge with previous span if directly adjacent on the same line.
                if let Some(prev) = spans.last_mut() {
                    let same_line = (prev.y0 - ny0).abs() < (ny1 - ny0).max(0.008) * 0.55;
                    let gap = nx0 - prev.x1;
                    if same_line && gap >= -0.006 && gap < 0.018 {
                        if gap > 0.003 && !prev.text.ends_with(' ') && !text.starts_with(' ') {
                            prev.text.push(' ');
                        }
                        prev.text.push_str(&text);
                        prev.x1 = prev.x1.max(nx1);
                        prev.y0 = prev.y0.min(ny0);
                        prev.y1 = prev.y1.max(ny1);
                        continue;
                    }
                }
                spans.push(PdfTextSpan {
                    x0: nx0,
                    y0: ny0,
                    x1: nx1,
                    y1: ny1,
                    text,
                });
            }
            _ => {}
        }
    }

    spans
}

/// Fast initial PDF load (~20ms): inspects metadata & positioned text via `lopdf`
/// and reads page dimensions via `hayro`, without rasterizing any pixels yet.
pub(super) fn load_pdf_summary(path: &str) -> Option<PdfDocSummary> {
    let bytes = Arc::new(std::fs::read(path).ok()?);
    load_pdf_summary_from_bytes(bytes)
}

pub(super) fn load_pdf_summary_from_bytes(bytes: Arc<Vec<u8>>) -> Option<PdfDocSummary> {
    const MAX_PDF_PAGES: usize = 128;

    let mut meta = PdfMetadata::default();
    let mut page_texts: Vec<Vec<PdfTextSpan>> = Vec::new();
    if let Ok(doc) = lopdf::Document::load_mem(&bytes) {
        let page_map = doc.get_pages();
        meta.page_count = page_map.len();
        meta.version = doc.version.clone();
        meta.title = lopdf_info_string(&doc, b"Title");
        meta.author = lopdf_info_string(&doc, b"Author");
        page_texts.reserve(page_map.len().min(MAX_PDF_PAGES));
        for (_, &page_id) in page_map.iter().take(MAX_PDF_PAGES) {
            page_texts.push(extract_lopdf_page_spans(&doc, page_id));
        }
    }

    let pdf = hayro::hayro_syntax::Pdf::new(bytes.clone()).ok()?;
    let all_pages = pdf.pages();
    if all_pages.is_empty() {
        return None;
    }
    if meta.page_count == 0 {
        meta.page_count = all_pages.len();
    }
    let page_sizes: Vec<(f32, f32)> = all_pages
        .iter()
        .take(MAX_PDF_PAGES)
        .map(|p| p.render_dimensions())
        .collect();
    if page_texts.len() < page_sizes.len() {
        page_texts.resize_with(page_sizes.len(), Vec::new);
    }

    Some(PdfDocSummary {
        meta,
        page_sizes,
        page_texts,
        bytes,
    })
}

/// Rasterize a single PDF page directly into a GPU-ready `gpui::RenderImage`
/// (BGRA8, zero PNG encode/decode overhead) at the requested scale / max edge.
pub(super) fn render_pdf_page_scaled<'a>(
    pdf: &'a hayro::hayro_syntax::Pdf,
    cache: &hayro::RenderCache<'a>,
    page_idx: usize,
    base_scale: f32,
    max_edge: f32,
    palette: Option<PdfColorPalette>,
) -> Option<RenderedPdfPage> {
    let page = pdf.pages().get(page_idx)?;
    let (pw, ph) = page.render_dimensions();
    let max_dim = pw.max(ph).max(1.0);
    let scale = base_scale.min(max_edge / max_dim).max(0.15);
    let interpreter_settings = hayro::hayro_interpret::InterpreterSettings::default();
    let render_settings = hayro::RenderSettings::default();
    let pixmap_settings = hayro::PixmapSettings {
        x_scale: scale,
        y_scale: scale,
        bg_color: hayro::vello_cpu::color::palette::css::WHITE.into(),
    };
    let pixmap = hayro::render(
        page,
        cache,
        &interpreter_settings,
        &render_settings,
        &pixmap_settings,
    );
    let width = pixmap.width() as u32;
    let height = pixmap.height() as u32;
    if width == 0 || height == 0 {
        return None;
    }
    // Rendered onto opaque white, so alpha is 255 everywhere (premul == unpremul).
    // Apply halo-free theme recoloring (if any) and swizzle RGBA -> BGRA8 in one pass.
    let mut bgra = pixmap.data_as_u8_slice().to_vec();
    recolor_rgba_to_bgra(&mut bgra, palette);
    let rgba_img = image::RgbaImage::from_raw(width, height, bgra)?;
    let frame = image::Frame::new(rgba_img);
    Some(RenderedPdfPage {
        image: Arc::new(gpui::RenderImage::new(vec![frame])),
        width,
        height,
    })
}

/// Full-resolution page render for the main PDF viewer (`1.5x`, max `1500px`).
pub(super) fn render_pdf_page<'a>(
    pdf: &'a hayro::hayro_syntax::Pdf,
    cache: &hayro::RenderCache<'a>,
    page_idx: usize,
    palette: Option<PdfColorPalette>,
) -> Option<RenderedPdfPage> {
    render_pdf_page_scaled(pdf, cache, page_idx, 1.5, 1500.0, palette)
}

/// Lightweight low-resolution thumbnail render for the sidebar (`<= 240px`).
pub(super) fn render_pdf_thumbnail<'a>(
    pdf: &'a hayro::hayro_syntax::Pdf,
    cache: &hayro::RenderCache<'a>,
    page_idx: usize,
    palette: Option<PdfColorPalette>,
) -> Option<RenderedPdfPage> {
    render_pdf_page_scaled(pdf, cache, page_idx, 0.45, 240.0, palette)
}

/// Read image bytes and dimensions away from the UI thread. Keep normal-sized
/// source bytes intact so JPEG/WebP/PNG files are not needlessly decoded and
/// re-encoded before GPUI gets them. Very large images are reduced once, in
/// the background, to keep the GPU/cache footprint bounded.
pub(super) fn load_image_asset(path: &str) -> Option<LoadedImage> {
    const MAX_IMAGE_EDGE: u32 = 8192;

    let bytes = std::fs::read(path).ok()?;
    let reader = image::ImageReader::new(Cursor::new(&bytes))
        .with_guessed_format()
        .ok()?;
    let source_format = reader.format()?;
    let mut decoder = reader.into_decoder().ok()?;
    let (width, height) = decoder.dimensions();
    let orientation = decoder.orientation().ok();
    let (width, height) = match orientation {
        Some(o) if orientation_swaps_axes(o) => (height, width),
        _ => (width, height),
    };
    let gpui_format = to_gpui_image_format(source_format)?;

    if width.max(height) <= MAX_IMAGE_EDGE {
        drop(decoder);
        return Some(LoadedImage {
            image: Arc::new(gpui::Image::from_bytes(gpui_format, bytes)),
            width,
            height,
        });
    }

    let orientation = decoder.orientation().ok()?;
    let mut decoded = image::DynamicImage::from_decoder(decoder).ok()?;
    decoded.apply_orientation(orientation);
    let scale = MAX_IMAGE_EDGE as f32 / decoded.width().max(decoded.height()) as f32;
    let resized = decoded.resize(
        (decoded.width() as f32 * scale).round() as u32,
        (decoded.height() as f32 * scale).round() as u32,
        image::imageops::FilterType::Lanczos3,
    );
    let width = resized.width();
    let height = resized.height();
    let mut encoded = Cursor::new(Vec::new());
    resized
        .write_to(&mut encoded, image::ImageFormat::Png)
        .ok()?;
    Some(LoadedImage {
        image: Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::Png,
            encoded.into_inner(),
        )),
        width,
        height,
    })
}

/// Decode an image into a bounded RGBA proxy (`<= 640px` longest edge) for
/// smooth real-time Camera Raw slider previewing.
pub(super) fn load_image_proxy(path: &str) -> Option<ImagePreviewProxy> {
    const MAX_PROXY_EDGE: u32 = 640;
    let bytes = std::fs::read(path).ok()?;
    let reader = image::ImageReader::new(Cursor::new(&bytes))
        .with_guessed_format()
        .ok()?;
    let mut decoder = reader.into_decoder().ok()?;
    let orientation = decoder.orientation().ok();
    let mut decoded = image::DynamicImage::from_decoder(decoder).ok()?;
    if let Some(o) = orientation {
        decoded.apply_orientation(o);
    }
    let max_edge = decoded.width().max(decoded.height());
    if max_edge > MAX_PROXY_EDGE {
        let scale = MAX_PROXY_EDGE as f32 / max_edge as f32;
        decoded = decoded.resize(
            (decoded.width() as f32 * scale).round().max(1.0) as u32,
            (decoded.height() as f32 * scale).round().max(1.0) as u32,
            image::imageops::FilterType::Triangle,
        );
    }
    let rgba = decoded.to_rgba8();
    let (width, height) = rgba.dimensions();
    Some(ImagePreviewProxy {
        rgba: Arc::new(rgba.into_raw()),
        width,
        height,
    })
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Apply all 10 Camera Raw adjustments to an RGBA buffer in-place (or into a
/// newly allocated buffer). When `swap_rb` is true, outputs BGRA directly for
/// `gpui::RenderImage`.
pub(super) fn apply_image_adjustments(
    src_rgba: &[u8],
    width: u32,
    height: u32,
    adj: &ImageAdjustments,
    swap_rb: bool,
) -> Vec<u8> {
    let mut out = vec![0u8; src_rgba.len()];
    let w_f = width.max(1) as f32;
    let h_f = height.max(1) as f32;
    let inv_w = 1.0 / w_f;
    let inv_h = 1.0 / h_f;

    let exp_mult = 2.0_f32.powf(adj.exposure * 2.0);
    let bright_add = adj.brightness * 0.28;
    let contrast_k = if adj.contrast >= 0.0 {
        1.0 + adj.contrast * 1.15
    } else {
        1.0 + adj.contrast * 0.75
    };
    let hi_amt = adj.highlights * 0.45;
    let sh_amt = adj.shadows * 0.45;
    let vig_amt = adj.vignette;
    let sat_k = 1.0 + adj.saturation;
    let vib_amt = adj.vibrance;
    let temp_r = adj.temperature * 0.14;
    let temp_b = -adj.temperature * 0.14;
    let tint_g = -adj.tint * 0.12;
    let tint_rb = adj.tint * 0.04;

    let has_vignette = vig_amt.abs() > 0.0005;
    let has_hi_sh = hi_amt.abs() > 0.0005 || sh_amt.abs() > 0.0005;
    let has_color = sat_k != 1.0
        || vib_amt.abs() > 0.0005
        || adj.temperature.abs() > 0.0005
        || adj.tint.abs() > 0.0005;

    let inv_255 = 1.0 / 255.0;
    for (px_idx, (src, dst)) in src_rgba
        .chunks_exact(4)
        .zip(out.chunks_exact_mut(4))
        .enumerate()
    {
        let mut r = src[0] as f32 * inv_255;
        let mut g = src[1] as f32 * inv_255;
        let mut b = src[2] as f32 * inv_255;

        // 1. Exposure + Brightness
        r = r * exp_mult + bright_add;
        g = g * exp_mult + bright_add;
        b = b * exp_mult + bright_add;

        // 2. Contrast around midpoint 0.5
        if (contrast_k - 1.0).abs() > 0.0005 {
            r = (r - 0.5) * contrast_k + 0.5;
            g = (g - 0.5) * contrast_k + 0.5;
            b = (b - 0.5) * contrast_k + 0.5;
        }

        // 3. Highlights & Shadows (luminance-weighted)
        if has_hi_sh {
            let lum = (0.2126 * r + 0.7152 * g + 0.0722 * b).clamp(0.0, 1.0);
            let mut delta = 0.0_f32;
            if hi_amt.abs() > 0.0005 {
                let hw = smoothstep(0.35, 1.0, lum);
                delta += hi_amt * hw;
            }
            if sh_amt.abs() > 0.0005 {
                let sw = 1.0 - smoothstep(0.0, 0.65, lum);
                delta += sh_amt * sw;
            }
            r += delta;
            g += delta;
            b += delta;
        }

        // 4. Color: Temperature, Tint, Vibrance, Saturation
        if has_color {
            r += temp_r + tint_rb;
            g += tint_g;
            b += temp_b + tint_rb;

            let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            let mut chroma_k = sat_k;
            if vib_amt.abs() > 0.0005 {
                let max_c = r.max(g).max(b);
                let min_c = r.min(g).min(b);
                let cur_sat = (max_c - min_c).clamp(0.0, 1.0);
                // Boost muted pixels more than already-saturated pixels.
                chroma_k *= (1.0 + vib_amt * (1.0 - cur_sat)).max(0.0);
            }
            if (chroma_k - 1.0).abs() > 0.0005 {
                r = lum + (r - lum) * chroma_k;
                g = lum + (g - lum) * chroma_k;
                b = lum + (b - lum) * chroma_k;
            }
        }

        // 5. Vignette (smooth radial falloff from center)
        if has_vignette {
            let x = (px_idx as u32 % width) as f32 * inv_w * 2.0 - 1.0;
            let y = (px_idx as u32 / width) as f32 * inv_h * 2.0 - 1.0;
            let dist = (x * x + y * y).sqrt();
            let falloff = smoothstep(0.45, 1.42, dist);
            let factor = (1.0 - vig_amt * 0.75 * falloff).clamp(0.0, 1.6);
            r *= factor;
            g *= factor;
            b *= factor;
        }

        let rb = (r.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        let gb = (g.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        let bb = (b.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        if swap_rb {
            dst[0] = bb;
            dst[1] = gb;
            dst[2] = rb;
        } else {
            dst[0] = rb;
            dst[1] = gb;
            dst[2] = bb;
        }
        dst[3] = src[3];
    }
    out
}

/// Produce a GPUI `RenderImage` (BGRA) from a cached proxy + adjustments.
pub(super) fn render_adjusted_image_preview(
    proxy: &ImagePreviewProxy,
    adj: &ImageAdjustments,
) -> Option<Arc<gpui::RenderImage>> {
    let bgra = apply_image_adjustments(&proxy.rgba, proxy.width, proxy.height, adj, true);
    let img_buf = image::RgbaImage::from_raw(proxy.width, proxy.height, bgra)?;
    let frame = image::Frame::new(img_buf);
    Some(Arc::new(gpui::RenderImage::new(vec![frame])))
}

/// Apply Camera Raw adjustments (and optional ink strokes) at full resolution
/// and write the result back to `path`, returning the reloaded `LoadedImage`.
pub(super) fn bake_adjusted_image(
    path: &str,
    adj: &ImageAdjustments,
    strokes: &[super::ink::InkStroke],
) -> Result<Option<LoadedImage>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("Read failed: {e}"))?;
    let reader = image::ImageReader::new(Cursor::new(&bytes))
        .with_guessed_format()
        .map_err(|e| format!("Format error: {e}"))?;
    let format = reader.format().unwrap_or(image::ImageFormat::Png);
    let mut decoder = reader
        .into_decoder()
        .map_err(|e| format!("Decode error: {e}"))?;
    let orientation = decoder.orientation().ok();
    let mut decoded = image::DynamicImage::from_decoder(decoder)
        .map_err(|e| format!("Decode error: {e}"))?;
    if let Some(o) = orientation {
        decoded.apply_orientation(o);
    }
    let rgba = decoded.to_rgba8();
    let (w, h) = rgba.dimensions();
    let adjusted_raw = if adj.is_identity() {
        rgba.into_raw()
    } else {
        apply_image_adjustments(&rgba.into_raw(), w, h, adj, false)
    };
    let adjusted_img = image::RgbaImage::from_raw(w, h, adjusted_raw)
        .ok_or_else(|| "Image buffer error".to_string())?;
    let dyn_img = image::DynamicImage::ImageRgba8(adjusted_img);
    let mut out_buf = Cursor::new(Vec::new());
    let save_fmt = match format {
        image::ImageFormat::Jpeg => image::ImageFormat::Jpeg,
        image::ImageFormat::Bmp => image::ImageFormat::Bmp,
        image::ImageFormat::Tiff => image::ImageFormat::Tiff,
        _ => image::ImageFormat::Png,
    };
    if save_fmt == image::ImageFormat::Jpeg {
        dyn_img
            .to_rgb8()
            .write_to(&mut out_buf, save_fmt)
            .map_err(|e| format!("Encode failed: {e}"))?;
    } else {
        dyn_img
            .write_to(&mut out_buf, save_fmt)
            .map_err(|e| format!("Encode failed: {e}"))?;
    }
    let out_bytes = out_buf.into_inner();
    std::fs::write(path, &out_bytes).map_err(|e| format!("Write failed: {e}"))?;

    if !strokes.is_empty() {
        return bake_annotated_image(path, strokes);
    }

    let gpui_fmt = to_gpui_image_format(save_fmt).unwrap_or(gpui::ImageFormat::Png);
    Ok(Some(LoadedImage {
        image: Arc::new(gpui::Image::from_bytes(gpui_fmt, out_bytes)),
        width: w,
        height: h,
    }))
}

/// Build a raster path for a stroke, offset into the output canvas.
fn stroke_path(stroke: &InkStroke, off_x: f32, off_y: f32) -> Option<tiny_skia::Path> {
    if stroke.points.len() < 2 {
        return None;
    }
    let mut pb = tiny_skia::PathBuilder::new();
    let first = stroke.points[0];
    pb.move_to(first.0 + off_x, first.1 + off_y);
    for p in &stroke.points[1..] {
        pb.line_to(p.0 + off_x, p.1 + off_y);
    }
    pb.finish()
}

/// Rasterize a same-colour group of highlighter strokes into a tight
/// bounding-box coverage mask and blend it onto `canvas`.
fn blend_highlighter_group(
    canvas: &mut tiny_skia::Pixmap,
    strokes: &[&InkStroke],
    color: u32,
    off_x: f32,
    off_y: f32,
) {
    let canvas_w = canvas.width();
    let canvas_h = canvas.height();
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for stroke in strokes {
        let pad = stroke.width + 2.0;
        for &(px, py) in &stroke.points {
            let x = px + off_x;
            let y = py + off_y;
            min_x = min_x.min(x - pad);
            min_y = min_y.min(y - pad);
            max_x = max_x.max(x + pad);
            max_y = max_y.max(y + pad);
        }
    }
    if !min_x.is_finite() {
        return;
    }
    let bx0 = (min_x.floor() as i64).clamp(0, canvas_w as i64) as u32;
    let by0 = (min_y.floor() as i64).clamp(0, canvas_h as i64) as u32;
    let bx1 = (max_x.ceil() as i64).clamp(0, canvas_w as i64) as u32;
    let by1 = (max_y.ceil() as i64).clamp(0, canvas_h as i64) as u32;
    let bw = bx1.saturating_sub(bx0);
    let bh = by1.saturating_sub(by0);
    if bw == 0 || bh == 0 {
        return;
    }

    let Some(mut mask) = tiny_skia::Pixmap::new(bw, bh) else {
        return;
    };
    let mut paint = tiny_skia::Paint::default();
    paint.anti_alias = true;
    paint.set_color(tiny_skia::Color::WHITE);
    paint.blend_mode = tiny_skia::BlendMode::Lighten;

    let mask_off_x = off_x - bx0 as f32;
    let mask_off_y = off_y - by0 as f32;
    for stroke in strokes {
        let Some(path) = stroke_path(stroke, mask_off_x, mask_off_y) else {
            continue;
        };
        let mut style = tiny_skia::Stroke::default();
        style.width = stroke.width;
        style.line_cap = tiny_skia::LineCap::Butt;
        style.line_join = tiny_skia::LineJoin::Bevel;
        mask.stroke_path(
            &path,
            &paint,
            &style,
            tiny_skia::Transform::identity(),
            None,
        );
    }

    let hr = (color >> 16) & 0xff;
    let hg = (color >> 8) & 0xff;
    let hb = color & 0xff;
    let mask_pixels = mask.pixels();
    let dst_stride = canvas_w as usize * 4;
    let bw_usize = bw as usize;
    let data = canvas.data_mut();
    for y in 0..bh as usize {
        let mask_row = &mask_pixels[y * bw_usize..(y + 1) * bw_usize];
        let dst_start = (by0 as usize + y) * dst_stride + bx0 as usize * 4;
        let dst_row = &mut data[dst_start..dst_start + bw_usize * 4];
        for (mp, p) in mask_row.iter().zip(dst_row.chunks_exact_mut(4)) {
            let a = mp.alpha();
            if a == 0 {
                continue;
            }
            let alpha = (a as u32 * 120 + 127) / 255;
            let inv = 255 - alpha;
            p[0] = ((hr * alpha + p[0] as u32 * inv + 127) / 255) as u8;
            p[1] = ((hg * alpha + p[1] as u32 * inv + 127) / 255) as u8;
            p[2] = ((hb * alpha + p[2] as u32 * inv + 127) / 255) as u8;
            p[3] = (alpha + (p[3] as u32 * inv + 127) / 255).min(255) as u8;
        }
    }
}

/// Undo premultiplication in place on an RGBA8 buffer.
fn unpremultiply_in_place(data: &mut [u8]) {
    for px in data.chunks_exact_mut(4) {
        let a = px[3];
        if a == 255 || a == 0 {
            continue;
        }
        let a16 = a as u16;
        px[0] = ((px[0] as u16 * 255) / a16).min(255) as u8;
        px[1] = ((px[1] as u16 * 255) / a16).min(255) as u8;
        px[2] = ((px[2] as u16 * 255) / a16).min(255) as u8;
    }
}

/// Map an `image::ImageFormat` to the `gpui::ImageFormat` used by the viewer.
fn to_gpui_image_format(format: image::ImageFormat) -> Option<gpui::ImageFormat> {
    match format {
        image::ImageFormat::Png => Some(gpui::ImageFormat::Png),
        image::ImageFormat::Jpeg => Some(gpui::ImageFormat::Jpeg),
        image::ImageFormat::WebP => Some(gpui::ImageFormat::Webp),
        image::ImageFormat::Gif => Some(gpui::ImageFormat::Gif),
        image::ImageFormat::Bmp => Some(gpui::ImageFormat::Bmp),
        image::ImageFormat::Tiff => Some(gpui::ImageFormat::Tiff),
        image::ImageFormat::Ico => Some(gpui::ImageFormat::Ico),
        image::ImageFormat::Pnm => Some(gpui::ImageFormat::Pnm),
        _ => None,
    }
}

/// The file name of a path, for messages.
pub(super) fn file_name_of(path: &str) -> String {
    std::path::Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

/// Whether an orientation swaps the width and the height.
fn orientation_swaps_axes(orientation: image::metadata::Orientation) -> bool {
    matches!(
        orientation,
        image::metadata::Orientation::Rotate90
            | image::metadata::Orientation::Rotate270
            | image::metadata::Orientation::Rotate90FlipH
            | image::metadata::Orientation::Rotate270FlipH
    )
}

/// Whether an image format can store an alpha channel.
fn format_has_alpha(format: image::ImageFormat) -> bool {
    !matches!(format, image::ImageFormat::Jpeg | image::ImageFormat::Pnm)
}

/// Maximum crop bounds in source-image pixel space, covering both the image
/// `(0..img_w, 0..img_h)` and any annotation strokes extending outside it.
pub(super) fn image_crop_bounds(
    img_w: f32,
    img_h: f32,
    strokes: &[InkStroke],
) -> (f32, f32, f32, f32) {
    let mut min_x = 0.0f32;
    let mut min_y = 0.0f32;
    let mut max_x = img_w;
    let mut max_y = img_h;
    for stroke in strokes {
        let pad = stroke.width;
        for p in &stroke.points {
            min_x = min_x.min(p.0 - pad);
            min_y = min_y.min(p.1 - pad);
            max_x = max_x.max(p.0 + pad);
            max_y = max_y.max(p.1 + pad);
        }
    }
    (min_x, min_y, max_x, max_y)
}

/// Rasterize the annotation strokes (if any) onto the image and return the
/// encoded bytes, output format, and dimensions without modifying disk.
fn bake_annotated_image_bytes(
    path: &str,
    strokes: &[InkStroke],
    target_format: Option<image::ImageFormat>,
    crop_rect: Option<(f32, f32, f32, f32)>,
) -> Result<(Vec<u8>, image::ImageFormat, u32, u32), String> {
    let name = file_name_of(path);

    let reader = image::ImageReader::open(path)
        .map_err(|e| format!("Could not read {name}: {e}"))?
        .with_guessed_format()
        .map_err(|e| format!("Could not read {name}: {e}"))?;
    let source_format = reader.format().unwrap_or(image::ImageFormat::Png);
    let format = target_format.unwrap_or(source_format);
    let mut decoder = reader
        .into_decoder()
        .map_err(|e| format!("Could not decode {name}: {e}"))?;
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut source = image::DynamicImage::from_decoder(decoder)
        .map_err(|e| format!("Could not decode {name}: {e}"))?;
    source.apply_orientation(orientation);

    let (img_w, img_h) = (source.width() as f32, source.height() as f32);

    let (min_x, min_y, max_x, max_y) = crop_rect.unwrap_or_else(|| {
        image_crop_bounds(img_w, img_h, strokes)
    });
    let ix0 = min_x.floor() as i64;
    let iy0 = min_y.floor() as i64;
    let ix1 = max_x.ceil() as i64;
    let iy1 = max_y.ceil() as i64;
    let off_x = -ix0;
    let off_y = -iy0;
    let canvas_w = (ix1 - ix0).max(1) as u32;
    let canvas_h = (iy1 - iy0).max(1) as u32;

    let Some(mut canvas) = tiny_skia::Pixmap::new(canvas_w, canvas_h) else {
        return Err(format!("Could not make room for the annotations in {name}"));
    };
    let has_alpha = format_has_alpha(format);
    if !has_alpha {
        canvas.fill(tiny_skia::Color::WHITE);
    }

    let canvas_covered_by_source = off_x <= 0
        && off_y <= 0
        && (canvas_w as i64 - off_x) <= source.width() as i64
        && (canvas_h as i64 - off_y) <= source.height() as i64;
    let mut all_opaque = !has_alpha;

    {
        let src_w = source.width() as usize;
        let src_h = source.height() as usize;
        let data = canvas.data_mut();
        let dst_stride = canvas_w as usize * 4;
        // Clip source rectangle to the intersection with the output canvas.
        let src_x0 = (-off_x).clamp(0, src_w as i64) as usize;
        let src_x1 = (canvas_w as i64 - off_x).clamp(0, src_w as i64) as usize;
        let src_y0 = (-off_y).clamp(0, src_h as i64) as usize;
        let src_y1 = (canvas_h as i64 - off_y).clamp(0, src_h as i64) as usize;
        let copy_w = src_x1.saturating_sub(src_x0);
        let dst_x0 = (src_x0 as i64 + off_x).max(0) as usize;
        let dst_y0 = (src_y0 as i64 + off_y).max(0) as usize;

        if copy_w > 0 && src_y1 > src_y0 {
            match source.color() {
                image::ColorType::Rgb8 => {
                    if canvas_covered_by_source {
                        all_opaque = true;
                    }
                    let src = source.as_bytes();
                    for y in src_y0..src_y1 {
                        let row_start = y * src_w * 3 + src_x0 * 3;
                        let src_row = &src[row_start..row_start + copy_w * 3];
                        let dst_start = (dst_y0 + (y - src_y0)) * dst_stride + dst_x0 * 4;
                        let dst_row = &mut data[dst_start..dst_start + copy_w * 4];
                        for (s, d) in src_row.chunks_exact(3).zip(dst_row.chunks_exact_mut(4)) {
                            d[0] = s[0];
                            d[1] = s[1];
                            d[2] = s[2];
                            d[3] = 255;
                        }
                    }
                }
                image::ColorType::Rgba8 => {
                    let src = source.as_bytes();
                    let mut src_all_opaque = canvas_covered_by_source;
                    for y in src_y0..src_y1 {
                        let row_start = y * src_w * 4 + src_x0 * 4;
                        let src_row = &src[row_start..row_start + copy_w * 4];
                        let dst_start = (dst_y0 + (y - src_y0)) * dst_stride + dst_x0 * 4;
                        let dst_row = &mut data[dst_start..dst_start + copy_w * 4];
                        if src_row.chunks_exact(4).all(|p| p[3] == 255) {
                            dst_row.copy_from_slice(src_row);
                        } else {
                            src_all_opaque = false;
                            for (s, d) in src_row.chunks_exact(4).zip(dst_row.chunks_exact_mut(4)) {
                                let a = s[3] as u16;
                                d[0] = ((s[0] as u16 * a) / 255) as u8;
                                d[1] = ((s[1] as u16 * a) / 255) as u8;
                                d[2] = ((s[2] as u16 * a) / 255) as u8;
                                d[3] = a as u8;
                            }
                        }
                    }
                    if src_all_opaque {
                        all_opaque = true;
                    }
                }
                _ => {
                    let rgba = source.to_rgba8();
                    let src = rgba.as_raw();
                    let stride = rgba.width() as usize * 4;
                    for y in src_y0..src_y1 {
                        let row_start = y * stride + src_x0 * 4;
                        let src_row = &src[row_start..row_start + copy_w * 4];
                        let dst_start = (dst_y0 + (y - src_y0)) * dst_stride + dst_x0 * 4;
                        let dst_row = &mut data[dst_start..dst_start + copy_w * 4];
                        if src_row.chunks_exact(4).all(|p| p[3] == 255) {
                            dst_row.copy_from_slice(src_row);
                        } else {
                            for (s, d) in src_row.chunks_exact(4).zip(dst_row.chunks_exact_mut(4)) {
                                let a = s[3] as u16;
                                d[0] = ((s[0] as u16 * a) / 255) as u8;
                                d[1] = ((s[1] as u16 * a) / 255) as u8;
                                d[2] = ((s[2] as u16 * a) / 255) as u8;
                                d[3] = a as u8;
                            }
                        }
                    }
                }
            }
        }
    }

    drop(source);

    for stroke in strokes.iter().filter(|s| s.tool == ink::TOOL_PEN) {
        let Some(path) = stroke_path(stroke, off_x as f32, off_y as f32) else {
            continue;
        };
        let mut paint = tiny_skia::Paint::default();
        paint.anti_alias = true;
        let pen_color = stroke.color;
        paint.set_color(
            tiny_skia::Color::from_rgba(
                ((pen_color >> 16) & 0xff) as f32 / 255.0,
                ((pen_color >> 8) & 0xff) as f32 / 255.0,
                (pen_color & 0xff) as f32 / 255.0,
                1.0,
            )
            .unwrap_or(tiny_skia::Color::BLACK),
        );
        let mut style = tiny_skia::Stroke::default();
        style.width = stroke.width;
        style.line_cap = tiny_skia::LineCap::Round;
        style.line_join = tiny_skia::LineJoin::Round;
        canvas.stroke_path(
            &path,
            &paint,
            &style,
            tiny_skia::Transform::identity(),
            None,
        );
    }

    let mut hl_groups: Vec<(u32, Vec<&InkStroke>)> = Vec::new();
    for stroke in strokes.iter().filter(|s| s.tool == ink::TOOL_HIGHLIGHTER) {
        match hl_groups.iter_mut().find(|(c, _)| *c == stroke.color) {
            Some((_, group)) => group.push(stroke),
            None => hl_groups.push((stroke.color, vec![stroke])),
        }
    }
    for (color, group) in hl_groups {
        blend_highlighter_group(&mut canvas, &group, color, off_x as f32, off_y as f32);
    }

    let mut encoded: Vec<u8> = Vec::with_capacity((canvas_w as usize * canvas_h as usize) / 2);
    {
        let mut writer = Cursor::new(&mut encoded);
        match format {
            image::ImageFormat::Png => {
                let encoder = image::codecs::png::PngEncoder::new_with_quality(
                    &mut writer,
                    image::codecs::png::CompressionType::Fast,
                    image::codecs::png::FilterType::Sub,
                );
                if all_opaque {
                    let mut rgb: Vec<u8> =
                        Vec::with_capacity(canvas_w as usize * canvas_h as usize * 3);
                    for px in canvas.data().chunks_exact(4) {
                        rgb.extend_from_slice(&px[0..3]);
                    }
                    encoder
                        .write_image(&rgb, canvas_w, canvas_h, image::ExtendedColorType::Rgb8)
                        .map_err(|e| format!("Could not encode {name}: {e}"))?;
                } else {
                    unpremultiply_in_place(canvas.data_mut());
                    encoder
                        .write_image(
                            canvas.data(),
                            canvas_w,
                            canvas_h,
                            image::ExtendedColorType::Rgba8,
                        )
                        .map_err(|e| format!("Could not encode {name}: {e}"))?;
                }
            }
            image::ImageFormat::Jpeg => {
                let mut rgb: Vec<u8> =
                    Vec::with_capacity(canvas_w as usize * canvas_h as usize * 3);
                for px in canvas.data().chunks_exact(4) {
                    rgb.extend_from_slice(&px[0..3]);
                }
                let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut writer, 85);
                encoder
                    .write_image(&rgb, canvas_w, canvas_h, image::ExtendedColorType::Rgb8)
                    .map_err(|e| format!("Could not encode {name}: {e}"))?;
            }
            _ => {
                if !all_opaque {
                    unpremultiply_in_place(canvas.data_mut());
                }
                let out = image::RgbaImage::from_raw(canvas_w, canvas_h, canvas.take())
                    .ok_or_else(|| format!("Could not build the picture data for {name}"))?;
                image::DynamicImage::ImageRgba8(out)
                    .write_to(&mut writer, format)
                    .map_err(|e| format!("Could not encode {name}: {e}"))?;
            }
        }
    }
    Ok((encoded, format, canvas_w, canvas_h))
}

/// Rasterize the annotation strokes onto the image and write the result back.
pub(super) fn bake_annotated_image(
    path: &str,
    strokes: &[InkStroke],
) -> Result<Option<LoadedImage>, String> {
    const MAX_IMAGE_EDGE: u32 = 8192;
    let name = file_name_of(path);
    let (encoded, format, canvas_w, canvas_h) =
        bake_annotated_image_bytes(path, strokes, None, None)?;
    std::fs::write(path, &encoded).map_err(|e| format!("Could not save {name}: {e}"))?;

    let loaded = if canvas_w.max(canvas_h) <= MAX_IMAGE_EDGE {
        to_gpui_image_format(format).map(|gpui_format| LoadedImage {
            image: Arc::new(gpui::Image::from_bytes(gpui_format, encoded)),
            width: canvas_w,
            height: canvas_h,
        })
    } else {
        None
    };
    Ok(loaded)
}

/// Crop the image (with any unbaked annotations included) to `crop_rect` in
/// source-image pixel space and write the result back to `path`.
pub(super) fn crop_and_bake_image(
    path: &str,
    strokes: &[InkStroke],
    crop_rect: (f32, f32, f32, f32),
) -> Result<Option<LoadedImage>, String> {
    const MAX_IMAGE_EDGE: u32 = 8192;
    let name = file_name_of(path);
    let (encoded, format, canvas_w, canvas_h) =
        bake_annotated_image_bytes(path, strokes, None, Some(crop_rect))?;
    std::fs::write(path, &encoded).map_err(|e| format!("Could not save {name}: {e}"))?;

    let loaded = if canvas_w.max(canvas_h) <= MAX_IMAGE_EDGE {
        to_gpui_image_format(format).map(|gpui_format| LoadedImage {
            image: Arc::new(gpui::Image::from_bytes(gpui_format, encoded)),
            width: canvas_w,
            height: canvas_h,
        })
    } else {
        None
    };
    Ok(loaded)
}

/// Copy the image (with any unbaked annotations auto-baked in) to the system
/// clipboard.
///
/// On Windows, writes both `CF_DIB` (universal paste support in Paint, Word,
/// Discord, browsers, etc.) and the registered `"PNG"` format (preserving full
/// alpha in apps that support it). On other platforms, returns a `gpui::Image`
/// for `cx.write_to_clipboard`.
pub(super) fn copy_image_to_system_clipboard(
    path: &str,
    strokes: &[InkStroke],
) -> Result<Option<gpui::Image>, String> {
    let (png_bytes, _, _, _) =
        bake_annotated_image_bytes(path, strokes, Some(image::ImageFormat::Png), None)?;
    #[cfg(target_os = "windows")]
    {
        write_windows_clipboard_image(&png_bytes)?;
        Ok(None)
    }
    #[cfg(not(target_os = "windows"))]
    {
        Ok(Some(gpui::Image::from_bytes(
            gpui::ImageFormat::Png,
            png_bytes,
        )))
    }
}

/// Build a 32-bit bottom-up `CF_DIB` (`BITMAPINFOHEADER` + BGRA pixels) buffer
/// from PNG bytes for the Windows clipboard.
#[cfg(target_os = "windows")]
fn png_to_cf_dib(png_bytes: &[u8]) -> Result<Vec<u8>, String> {
    let decoded = image::load_from_memory_with_format(png_bytes, image::ImageFormat::Png)
        .map_err(|e| format!("Could not decode PNG for clipboard: {e}"))?
        .to_rgba8();
    let w = decoded.width();
    let h = decoded.height();
    let row_bytes = (w as usize) * 4;
    let img_bytes = row_bytes * (h as usize);
    let mut dib = Vec::with_capacity(40 + img_bytes);

    // BITMAPINFOHEADER (40 bytes, little-endian)
    dib.extend_from_slice(&40u32.to_le_bytes()); // biSize
    dib.extend_from_slice(&(w as i32).to_le_bytes()); // biWidth
    dib.extend_from_slice(&(h as i32).to_le_bytes()); // biHeight (positive = bottom-up)
    dib.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
    dib.extend_from_slice(&32u16.to_le_bytes()); // biBitCount
    dib.extend_from_slice(&0u32.to_le_bytes()); // biCompression = BI_RGB
    dib.extend_from_slice(&(img_bytes as u32).to_le_bytes()); // biSizeImage
    dib.extend_from_slice(&0i32.to_le_bytes()); // biXPelsPerMeter
    dib.extend_from_slice(&0i32.to_le_bytes()); // biYPelsPerMeter
    dib.extend_from_slice(&0u32.to_le_bytes()); // biClrUsed
    dib.extend_from_slice(&0u32.to_le_bytes()); // biClrImportant

    let raw = decoded.as_raw();
    for y in (0..h as usize).rev() {
        let row = &raw[y * row_bytes..(y + 1) * row_bytes];
        for px in row.chunks_exact(4) {
            let a = px[3] as u16;
            let inv = 255 - a;
            // Composite over white for CF_DIB (BI_RGB) so apps that ignore the
            // alpha byte don't show black fringes; full alpha is preserved in
            // the companion "PNG" clipboard format.
            let r = ((px[0] as u16 * a + 255 * inv + 127) / 255) as u8;
            let g = ((px[1] as u16 * a + 255 * inv + 127) / 255) as u8;
            let b = ((px[2] as u16 * a + 255 * inv + 127) / 255) as u8;
            dib.push(b);
            dib.push(g);
            dib.push(r);
            dib.push(255);
        }
    }
    Ok(dib)
}

#[cfg(target_os = "windows")]
fn write_windows_clipboard_image(png_bytes: &[u8]) -> Result<(), String> {
    use std::ffi::c_void;
    use std::ptr::null_mut;

    const CF_DIB: u32 = 8;
    const GMEM_MOVEABLE: u32 = 0x0002;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn OpenClipboard(hwnd: *mut c_void) -> i32;
        fn EmptyClipboard() -> i32;
        fn SetClipboardData(format: u32, mem: *mut c_void) -> *mut c_void;
        fn CloseClipboard() -> i32;
        fn RegisterClipboardFormatW(name: *const u16) -> u32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalAlloc(flags: u32, bytes: usize) -> *mut c_void;
        fn GlobalLock(mem: *mut c_void) -> *mut c_void;
        fn GlobalUnlock(mem: *mut c_void) -> i32;
        fn GlobalFree(mem: *mut c_void) -> *mut c_void;
    }

    let dib_bytes = png_to_cf_dib(png_bytes)?;

    unsafe fn set_format(format: u32, data: &[u8]) -> Result<(), String> {
        let hmem = unsafe { GlobalAlloc(GMEM_MOVEABLE, data.len()) };
        if hmem.is_null() {
            return Err("Could not allocate clipboard memory".into());
        }
        let dst = unsafe { GlobalLock(hmem) } as *mut u8;
        if dst.is_null() {
            unsafe { GlobalFree(hmem) };
            return Err("Could not lock clipboard memory".into());
        }
        unsafe {
            std::ptr::copy_nonoverlapping(data.as_ptr(), dst, data.len());
            GlobalUnlock(hmem);
            if SetClipboardData(format, hmem).is_null() {
                GlobalFree(hmem);
                return Err("Could not write image to clipboard".into());
            }
        }
        Ok(())
    }

    let mut opened = false;
    for _ in 0..5 {
        if unsafe { OpenClipboard(null_mut()) } != 0 {
            opened = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    if !opened {
        return Err("Clipboard is busy".into());
    }

    let result = (|| -> Result<(), String> {
        if unsafe { EmptyClipboard() } == 0 {
            return Err("Could not clear clipboard".into());
        }
        let png_name: [u16; 4] = [b'P' as u16, b'N' as u16, b'G' as u16, 0];
        let png_format = unsafe { RegisterClipboardFormatW(png_name.as_ptr()) };
        if png_format != 0 {
            unsafe { set_format(png_format, png_bytes)? };
        }
        unsafe { set_format(CF_DIB, &dib_bytes)? };
        Ok(())
    })();

    unsafe { CloseClipboard() };
    result
}

/// Write a copy of the image (with any unbaked annotations auto-baked in) to
/// `dest_path` without modifying the original file.
pub(super) fn save_image_copy_as(
    source_path: &str,
    dest_path: &std::path::Path,
    strokes: &[InkStroke],
) -> Result<(), String> {
    let dest_name = dest_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| dest_path.display().to_string());
    let target_format = image::ImageFormat::from_path(dest_path).ok();
    let (encoded, _, _, _) =
        bake_annotated_image_bytes(source_path, strokes, target_format, None)?;
    std::fs::write(dest_path, &encoded).map_err(|e| format!("Could not save {dest_name}: {e}"))?;
    Ok(())
}

pub(super) fn build_ink_groups(
    strokes: &[InkStroke],
    ix0: f32,
    iy0: f32,
    ox: f32,
    oy: f32,
    vw: f32,
    vh: f32,
    scale_x: f32,
    scale_y: f32,
) -> (
    Vec<(u32, Vec<Vec<(f32, f32)>>)>,
    Vec<(u32, Vec<Vec<(f32, f32)>>)>,
) {
    let mut pen_groups: Vec<(u32, Vec<Vec<(f32, f32)>>)> = Vec::new();
    let mut hl_groups: Vec<(u32, Vec<Vec<(f32, f32)>>)> = Vec::new();
    for stroke in strokes {
        if stroke.points.len() < 2 {
            continue;
        }
        let pts = ink::smooth(&stroke.points);
        let win: Vec<(f32, f32)> = pts
            .iter()
            .map(|p| (ix0 + p.0 * scale_x, iy0 + p.1 * scale_y))
            .collect();
        if !visible(&win, ox, oy, vw, vh) {
            continue;
        }
        let w = stroke.width * scale_x;
        match stroke.tool {
            ink::TOOL_PEN => {
                let curve = ink::spline(&win, 0.4, 220);
                let poly = ink::ribbon(&curve, w * 0.5, false);
                if poly.len() >= 3 {
                    match pen_groups.iter_mut().find(|(c, _)| *c == stroke.color) {
                        Some((_, group)) => group.push(poly),
                        None => pen_groups.push((stroke.color, vec![poly])),
                    }
                }
            }
            ink::TOOL_HIGHLIGHTER => {
                let curve = ink::spline(&win, 1.0, 220);
                let poly = ink::ribbon(&curve, w * 0.5, true);
                if poly.len() >= 3 {
                    match hl_groups.iter_mut().find(|(c, _)| *c == stroke.color) {
                        Some((_, group)) => group.push(poly),
                        None => hl_groups.push((stroke.color, vec![poly])),
                    }
                }
            }
            _ => {}
        }
    }
    (pen_groups, hl_groups)
}

pub(super) fn fill_ink_groups(groups: Vec<(u32, Vec<Vec<(f32, f32)>>)>) -> Vec<InkPath> {
    groups
        .into_iter()
        .filter_map(|(color, group)| ink::fill(&group).map(|path| (color, path)))
        .collect()
}

fn visible(points: &[(f32, f32)], x: f32, y: f32, w: f32, h: f32) -> bool {
    let mut min_x = f32::MAX;
    let mut min_y = f32::MAX;
    let mut max_x = f32::MIN;
    let mut max_y = f32::MIN;
    for p in points {
        min_x = min_x.min(p.0);
        min_y = min_y.min(p.1);
        max_x = max_x.max(p.0);
        max_y = max_y.max(p.1);
    }
    min_x <= x + w && max_x >= x && min_y <= y + h && max_y >= y
}

fn resolve_inherited_page_attrs(doc: &mut lopdf::Document, page_ids: &[lopdf::ObjectId]) {
    let inherit_keys: [&[u8]; 4] = [b"MediaBox", b"CropBox", b"Rotate", b"Resources"];
    let mut inherited: Vec<(lopdf::ObjectId, Vec<(&[u8], lopdf::Object)>)> = Vec::new();
    for &page_id in page_ids {
        let mut additions = Vec::new();
        for &key in &inherit_keys {
            let has_own = doc
                .get_object(page_id)
                .ok()
                .and_then(|o| o.as_dict().ok())
                .is_some_and(|d| d.has(key));
            if has_own {
                continue;
            }
            let mut cur = doc
                .get_object(page_id)
                .ok()
                .and_then(|o| o.as_dict().ok())
                .and_then(|d| d.get(b"Parent").ok())
                .and_then(|o| o.as_reference().ok());
            let mut depth = 0;
            while let Some(id) = cur {
                if depth > 32 {
                    break;
                }
                depth += 1;
                if let Ok(lopdf::Object::Dictionary(dict)) = doc.get_object(id) {
                    if let Ok(val) = dict.get(key) {
                        additions.push((key, val.clone()));
                        break;
                    }
                    cur = dict.get(b"Parent").ok().and_then(|o| o.as_reference().ok());
                } else {
                    break;
                }
            }
        }
        if !additions.is_empty() {
            inherited.push((page_id, additions));
        }
    }
    for (page_id, additions) in inherited {
        if let Ok(lopdf::Object::Dictionary(dict)) = doc.get_object_mut(page_id) {
            for (key, val) in additions {
                dict.set(key, val);
            }
        }
    }
}

fn pages_root_id(doc: &lopdf::Document) -> Result<lopdf::ObjectId, String> {
    let catalog_id = doc
        .trailer
        .get(b"Root")
        .ok()
        .and_then(|o| o.as_reference().ok())
        .ok_or_else(|| "missing PDF catalog".to_string())?;
    doc.get_object(catalog_id)
        .ok()
        .and_then(|o| o.as_dict().ok())
        .and_then(|d| d.get(b"Pages").ok())
        .and_then(|o| o.as_reference().ok())
        .ok_or_else(|| "missing PDF Pages root".to_string())
}

/// Reorder, delete, or duplicate pages of a PDF in memory according to
/// `page_order` (`page_order[new_slot] = orig_page_idx`) using `lopdf`,
/// preserving inherited page attributes (`MediaBox`, `CropBox`, `Rotate`,
/// `Resources`) when flattening the `/Pages` tree.
pub(super) fn save_reordered_pdf_bytes(
    bytes: &[u8],
    page_order: &[usize],
) -> Result<Vec<u8>, String> {
    let mut doc = lopdf::Document::load_mem(bytes).map_err(|e| format!("{e}"))?;
    let pages_map = doc.get_pages();
    let orig_ids: Vec<lopdf::ObjectId> = pages_map.values().copied().collect();
    if page_order.is_empty() {
        return Err("cannot save a PDF with zero pages".into());
    }
    if page_order.iter().any(|&idx| idx >= orig_ids.len()) {
        return Err("page_order index out of bounds".into());
    }

    let pages_root = pages_root_id(&doc)?;
    resolve_inherited_page_attrs(&mut doc, &orig_ids);

    let mut used_ids: std::collections::HashSet<lopdf::ObjectId> =
        std::collections::HashSet::with_capacity(page_order.len());
    let mut new_kids: Vec<lopdf::Object> = Vec::with_capacity(page_order.len());
    for &src_idx in page_order {
        let orig_id = orig_ids[src_idx];
        let kid_id = if used_ids.insert(orig_id) {
            if let Ok(lopdf::Object::Dictionary(dict)) = doc.get_object_mut(orig_id) {
                dict.set("Parent", lopdf::Object::Reference(pages_root));
            }
            orig_id
        } else {
            // Duplicated page: clone the page dictionary into a fresh ObjectId
            // so every entry in /Pages /Kids is distinct.
            let mut cloned = doc
                .get_object(orig_id)
                .ok()
                .and_then(|o| o.as_dict().ok())
                .cloned()
                .ok_or_else(|| "missing page dictionary".to_string())?;
            cloned.set("Parent", lopdf::Object::Reference(pages_root));
            doc.add_object(lopdf::Object::Dictionary(cloned))
        };
        new_kids.push(lopdf::Object::Reference(kid_id));
    }

    if let Ok(lopdf::Object::Dictionary(root_pages)) = doc.get_object_mut(pages_root) {
        root_pages.set("Kids", lopdf::Object::Array(new_kids));
        root_pages.set("Count", lopdf::Object::Integer(page_order.len() as i64));
    }

    let mut out = Vec::new();
    doc.save_to(&mut out).map_err(|e| format!("{e}"))?;
    Ok(out)
}

fn rewrite_obj_refs(
    obj: &mut lopdf::Object,
    src_doc: &lopdf::Document,
    target_doc: &mut lopdf::Document,
    remap: &mut std::collections::HashMap<lopdf::ObjectId, lopdf::ObjectId>,
) {
    match obj {
        lopdf::Object::Reference(id) => {
            if let Some(new_id) = copy_object_recursive(src_doc, target_doc, *id, remap) {
                *id = new_id;
            }
        }
        lopdf::Object::Array(arr) => {
            for item in arr.iter_mut() {
                rewrite_obj_refs(item, src_doc, target_doc, remap);
            }
        }
        lopdf::Object::Dictionary(dict) => {
            let keys: Vec<Vec<u8>> = dict.iter().map(|(k, _)| k.clone()).collect();
            for key in keys {
                if key == b"Parent" || key == b"StructTreeRoot" {
                    continue;
                }
                if let Ok(val) = dict.get_mut(&key) {
                    rewrite_obj_refs(val, src_doc, target_doc, remap);
                }
            }
        }
        lopdf::Object::Stream(stream) => {
            let keys: Vec<Vec<u8>> = stream.dict.iter().map(|(k, _)| k.clone()).collect();
            for key in keys {
                if key == b"Parent" || key == b"StructTreeRoot" {
                    continue;
                }
                if let Ok(val) = stream.dict.get_mut(&key) {
                    rewrite_obj_refs(val, src_doc, target_doc, remap);
                }
            }
        }
        _ => {}
    }
}

fn copy_object_recursive(
    src_doc: &lopdf::Document,
    target_doc: &mut lopdf::Document,
    id: lopdf::ObjectId,
    remap: &mut std::collections::HashMap<lopdf::ObjectId, lopdf::ObjectId>,
) -> Option<lopdf::ObjectId> {
    if let Some(&existing) = remap.get(&id) {
        return Some(existing);
    }
    let mut cloned = src_doc.get_object(id).ok()?.clone();
    let new_id = target_doc.new_object_id();
    remap.insert(id, new_id);
    rewrite_obj_refs(&mut cloned, src_doc, target_doc, remap);
    target_doc.objects.insert(new_id, cloned);
    Some(new_id)
}

/// Insert one or more pages copied from `src_bytes` (`src_page_indices`,
/// 0-based) into `target_bytes` (normalized by `target_order`) immediately
/// after `insert_after_slot` (0-based display slot in `target_order`).
pub(super) fn insert_pdf_pages_from_bytes(
    target_bytes: &[u8],
    target_order: &[usize],
    insert_after_slot: usize,
    src_bytes: &[u8],
    src_page_indices: &[usize],
) -> Result<Vec<u8>, String> {
    if src_page_indices.is_empty() {
        return save_reordered_pdf_bytes(target_bytes, target_order);
    }
    let normalized_target = save_reordered_pdf_bytes(target_bytes, target_order)?;
    let mut target_doc =
        lopdf::Document::load_mem(&normalized_target).map_err(|e| format!("{e}"))?;
    let mut src_doc = lopdf::Document::load_mem(src_bytes).map_err(|e| format!("{e}"))?;

    let src_orig_ids: Vec<lopdf::ObjectId> = src_doc.get_pages().values().copied().collect();
    if src_page_indices.iter().any(|&idx| idx >= src_orig_ids.len()) {
        return Err("source page index out of bounds".into());
    }
    resolve_inherited_page_attrs(&mut src_doc, &src_orig_ids);

    let target_pages_root = pages_root_id(&target_doc)?;
    let mut existing_kids: Vec<lopdf::Object> = target_doc
        .get_pages()
        .values()
        .copied()
        .map(lopdf::Object::Reference)
        .collect();

    let mut remap: std::collections::HashMap<lopdf::ObjectId, lopdf::ObjectId> =
        std::collections::HashMap::new();
    let mut inserted_kids: Vec<lopdf::Object> = Vec::with_capacity(src_page_indices.len());

    for &src_idx in src_page_indices {
        let src_page_id = src_orig_ids[src_idx];
        let mut page_dict = src_doc
            .get_object(src_page_id)
            .ok()
            .and_then(|o| o.as_dict().ok())
            .cloned()
            .ok_or_else(|| "missing source page dictionary".to_string())?;
        page_dict.remove(b"Parent");
        page_dict.remove(b"StructParents");
        let mut page_obj = lopdf::Object::Dictionary(page_dict);
        rewrite_obj_refs(&mut page_obj, &src_doc, &mut target_doc, &mut remap);
        if let lopdf::Object::Dictionary(ref mut d) = page_obj {
            d.set("Parent", lopdf::Object::Reference(target_pages_root));
        }
        let new_page_id = target_doc.add_object(page_obj);
        inserted_kids.push(lopdf::Object::Reference(new_page_id));
    }

    let insert_pos = (insert_after_slot + 1).min(existing_kids.len());
    existing_kids.splice(insert_pos..insert_pos, inserted_kids);
    let total_count = existing_kids.len() as i64;

    if let Ok(lopdf::Object::Dictionary(root_pages)) = target_doc.get_object_mut(target_pages_root)
    {
        root_pages.set("Kids", lopdf::Object::Array(existing_kids));
        root_pages.set("Count", lopdf::Object::Integer(total_count));
    }

    let mut out = Vec::new();
    target_doc.save_to(&mut out).map_err(|e| format!("{e}"))?;
    Ok(out)
}

/// Compute a fast content fingerprint for each page of a PDF (hashing page
/// dimensions + content stream bytes) so historical PDF versions can be diffed
/// page-by-page even for image-only PDFs.
pub(super) fn pdf_page_fingerprints(bytes: &[u8]) -> Vec<u64> {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    let Ok(doc) = lopdf::Document::load_mem(bytes) else {
        return Vec::new();
    };
    let page_map = doc.get_pages();
    let mut out = Vec::with_capacity(page_map.len());
    for (_, &page_id) in &page_map {
        let mut h = DefaultHasher::new();
        let content = doc.get_page_content(page_id);
        content.hash(&mut h);
        if let Ok(lopdf::Object::Dictionary(dict)) = doc.get_object(page_id) {
            if let Ok(mb) = dict.get(b"MediaBox") {
                format!("{mb:?}").hash(&mut h);
            }
            if let Ok(rot) = dict.get(b"Rotate") {
                format!("{rot:?}").hash(&mut h);
            }
        }
        out.push(h.finish());
    }
    out
}

/// Compute `(pages_added, pages_removed, pages_moved)` between two PDF byte
/// snapshots by fingerprinting each page's dimensions and content stream.
pub(super) fn pdf_page_diff_counts(prev_bytes: &[u8], new_bytes: &[u8]) -> (i64, i64, i64) {
    let prev_fps = pdf_page_fingerprints(prev_bytes);
    let new_fps = pdf_page_fingerprints(new_bytes);
    let mut used_prev = vec![false; prev_fps.len()];
    let mut matched_new = vec![false; new_fps.len()];
    let mut added = 0i64;
    let mut moved = 0i64;

    // Pass 1: exact-position matches.
    for (i, &nfp) in new_fps.iter().enumerate() {
        if prev_fps.get(i) == Some(&nfp) {
            used_prev[i] = true;
            matched_new[i] = true;
        }
    }
    // Pass 2: moved or added pages.
    for (i, &nfp) in new_fps.iter().enumerate() {
        if matched_new[i] {
            continue;
        }
        if let Some(p_idx) = (0..prev_fps.len()).find(|&p| !used_prev[p] && prev_fps[p] == nfp) {
            used_prev[p_idx] = true;
            moved += 1;
        } else {
            added += 1;
        }
    }
    // Pass 3: removed pages.
    let removed = used_prev.iter().filter(|&&u| !u).count() as i64;
    (added, removed, moved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::{Document, Object, Stream, dictionary};

    #[test]
    fn lopdf_and_hayro_render_pdf_end_to_end() {
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let content_id = doc.add_object(Stream::new(dictionary! {}, Vec::new()));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 200.into(), 300.into()],
            "Contents" => content_id,
        });
        doc.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! {
                "Type" => "Pages",
                "Kids" => vec![page_id.into()],
                "Count" => 1,
            }),
        );
        let catalog_id = doc.add_object(dictionary! {
            "Type" => "Catalog",
            "Pages" => pages_id,
        });
        let info_id = doc.add_object(dictionary! {
            "Title" => Object::string_literal("Peeklet Test PDF"),
        });
        doc.trailer.set("Root", catalog_id);
        doc.trailer.set("Info", info_id);

        let tmp = std::env::temp_dir().join(format!(
            "peeklet-pdf-test-{}.pdf",
            std::process::id()
        ));
        doc.save(&tmp).expect("save test pdf");
        let summary = load_pdf_summary(&tmp.to_string_lossy()).expect("load test pdf summary");
        let _ = std::fs::remove_file(&tmp);

        assert_eq!(summary.meta.page_count, 1);
        assert_eq!(summary.meta.version, "1.5");
        assert_eq!(summary.meta.title.as_deref(), Some("Peeklet Test PDF"));
        assert_eq!(summary.page_sizes.len(), 1);

        let pdf = hayro::hayro_syntax::Pdf::new(summary.bytes).expect("parse hayro pdf");
        let cache = hayro::RenderCache::new();
        let page = render_pdf_page(&pdf, &cache, 0, None).expect("render page 0");
        assert_eq!(page.width, 300);
        assert_eq!(page.height, 450);
    }

    #[test]
    fn recolor_rgba_to_bgra_remaps_achromatic_without_halo_and_preserves_color() {
        let palette = PdfColorPreset::Theme.palette(ThemeMode::Dark).unwrap();
        // Pixel 0: pure white (bg), Pixel 1: pure black (text), Pixel 2: vivid red (saturated)
        let mut buf = vec![
            255, 255, 255, 255, // white -> bg
            0, 0, 0, 255,       // black -> text
            255, 0, 0, 255,     // pure red -> preserved red (swizzled to BGRA)
        ];
        recolor_rgba_to_bgra(&mut buf, Some(palette));
        // BGRA order: [b, g, r, a]
        assert_eq!(&buf[0..3], &[palette.bg[2], palette.bg[1], palette.bg[0]]);
        assert_eq!(&buf[4..7], &[palette.text[2], palette.text[1], palette.text[0]]);
        assert_eq!(buf[10], 255); // red channel preserved at R (index 2 of pixel 2)
        assert_eq!(buf[8], 0);    // blue channel stays 0
    }

    #[test]
    fn to_unicode_cmap_decodes_shifted_subset_codes() {
        let cmap = r#"
            1 begincodespacerange
            <00> <FF>
            endcodespacerange
            1 beginbfrange
            <64> <7D> <0061>
            endbfrange
        "#;
        let parsed = PdfToUnicodeMap::parse(cmap).expect("parse cmap");
        // Byte 'h' (0x68) maps to 'e' (0x65), 'g' (0x67) maps to 'd' (0x64).
        assert_eq!(parsed.decode(b"hg").as_deref(), Some("ed"));
    }

    #[test]
    fn save_reordered_pdf_bytes_persists_new_page_order() {
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let c1 = doc.add_object(Stream::new(dictionary! {}, Vec::new()));
        let c2 = doc.add_object(Stream::new(dictionary! {}, Vec::new()));
        let p1 = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 200.into(), 300.into()],
            "Contents" => c1,
        });
        let p2 = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 400.into(), 500.into()],
            "Contents" => c2,
        });
        doc.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! {
                "Type" => "Pages",
                "Kids" => vec![p1.into(), p2.into()],
                "Count" => 2,
            }),
        );
        let catalog_id = doc.add_object(dictionary! {
            "Type" => "Catalog",
            "Pages" => pages_id,
        });
        doc.trailer.set("Root", catalog_id);

        let mut raw = Vec::new();
        doc.save_to(&mut raw).expect("serialize 2-page pdf");
        let reordered = save_reordered_pdf_bytes(&raw, &[1, 0]).expect("reorder pdf");
        let reloaded = Document::load_mem(&reordered).expect("reload reordered pdf");
        let pages: Vec<lopdf::ObjectId> = reloaded.get_pages().values().copied().collect();
        assert_eq!(pages.len(), 2);
        let box0 = page_media_box(&reloaded, pages[0]);
        let box1 = page_media_box(&reloaded, pages[1]);
        assert!((box0.2 - 400.0).abs() < 0.5);
        assert!((box1.2 - 200.0).abs() < 0.5);
    }

    #[test]
    fn pdf_delete_duplicate_and_cross_pdf_paste_work() {
        let make_pdf = |widths: &[i64]| -> Vec<u8> {
            let mut doc = Document::with_version("1.5");
            let pages_id = doc.new_object_id();
            let mut kids = Vec::new();
            for &w in widths {
                let c = doc.add_object(Stream::new(dictionary! {}, format!("BT ({w}) Tj ET").into_bytes()));
                let p = doc.add_object(dictionary! {
                    "Type" => "Page",
                    "Parent" => pages_id,
                    "MediaBox" => vec![0.into(), 0.into(), w.into(), 300.into()],
                    "Contents" => c,
                });
                kids.push(p.into());
            }
            doc.objects.insert(
                pages_id,
                Object::Dictionary(dictionary! {
                    "Type" => "Pages",
                    "Kids" => kids,
                    "Count" => widths.len() as i64,
                }),
            );
            let catalog_id = doc.add_object(dictionary! {
                "Type" => "Catalog",
                "Pages" => pages_id,
            });
            doc.trailer.set("Root", catalog_id);
            let mut out = Vec::new();
            doc.save_to(&mut out).expect("serialize test pdf");
            out
        };

        let pdf_a = make_pdf(&[200, 400, 600]);
        let pdf_b = make_pdf(&[333, 555]);

        // Duplicate page 0 and delete page 1: [0, 0, 2]
        let dup_del = save_reordered_pdf_bytes(&pdf_a, &[0, 0, 2]).expect("duplicate + delete");
        let reloaded = Document::load_mem(&dup_del).expect("reload dup_del");
        let pages: Vec<lopdf::ObjectId> = reloaded.get_pages().values().copied().collect();
        assert_eq!(pages.len(), 3);
        assert_ne!(pages[0], pages[1], "duplicated pages must have distinct ObjectIds");
        assert!((page_media_box(&reloaded, pages[0]).2 - 200.0).abs() < 0.5);
        assert!((page_media_box(&reloaded, pages[1]).2 - 200.0).abs() < 0.5);
        assert!((page_media_box(&reloaded, pages[2]).2 - 600.0).abs() < 0.5);

        // Cross-PDF paste: paste both pages of pdf_b after slot 0 of pdf_a -> [200, 333, 555, 400, 600]
        let pasted = insert_pdf_pages_from_bytes(&pdf_a, &[0, 1, 2], 0, &pdf_b, &[0, 1])
            .expect("cross-pdf paste");
        let merged = Document::load_mem(&pasted).expect("reload merged pdf");
        let merged_pages: Vec<lopdf::ObjectId> = merged.get_pages().values().copied().collect();
        assert_eq!(merged_pages.len(), 5);
        let widths: Vec<i32> = merged_pages
            .iter()
            .map(|&id| page_media_box(&merged, id).2.round() as i32)
            .collect();
        assert_eq!(widths, vec![200, 333, 555, 400, 600]);

        // Fingerprints distinguish pages with different dimensions/contents.
        let fps = pdf_page_fingerprints(&pasted);
        assert_eq!(fps.len(), 5);
        assert_ne!(fps[0], fps[1]);
        assert_ne!(fps[1], fps[2]);
    }

    #[test]
    fn camera_raw_adjustments_identity_exposure_saturation_and_vignette() {
        let src = vec![
            120, 80, 40, 255, // pixel 0 (corner)
            120, 80, 40, 255, // pixel 1
            120, 80, 40, 255, // pixel 2
            120, 80, 40, 255, // pixel 3
        ];

        // Identity preserves pixels exactly.
        let id = ImageAdjustments::default();
        assert!(id.is_identity());
        assert_eq!(apply_image_adjustments(&src, 2, 2, &id, false), src);

        // Positive exposure brightens channels.
        let mut bright = id;
        bright.exposure = 0.5;
        let out_exp = apply_image_adjustments(&src, 2, 2, &bright, false);
        assert!(out_exp[0] > src[0] && out_exp[1] > src[1] && out_exp[2] > src[2]);
        assert_eq!(out_exp[3], 255);

        // Saturation = -1.0 produces neutral grayscale (R == G == B).
        let mut desat = id;
        desat.saturation = -1.0;
        let out_gray = apply_image_adjustments(&src, 2, 2, &desat, false);
        assert_eq!(out_gray[0], out_gray[1]);
        assert_eq!(out_gray[1], out_gray[2]);

        // Positive vignette darkens corner pixels.
        let mut vig = id;
        vig.vignette = 0.8;
        let out_vig = apply_image_adjustments(&src, 2, 2, &vig, false);
        assert!(out_vig[0] < src[0]);
    }
}
