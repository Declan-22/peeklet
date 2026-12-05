//! Root view: top bar, middle row (left dock + tab bar/preview +
//! right dock), bottom bar, menu overlay. Owns tabs, dock layout, menus,
//! hover tweens, and drag-resize state.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use chrono::Datelike;
use image::ImageDecoder;
use std::time::{Duration, Instant};

use gpui::{
    App, ClipboardItem, Context, FocusHandle, Font, FontFeatures, FontStyle, FontWeight,
    HighlightStyle, Hsla, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, Point, Render,
    ScrollDelta, ScrollHandle, ScrollWheelEvent, ShapedLine, StyledText, TextRun, WeakEntity,
    Window, deferred, div, point, prelude::*, px, rgba, svg,
};

use super::chrome::{
    BOTTOM_BAR_HEIGHT, BottomBar, SidebarBottomBar, TOOLBAR_HEIGHT, Toolbar, TOP_BAR_HEIGHT, TopBar,
};
use super::dock::{DOCK_DEFAULT_WIDTH, DockView};
use super::dropdown::AppMenu;
use super::ink::{self, InkHistory, InkStroke};
use super::markdown;
use super::md_actions::{
    code_pos_for_row, delete_lines, detect_indent_width, duplicate_lines, indent_lines, move_lines,
    outdent_lines, quote_pos_for_row, smart_backspace_pair, smart_enter, smart_tab,
    smart_type_char, table_row_kind, toggle_line_comment,
};
use super::media_io::{
    InkRenderCache, PdfColorPreset, PdfDocState, bake_annotated_image, file_name_of,
};
use super::media_view::{CropHandle, PdfSelection};
use super::modals::{SettingsModalState, modal_button, render_settings_modal};
use super::panels::{DockSide, PanelKind};
use super::search::{
    GS_DIVIDER_H, GS_HEADER_H, GS_LINE_H, GS_PDF_LINE_H, GlobalSearchRow, GlobalSearchState,
    GlobalSearchTabSource, PdfMatch, SearchOptions, TextMatch, find_pdf_matches, find_text_matches,
};
use super::svg_view;
use super::syntax::{highlight_line_spans, is_code_path};
use super::typst_view;
use crate::editor::EditorState;
use crate::persist::{Store, TabRecord};
use crate::theme::{ThemeMode, WEIGHT_MEDIUM, rem, with_alpha};

#[derive(Clone)]
pub struct Tab {
    pub id: usize,
    pub title: String,
    /// Backing file path, if any. Write-through keeps it in sync.
    pub path: Option<String>,
    /// Pinned tabs stay grouped at the start of the tab bar.
    pub pinned: bool,
}

impl Tab {
    pub fn is_welcome(&self) -> bool {
        self.path.is_none() && self.title == "Welcome"
    }

    pub fn is_global_search(&self) -> bool {
        self.path.is_none() && self.title == "Global Search"
    }

    pub fn is_special(&self) -> bool {
        self.is_welcome() || self.is_global_search()
    }
}

#[derive(Clone)]
pub(crate) struct FileInfo {
    pub name: String,
    pub size: String,
    pub dimensions: Option<String>,
    pub dpi: Option<String>,
    pub modified: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FileColorPalette {
    pub path: String,
    pub file_name: String,
    pub name: Option<String>,
    pub swatches: Vec<Option<[u8; 3]>>,
}

impl FileColorPalette {
    pub fn display_name(&self) -> &str {
        self.name
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&self.file_name)
    }

    pub fn has_any_filled(&self) -> bool {
        self.swatches.iter().any(|s| s.is_some())
    }
}

fn parse_color_palettes(raw: &str) -> Vec<FileColorPalette> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let mut parts = line.splitn(3, '\t');
        let Some(path) = parts.next() else {
            continue;
        };
        let Some(hexes) = parts.next() else {
            continue;
        };
        let custom_name = parts
            .next()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let path = path.trim();
        if path.is_empty() {
            continue;
        }
        let mut swatches = Vec::new();
        for tok in hexes.split(',') {
            let trimmed = tok.trim();
            if trimmed == "-" {
                swatches.push(None);
                continue;
            }
            let s = trimmed.strip_prefix('#').unwrap_or(trimmed);
            if s.len() == 6 {
                if let (Ok(r), Ok(g), Ok(b)) = (
                    u8::from_str_radix(&s[0..2], 16),
                    u8::from_str_radix(&s[2..4], 16),
                    u8::from_str_radix(&s[4..6], 16),
                ) {
                    swatches.push(Some([r, g, b]));
                }
            }
        }
        if swatches.iter().any(|s| s.is_some()) || custom_name.is_some() || swatches.len() > 6 {
            out.push(FileColorPalette {
                file_name: file_name_of(path),
                name: custom_name,
                path: path.to_string(),
                swatches,
            });
        }
    }
    out
}

fn serialize_color_palettes(palettes: &[FileColorPalette]) -> String {
    let mut lines = Vec::new();
    for p in palettes {
        if !p.has_any_filled()
            && p.name.as_deref().unwrap_or("").trim().is_empty()
            && p.swatches.len() <= 6
        {
            continue;
        }
        let hexes: Vec<String> = p
            .swatches
            .iter()
            .map(|slot| match slot {
                Some(c) => format!("{:02X}{:02X}{:02X}", c[0], c[1], c[2]),
                None => "-".to_string(),
            })
            .collect();
        if let Some(name) = p.name.as_deref().filter(|s| !s.trim().is_empty()) {
            let clean_name = name.replace(['\t', '\r', '\n'], " ");
            lines.push(format!("{}\t{}\t{}", p.path, hexes.join(","), clean_name));
        } else {
            lines.push(format!("{}\t{}", p.path, hexes.join(",")));
        }
    }
    lines.join("\n")
}

impl FileInfo {
    fn empty() -> Self {
        Self {
            name: "No file selected".into(),
            size: "—".into(),
            dimensions: None,
            dpi: None,
            modified: "—".into(),
        }
    }
}

/// The colours offered for the pen and the highlighter.
pub const INK_PALETTE: [u32; 16] = [
    0xFFD200, 0xFFA000, 0xF4511E, 0xE53935, 0x8E24AA, 0x7B1FA2, 0xD81B60, 0xEC407A,
    0x29B6F6, 0x1E88E5, 0x1565C0, 0x7CB342, 0x43A047, 0xFFFFFF, 0xE0E0E0, 0x212121,
];

/// Smallest and largest stroke size, in screen pixels at the fit zoom.
pub const INK_SIZE_MIN: f32 = 1.0;
pub const INK_SIZE_MAX: f32 = 40.0;

pub(crate) const ACCEPTED_FILE_EXTENSIONS: &[&str] = &[
    "txt", "md", "markdown", "typ", "rs", "toml", "json", "yaml", "yml", "xml", "html", "css",
    "js", "ts", "jsx", "tsx", "py", "go", "java", "c", "h", "cpp", "hpp", "sql", "ini",
    "conf", "csv", "tsv", "png", "jpg", "jpeg", "gif", "webp", "bmp", "tif", "tiff", "ico",
    "svg", "pdf", "mp3", "wav", "flac", "ogg", "m4a", "aac", "mp4", "mov",
    "avi", "mkv", "webm", "m4v", "obj", "fbx", "gltf", "glb", "stl", "ply", "3ds", "dae",
    "blend",
];

/// Build the native Open File dialog with organized file-type categories.
pub(crate) fn open_file_dialog() -> rfd::FileDialog {
    rfd::FileDialog::new()
        .add_filter("Supported Files", ACCEPTED_FILE_EXTENSIONS)
        .add_filter("Documents", &["pdf", "md", "markdown", "txt", "csv", "tsv"])
        .add_filter("Math & Typesetting", &["typ", "md", "markdown", "pdf"])
        .add_filter(
            "Code & Config",
            &[
                "rs", "py", "js", "ts", "jsx", "tsx", "c", "h", "cpp", "hpp", "go", "java",
                "html", "css", "sql", "json", "toml", "yaml", "yml", "xml", "ini", "conf",
            ],
        )
        .add_filter(
            "Images & Vector",
            &["png", "jpg", "jpeg", "gif", "webp", "bmp", "tif", "tiff", "ico", "svg"],
        )
        .add_filter(
            "Audio & Video",
            &["mp3", "wav", "flac", "ogg", "m4a", "aac", "mp4", "mov", "avi", "mkv", "webm", "m4v"],
        )
        .add_filter(
            "3D Models",
            &["obj", "fbx", "gltf", "glb", "stl", "ply", "3ds", "dae", "blend"],
        )
}

/// Fallback width estimate for a tab before its first layout pass measures it.
pub(crate) const TAB_FALLBACK_WIDTH: f32 = 128.0;

#[derive(Clone, Copy, Debug)]
pub(crate) struct TabReorderDrag {
    pub tab_id: usize,
    pub origin_x: f32,
    pub offset_x: f32,
    pub active: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct PdfPageReorderDrag {
    pub path: String,
    pub grab_slot: usize,
    pub src_page: usize,
    pub dragged_slots: Vec<usize>,
    pub dragged_srcs: Vec<usize>,
    pub origin_y: f32,
    pub offset_y: f32,
    pub insert_idx: usize,
    pub active: bool,
    pub shift: bool,
    pub ctrl: bool,
    pub initial_order: Vec<usize>,
}

#[derive(Clone)]
pub(super) struct PdfPageClipboard {
    pub source_bytes: std::sync::Arc<Vec<u8>>,
    pub src_pages: Vec<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MarkdownViewMode {
    /// Neither toolbar toggle active: plain editable Markdown with accented symbols.
    Plain,
    /// Left: editable raw Markdown; Right: live rendered Markdown preview.
    Split,
    /// Live preview: every line rendered except the active cursor line.
    Stacked,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MarkdownFont {
    Sans,
    Serif,
    Mono,
}

impl MarkdownFont {
    pub fn family(self) -> &'static str {
        match self {
            Self::Sans => crate::theme::FONT_TEXT,
            Self::Serif => crate::theme::FONT_SERIF,
            Self::Mono => crate::theme::FONT_MONO,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Sans => "Sans",
            Self::Serif => "Serif",
            Self::Mono => "Mono",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sans => "sans",
            Self::Serif => "serif",
            Self::Mono => "mono",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "serif" => Self::Serif,
            "mono" => Self::Mono,
            _ => Self::Sans,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ViewerKind {
    Text,
    Image,
    Pdf,
    Audio,
    Video,
    ThreeD,
    Svg,
    Csv,
    Unknown,
}

fn viewer_kind(path: Option<&str>) -> ViewerKind {
    let Some(path) = path else {
        return ViewerKind::Text;
    };
    let ext = std::path::Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "tif" | "tiff" | "ico" => {
            ViewerKind::Image
        }
        "pdf" => ViewerKind::Pdf,
        "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" => ViewerKind::Audio,
        "mp4" | "mov" | "avi" | "mkv" | "webm" | "m4v" => ViewerKind::Video,
        "obj" | "fbx" | "gltf" | "glb" | "stl" | "ply" | "3ds" | "dae" | "blend" => {
            ViewerKind::ThreeD
        }
        "svg" => ViewerKind::Svg,
        "csv" | "tsv" => ViewerKind::Csv,
        "txt" | "md" | "markdown" | "typ" | "rs" | "toml" | "json" | "yaml" | "yml" | "xml"
        | "html" | "css" | "js" | "ts" | "jsx" | "tsx" | "py" | "go" | "java"
        | "c" | "h" | "cpp" | "hpp" | "sql" | "ini" | "conf" => ViewerKind::Text,
        _ => ViewerKind::Unknown,
    }
}

fn format_file_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[derive(Clone)]
pub struct ProjectEntry {
    pub path: std::path::PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub is_expanded: bool,
    pub has_visible_children: bool,
    pub depth: usize,
    pub is_last: bool,
    /// For each ancestor column `0..(depth - 1)`, whether that ancestor still
    /// has a subsequent sibling so its vertical hierarchy guide continues.
    pub ancestor_has_next: Vec<bool>,
}

const PREVIEW_FONT_SIZE: f32 = 15.0;
const PREVIEW_LINE_HEIGHT: f32 = 24.0;
const PREVIEW_TOP_PAD: f32 = 24.0;
const PREVIEW_BOTTOM_PAD: f32 = 48.0;
const CARET_HEIGHT: f32 = 17.0;

fn content_height_for_rows(rows: usize, scale: f32) -> f32 {
    (rows as f32 * PREVIEW_LINE_HEIGHT + PREVIEW_TOP_PAD + PREVIEW_BOTTOM_PAD) * scale
}
/// Widest the text column ever gets; it stays centered in the viewport.
const MAX_TEXT_WIDTH: f32 = 720.0;
/// Smallest margin kept between the text column and the viewport edge.
const MIN_COLUMN_MARGIN: f32 = 24.0;

/// Resolved preview layout in center-column coordinates. The text column is
/// centered: it grows to `MAX_TEXT_WIDTH`, then the leftover space becomes
/// equal margins.
struct PreviewGeometry {
    /// Center-column width (window minus open docks).
    col_w: f32,
    /// Left occupancy: sidebar width (so text column starts after it).
    left_occ: f32,
    /// Left margin (static).
    margin: f32,
    /// Wrap width (f32::MAX disables wrapping).
    measure: f32,
    /// Rendered text block width.
    text_width: f32,
    /// Whether text wraps.
    wrap: bool,
}

const LINE_NUMBER_GUTTER_WIDTH: f32 = 76.0;

fn preview_geometry(
    view_w: f32,
    left_occ: f32,
    right_occ: f32,
    wrap: bool,
    gutter: f32,
) -> PreviewGeometry {
    let col = (view_w - left_occ - right_occ).max(0.0);
    let left_margin = if gutter > 0.0 { gutter } else { MIN_COLUMN_MARGIN };
    let right_margin = MIN_COLUMN_MARGIN;
    let (measure, text_width) = if wrap {
        let m = (col - left_margin - right_margin).max(0.0);
        (m, m)
    } else {
        (f32::MAX, (col - left_margin).max(0.0))
    };
    PreviewGeometry { col_w: col, left_occ, margin: left_margin, measure, text_width, wrap }
}

fn preview_text_left(geo: &PreviewGeometry) -> f32 {
    geo.left_occ + geo.margin
}

/// Cached visual wrap map for a single text buffer.
///
/// Only built when wrapping is enabled (`measure != f32::MAX`). When wrapping
/// is off, visual row `i` is always buffer line `i` so no wrap map is needed.
/// Moving the cursor or dragging a selection never invalidates this cache.
pub(super) struct EditorWrapCache {
    /// Visual rows: `(buffer_line, start_byte, end_byte)`.
    rows: Vec<(usize, usize, usize)>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) enum PdfPageDiffKind {
    Unchanged { page_num: usize },
    Moved { from: usize, to: usize },
    Added { page_num: usize },
    Removed { page_num: usize },
}

pub(super) struct PdfDiffCard {
    pub kind: PdfPageDiffKind,
    pub thumb_w: f32,
    pub thumb_h: f32,
    pub image: Option<std::sync::Arc<gpui::RenderImage>>,
}

pub(super) struct PdfHistoryDiff {
    pub target_bytes: std::sync::Arc<Vec<u8>>,
    pub cards: Vec<PdfDiffCard>,
    pub added: usize,
    pub removed: usize,
    pub moved: usize,
    pub loading: bool,
}

/// Active inline-diff preview when the user selects a saved version in the
/// Version History sidebar (supports both text/code/Markdown/Typst and PDF).
pub(super) struct HistoryPreview {
    pub version_id: i64,
    pub file_path: String,
    pub title: String,
    pub target_text: String,
    pub diff: crate::history::InlineDiff,
    pub pdf_diff: Option<PdfHistoryDiff>,
    pub scroll_offset: f32,
    pub changed_line_indices: Vec<usize>,
    pub current_change_idx: usize,
}

/// Rendered as a single `StyledText` run so glyph positions match `shape_row`
/// to the exact subpixel with zero flexbox rounding drift.
struct VisibleRow {
    text: String,
    row_byte_start: usize,
    highlights: Vec<(std::ops::Range<usize>, HighlightStyle)>,
    buffer_line: usize,
    is_first_wrap_row: bool,
    is_last_wrap_row: bool,
    in_code_block: bool,
    code_lang: Option<String>,
    /// Carets `(x, height)` within the row (1 normally, multiple for multi-cursor).
    carets: Vec<(f32, f32)>,
    /// Selection x-ranges (px) within the row, if any overlap it.
    sels_px: Vec<(f32, f32)>,
    /// Number of vertical indent guide levels to render on this row (code files).
    indent_guides: usize,
}

/// Shape-measured width of a preview string via the window text system.
fn measure_text(
    window: &mut Window,
    text: &str,
    color: Hsla,
    size: f32,
    weight: FontWeight,
    font_family: &'static str,
) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    shape_row(window, text, color, size, weight, font_family)
        .width()
        .as_f32()
}

/// Shape one preview run. Callers split edges from the returned layout
/// so positions match rendered text exactly.
fn shape_row(
    window: &mut Window,
    text: &str,
    color: Hsla,
    size: f32,
    weight: FontWeight,
    font_family: &'static str,
) -> ShapedLine {
    let font = Font {
        family: font_family.into(),
        features: FontFeatures::default(),
        fallbacks: None,
        weight,
        style: FontStyle::Normal,
    };
    let run = TextRun {
        len: text.len(),
        font,
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(text.to_string().into(), px(size), &[run], None)
}

/// Convert syntax spans on `line_text` into `StyledText` highlight ranges
/// relative to the wrapped row slice `rs..re`.
fn row_highlights(
    rs: usize,
    re: usize,
    default_color: u32,
    spans: &[(u32, usize, usize)],
) -> Vec<(std::ops::Range<usize>, HighlightStyle)> {
    let mut out = Vec::new();
    for &(c, s, e) in spans {
        if c == default_color {
            continue;
        }
        let a = s.max(rs);
        let b = e.min(re);
        if a < b {
            out.push((
                (a - rs)..(b - rs),
                HighlightStyle {
                    color: Some(Hsla::from(rgba(c))),
                    ..Default::default()
                },
            ));
        }
    }
    out
}

pub struct RootView {
    pub(super) tabs: Vec<Tab>,
    pub(super) active_tab: usize,
    next_tab_id: usize,
    visible_left: Option<PanelKind>,
    visible_right: Option<PanelKind>,
    /// Per-tab remembered left sidebar panel so switching between e.g. a PDF
    /// tab and a code tab restores each tab's own sidebar panel automatically.
    tab_sidebar_panels: HashMap<usize, PanelKind>,
    left_width: f32,
    left_sidebar_progress: f32,
    left_sidebar_target: f32,
    left_sidebar_animating: bool,
    /// Animated index of the active left-sidebar switcher button (0.0 = Explorer, 1.0 = Pages).
    pub sidebar_toggle_pos: f32,
    sidebar_toggle_target: f32,
    sidebar_toggle_animating: bool,
    right_width: f32,
    /// Active dock drag: (side being resized, last cursor x, window width).
    /// Widths are unclamped; the only rule is the docks never overlap.
    drag: Option<(DockSide, f32, f32)>,
    pub(super) recent_files: Vec<String>,
    /// Bookmarked file paths saved for quick reopening.
    pub(super) bookmarked_tabs: Vec<String>,
    pub(crate) hovered_bookmark_row: Option<usize>,
    pub(crate) hovered_bookmark_btn: Option<usize>,
    project_root: Option<std::path::PathBuf>,
    project_expanded: HashSet<std::path::PathBuf>,
    cached_project_entries: Rc<Vec<ProjectEntry>>,
    hovered_tab: Option<usize>,
    pub(crate) tab_scroll_offset: f32,
    tab_scroll_drag: Option<(f32, f32)>,
    pub(crate) tab_reorder: Option<TabReorderDrag>,
    pub(crate) tab_slide_offsets: HashMap<usize, f32>,
    /// Last measured rendered width (px) of each tab, updated during paint.
    pub(crate) tab_widths: Rc<std::cell::RefCell<HashMap<usize, f32>>>,
    /// Last measured rendered width (px) of `#tab-viewport`, updated during paint.
    pub(crate) tab_viewport_width: Rc<std::cell::Cell<f32>>,
    pending_startup_tab_center: bool,
    tab_slide_animating: bool,
    pub(crate) hovered_close_tab: Option<usize>,
    pub(crate) hovered_pin_tab: Option<usize>,
    /// Active tab right-click context menu: `(tab_id, window_x, window_y)`.
    pub(super) tab_context_menu: Option<(usize, f32, f32)>,
    /// Pop-in animation progress (`0.0..=1.0`) for `tab_context_menu`.
    pub(super) tab_context_menu_progress: f32,
    pub(super) store: Store,
    /// When true (`--new-window` pop-out workspace), this window starts fresh
    /// and never overwrites the primary window's persisted tabs or dock layout.
    ephemeral_session: bool,
    pub(super) image_assets: HashMap<String, (Arc<gpui::Image>, u32, u32)>,
    pub(crate) image_adjustments: HashMap<String, super::media_io::ImageAdjustments>,
    pub(super) image_proxies: HashMap<String, super::media_io::ImagePreviewProxy>,
    pub(super) image_proxy_loading: HashSet<String>,
    pub(super) image_adjusted_previews: HashMap<String, Arc<gpui::RenderImage>>,
    pub(super) image_evicted_previews: Vec<Arc<gpui::RenderImage>>,
    /// Coalescing flags so off-thread Camera Raw preview renders never queue up
    /// or block the UI thread while dragging sliders.
    pub(super) image_raw_render_in_flight: HashSet<String>,
    pub(super) image_raw_render_dirty: HashSet<String>,
    /// Active Camera Raw slider drag: `(image_path, field, track_left_x, track_width)`.
    pub(crate) raw_slider_drag: Option<(String, super::media_io::RawSliderField, f32, f32)>,
    /// Active inline numeric edit on a Camera Raw slider: `(path, field, draft, select_all)`.
    pub(crate) raw_slider_editing: Option<(String, super::media_io::RawSliderField, String, bool)>,
    /// Last painted `(left_x, width)` of each Camera Raw slider track for accurate dragging.
    pub(crate) raw_slider_bounds: Rc<std::cell::RefCell<HashMap<super::media_io::RawSliderField, (f32, f32)>>>,
    /// Saved eyedropper color palettes grouped by source image file path.
    pub(crate) color_palettes: Vec<FileColorPalette>,
    /// Live eyedropper hover preview: `(rgb, window_pos)`.
    pub(crate) eyedropper_hover: Option<([u8; 3], Point<gpui::Pixels>)>,
    /// Last color picked via the eyedropper, armed for stamping into a swatch slot.
    pub(crate) eyedropper_picked: Option<[u8; 3]>,
    /// Currently hovered swatch `(palette_path, swatch_idx)` in the Color Palette panel.
    pub(crate) palette_hovered_swatch: Option<(String, usize)>,
    /// Currently hovered delete-swatch button `(palette_path, swatch_idx)` for tooltip display.
    pub(crate) palette_delete_hover: Option<(String, usize)>,
    /// Active inline rename on a Color Palette header: `(palette_path, draft)`.
    pub(crate) palette_renaming: Option<(String, String)>,
    /// Brief copy confirmation `(palette_path, swatch_idx, format_label)` on a swatch.
    pub(crate) palette_copied_badge: Option<(String, usize, &'static str)>,
    pub(super) image_loading: HashSet<String>,
    pub(super) image_load_errors: HashSet<String>,
    pub(super) pdf_docs: HashMap<String, PdfDocState>,
    pub(super) pdf_loading: HashSet<String>,
    pub(super) pdf_load_errors: HashSet<String>,
    pub(super) pdf_selection: Option<PdfSelection>,
    pub(super) pdf_page_bounds: Rc<std::cell::RefCell<HashMap<usize, (f32, f32, f32, f32)>>>,
    pub(crate) typst_selection: Option<typst_view::TypstSelection>,
    pub(crate) typst_page_bounds: Rc<std::cell::RefCell<HashMap<usize, (f32, f32, f32, f32)>>>,
    pub(super) typst_compiled_doc: Option<typst_view::CompiledTypstDoc>,
    pub(super) typst_compiled_tab: Option<(usize, u32, u32)>,
    pub(super) typst_pending_key: u64,
    pub(super) typst_debounce_task: Option<gpui::Task<()>>,
    pub(super) typst_error_copied: bool,
    pub(super) typst_error_copy_gen: u64,
    pub(super) history: crate::history::HistoryStore,
    pub(super) history_preview: Option<HistoryPreview>,
    pub(super) history_renaming: Option<(i64, String)>,
    /// Cached `(added, removed, moved)` diff stats comparing the current active
    /// file state against each historical version `(path, cur_fp, version_id)`,
    /// so Version History sidebar cards mimic the toolbar diff 1-to-1.
    pub(super) history_card_stats_cache: HashMap<(String, u64, i64), (usize, usize, usize)>,
    pub(super) history_card_stats_pending: HashSet<(String, u64, i64)>,
    /// Read-only selection in the Markdown Split rendered preview pane: `(anchor_line, current_line, dragging)`.
    pub(crate) md_preview_sel: Option<(usize, usize, bool)>,
    pub(crate) pdf_page_reorder: Option<PdfPageReorderDrag>,
    pub(crate) pdf_thumb_slide_offsets: HashMap<usize, f32>,
    pub(crate) pdf_thumb_heights: Rc<std::cell::RefCell<HashMap<usize, f32>>>,
    pub(super) pdf_thumb_slide_animating: bool,
    /// Cross-tab clipboard for copied PDF page(s).
    pub(super) pdf_page_clipboard: Option<PdfPageClipboard>,
    /// Active PDF page right-click context menu: `(pdf_path, optional_display_slot, window_x, window_y)`.
    pub(super) pdf_page_context_menu: Option<(String, Option<usize>, f32, f32)>,
    /// Pop-in animation progress (`0.0..=1.0`) for `pdf_page_context_menu`.
    pub(super) pdf_page_context_menu_progress: f32,
    /// Active PDF recoloring preset (persisted in SQLite under `pdf.color_preset`).
    pub pdf_color_preset: PdfColorPreset,
    /// Whether the toolbar PDF Colors modal is logically open.
    pub pdf_color_popup_open: bool,
    /// Open/close fade progress in `0.0..=1.0` for the PDF Colors modal.
    pub pdf_color_popup_progress: f32,
    pdf_color_popup_animating: bool,
    // -- toolbar expandable find & replace bar (`Ctrl+F`) --
    pub search_open: bool,
    pub search_progress: f32,
    search_animating: bool,
    pub search_query: String,
    pub search_replace: String,
    pub search_replace_open: bool,
    /// `Some(0)` = find input focused, `Some(1)` = replace input focused, `None` = editor focused.
    pub search_focused: Option<u8>,
    pub search_case_sensitive: bool,
    pub search_whole_word: bool,
    pub search_regex: bool,
    pub search_in_selection: bool,
    search_selection_range: Option<(usize, usize)>,
    pub search_text_matches: Vec<TextMatch>,
    pub search_pdf_matches: Vec<PdfMatch>,
    pub search_current: usize,
    pub search_regex_error: bool,
    /// Global UI scale multiplier (`0.75..=1.50`, persisted under `ui.scale`).
    pub ui_scale: f32,
    /// Per-tab state for `Global Search` (`Ctrl+Shift+F`) tabs.
    pub(crate) global_searches: HashMap<usize, GlobalSearchState>,
    pub(super) image_zoom: f32,
    pub(super) image_zoom_target: f32,
    pub(super) image_pan: (f32, f32),
    pub(super) image_pan_target: (f32, f32),
    image_zoom_tween_active: bool,
    pub(super) image_drag: Option<(MouseButton, f32, f32, f32, f32)>,
    /// Right-click start position on image preview to distinguish click vs pan drag.
    pub(super) image_right_down_pos: Option<(f32, f32)>,
    /// Active image right-click context menu: `(image_path, window_x, window_y)`.
    pub(super) image_context_menu: Option<(String, f32, f32)>,
    /// Pop-in animation progress (`0.0..=1.0`) for `image_context_menu`.
    pub(super) image_context_menu_progress: f32,
    /// Active crop rectangle in source-image pixel space `(x0, y0, x1, y1)`.
    pub(super) image_crop_rect: Option<(f32, f32, f32, f32)>,
    /// Active crop handle drag: `(handle, start_win_x, start_win_y, start_rect, max_bounds, scale_x, scale_y)`.
    pub(super) image_crop_drag: Option<(
        CropHandle,
        f32,
        f32,
        (f32, f32, f32, f32),
        (f32, f32, f32, f32),
        f32,
        f32,
    )>,
    /// Annotation strokes per image path, in source-image pixel space.
    pub(super) image_strokes: HashMap<String, Rc<Vec<InkStroke>>>,
    /// Undo/redo history for the annotations of each image.
    pub(super) image_history: HashMap<String, InkHistory>,
    /// Strokes removed by the eraser during the current drag, so the whole
    /// drag counts as one undo step.
    image_erased: Vec<InkStroke>,
    /// The stroke currently being drawn, if any.
    pub(super) image_current_stroke: Option<InkStroke>,
    /// True while the mouse button is held down on the canvas.
    image_drawing: bool,
    /// Scale of the image at the fit-to-window zoom level, used to keep the
    /// sampling density of new strokes constant.
    pub(super) image_fit: f32,
    /// Path of the image that is currently being annotated.
    image_ink_path: String,
    /// Last time an in-progress annotation caused a view repaint.
    pub(super) image_last_ink_notify: Instant,
    pub(super) image_ink_revision: u64,
    pub(super) image_ink_cache: Rc<RefCell<Option<InkRenderCache>>>,
    /// A transient message shown in the status bar.
    status_message: Option<(String, Instant)>,
    /// Colour of the pen strokes, as 0xRRGGBB.
    pub ink_pen_color: u32,
    /// Width of the pen strokes, in screen pixels at the fit zoom.
    pub ink_pen_size: f32,
    /// Colour of the highlighter strokes, as 0xRRGGBB.
    pub ink_highlighter_color: u32,
    /// Width of the highlighter strokes, in screen pixels at the fit zoom.
    pub ink_highlighter_size: f32,
    /// The ink tool whose settings popup is logically open, if any.
    pub ink_popup: Option<u8>,
    /// The ink tool whose popup is currently rendered (kept alive while closing).
    pub ink_popup_display: Option<u8>,
    /// Open/close transition progress in `0.0..=1.0`.
    pub ink_popup_progress: f32,
    ink_popup_animating: bool,
    /// True while the size slider is being dragged.
    pub ink_slider_dragging: bool,
    /// The thickness the handle is currently showing, in pixels.
    pub ink_handle: f32,
    /// The thickness the handle is heading for.
    pub ink_handle_target: f32,
    /// True while the handle is sliding.
    pub ink_handle_active: bool,
    /// Currently selected image-toolbar tool (0 = cursor, ...).
    pub image_toolbar_tool: usize,
    /// Whether the shapes dropdown is open.
    pub image_shapes_dropdown_open: bool,
    /// Currently selected shape in the shapes dropdown (0 = rectangle).
    pub image_shapes_selected: usize,
    /// Buffers keyed by tab id, created lazily.
    pub(super) editors: HashMap<usize, EditorState>,
    /// Tab ids with unsaved edits (dirty).
    pub(super) dirty_tabs: HashSet<usize>,
    /// `(len_bytes, hash)` of each text/code/markdown/svg tab as last loaded
    /// from or saved to disk, so undoing or reverting edits clears the dot.
    saved_text_hash: HashMap<usize, (usize, u64)>,
    /// Bumped only when text buffer content changes (never on cursor/selection
    /// moves) so the wrap cache stays valid across clicks, drags, and arrows.
    pub(super) editor_version: u64,
    pub(super) cached_wrap: Option<Rc<EditorWrapCache>>,
    cached_wrap_key: (usize, u64, u32),
    cached_split_wrap: Option<Rc<EditorWrapCache>>,
    cached_split_wrap_key: (usize, u64, u32, u8),
    /// Cached `(line_no, fence_language)` for all fenced code block delimiters
    /// in the active Markdown document, rebuilt only on `(active_tab, editor_version)`.
    cached_fence_lines: Rc<Vec<(usize, Option<String>)>>,
    cached_fence_key: (usize, u64),
    /// Preview focus follows the active tab.
    pub focus: FocusHandle,
    /// Instant of the last cursor move or edit; resets the 530ms blink phase
    /// so clicks and cursor moves never flash off prematurely.
    caret_blink_epoch: Instant,
    last_caret_visible: bool,
    blink_started: bool,
    /// Vertical scroll offset (px) of the preview viewport.
    scroll_offset: f32,
    /// Scrollbar drag: (pointer start y, scroll offset at start).
    scroll_drag: Option<(f32, f32)>,
    /// Number of rendered preview rows from the most recent frame.
    scroll_content_rows: usize,
    scrollbar_hovered: bool,
    /// Horizontal scroll offset (px) for unwrapped text/code files.
    pub(super) scroll_x: f32,
    /// Horizontal scrollbar drag: (pointer start x, scroll_x at start, track_w, thumb_w, max_x).
    scroll_x_drag: Option<(f32, f32, f32, f32, f32)>,
    /// Cached max pixel width across all lines when unwrapped.
    scroll_x_content_w: f32,
    scrollbar_x_hovered: bool,
    cached_max_line_w: f32,
    cached_max_line_key: (usize, u64),
    /// True while the left button is held for mouse selection.
    mouse_select: bool,
    /// True when the active mouse drag is adding/extending a secondary multi-selection.
    mouse_multi_select: bool,
    // -- hamburger menu state (Parametric behavior) --
    pub menu_open: bool,
    pub settings_open: bool,
    pub settings_progress: f32,
    settings_animating: bool,
    pub close_confirm: Option<usize>,
    pub settings_tab: usize,
    pub settings_shortcut_query: String,
    pub settings_shortcut_search_focused: bool,
    pub settings_scroll_handle: ScrollHandle,
    pub settings_toggle_progress: HashMap<&'static str, f32>,
    settings_toggle_animating: bool,
    pub wrap_text_files: bool,
    pub wrap_code_files: bool,
    pub line_numbers: bool,
    pub syntax_highlighting: bool,
    pub windows_open_with: bool,
    /// Active view mode for Markdown files (Plain, Split, or Stacked).
    pub markdown_mode: MarkdownViewMode,
    /// Selected font style for Markdown files (Sans, Serif, or Mono).
    pub md_font: MarkdownFont,
    /// Whether SVG Split View (code + live SVG preview) is enabled.
    pub svg_split_view: bool,
    pub typst_split_view: bool,
    /// Cached prepared SVG preview keyed by `(tab_id, editor_version, text_primary)`.
    pub(super) svg_preview_cache: Option<((usize, u64, u32), Arc<gpui::Image>, Option<(f32, f32)>)>,
    /// Horizontal split ratio (0.2..=0.8) for Split view; snaps to 0.5.
    md_split_ratio: f32,
    /// True while dragging the Markdown Split view divider.
    md_split_dragging: bool,
    /// Currently open Markdown toolbar dropdown (`Some(0)` = font, `Some(1)` = heading).
    pub md_dropdown: Option<u8>,
    /// Dropdown currently being rendered (stays `Some` while fading out).
    pub md_dropdown_display: Option<u8>,
    /// Open/close fade progress in `0.0..=1.0` (matches `ink_popup_progress`).
    pub md_dropdown_progress: f32,
    md_dropdown_animating: bool,
    /// Toolbar button ID currently hovered for delayed tooltip display.
    pub toolbar_tooltip_hover: Option<&'static str>,
    /// Toolbar button ID whose tooltip is logically open (target opacity 1.0).
    pub toolbar_tooltip_visible: Option<&'static str>,
    /// Toolbar button ID currently rendered (stays `Some` while fading out).
    pub toolbar_tooltip_display: Option<&'static str>,
    /// Tooltip fade-in / fade-out opacity in `0.0..=1.0`.
    pub toolbar_tooltip_progress: f32,
    toolbar_tooltip_animating: bool,
    toolbar_tooltip_gen: u64,
    /// True once a tooltip has opened in the current bar scrub, allowing
    /// sibling buttons to show their tooltips immediately without delay.
    toolbar_tooltip_warm: bool,
    /// Button ID suppressed after clicking until the cursor leaves and re-enters it.
    toolbar_tooltip_suppressed: Option<&'static str>,
    toolbar_tooltip_cool_gen: u64,
    /// Cached printable-ASCII glyph widths per font family for O(N) zero-shaping
    /// line wrapping while resizing the sidebar or split divider on large wrapped files.
    ascii_char_widths: HashMap<&'static str, ([f32; 128], f32)>,
    pub active_menu: Option<usize>,
    pub menu_animation: f32,
    pub icon_animation: f32,
    pub hovered_entry: Option<usize>,
    fades: HashMap<String, f32>,
    fade_pending: HashMap<String, f32>,
    fade_tween_active: HashSet<String>,
    cursor_trail: Vec<(Point<gpui::Pixels>, Instant)>,
}

/// What `save_step` decided, so the app can run dialogs borrow-free.
#[derive(Clone)]
pub enum SaveStep {
    Nothing,
    WriteActive,
    AskDialog(String),
}

impl RootView {
    pub fn new(cx: &mut Context<Self>, store: Store, ephemeral_session: bool) -> Self {
        // Restore tabs: a tab with a path reopens its file (content
        // preloaded), a tab without one is an empty placeholder.
        // Pop-out `--new-window` instances start with a clean tab list so they
        // only open the requested file(s) without disturbing the main workspace.
        let mut tabs: Vec<Tab> = Vec::new();
        let mut next_tab_id = 0;
        let mut preloaded: HashMap<usize, String> = HashMap::new();
        let mut saved_hashes: HashMap<usize, (usize, u64)> = HashMap::new();
        let mut dirty_restored: HashSet<usize> = HashSet::new();
        let stored_tabs = if ephemeral_session {
            Vec::new()
        } else {
            store.tabs()
        };
        for record in stored_tabs {
            if let Some(path) = record.path.as_ref() {
                let title = std::path::Path::new(path)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.to_string());
                let dirty_key = format!("dirty:{}", path);
                let buffer_key = format!("buffer:{}", path);
                let disk_content = match viewer_kind(Some(path)) {
                    ViewerKind::Text | ViewerKind::Csv | ViewerKind::Svg => {
                        std::fs::read_to_string(path).unwrap_or_default()
                    }
                    _ => String::new(),
                };
                let disk_fp = crate::editor::fingerprint_str(&disk_content);
                saved_hashes.insert(next_tab_id, disk_fp);
                let content = if store.get(&dirty_key).as_deref() == Some("1") {
                    let restored = store.get(&buffer_key).unwrap_or_default();
                    if crate::editor::fingerprint_str(&restored) != disk_fp {
                        dirty_restored.insert(next_tab_id);
                    }
                    restored
                } else {
                    disk_content
                };
                preloaded.insert(next_tab_id, content);
                tabs.push(Tab {
                    id: next_tab_id,
                    title,
                    path: Some(path.clone()),
                    pinned: record.pinned,
                });
            } else {
                tabs.push(Tab {
                    id: next_tab_id,
                    title: record.title,
                    path: None,
                    pinned: record.pinned,
                });
            }
            next_tab_id += 1;
        }
        if tabs.is_empty() {
            tabs.push(Tab { id: 0, title: "Welcome".into(), path: None, pinned: false });
            next_tab_id = 1;
        }
        let active_tab = store
            .get("tabs.active")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(tabs.len() - 1)
            .min(tabs.len() - 1);

        let width = |key: &str, fallback: f32| {
            store.get(key).and_then(|v| v.parse::<f32>().ok()).unwrap_or(fallback)
        };
        let visible = |key: &str| store.get(key).and_then(|v| PanelKind::from_key(&v));
        let visible_left = visible("panels.left.visible");
        let visible_right = visible("panels.right.visible");

        let recent_files: Vec<String> = store
            .get("recents")
            .map(|v| v.split('\n').filter(|s| !s.is_empty()).map(str::to_string).collect())
            .unwrap_or_default();
        let bookmarked_tabs: Vec<String> = store
            .get("bookmarks")
            .map(|v| v.split('\n').filter(|s| !s.is_empty()).map(str::to_string).collect())
            .unwrap_or_default();
        let wrap_text_files = store.get("editor.wrap_text_files").map(|v| v == "true").unwrap_or(true);
        let wrap_code_files = store.get("editor.wrap_code_files").map(|v| v == "true").unwrap_or(false);
        let line_numbers = store.get("editor.line_numbers").map(|v| v == "true").unwrap_or(true);
        let syntax_highlighting = store.get("editor.syntax_highlighting").map(|v| v == "true").unwrap_or(true);
        let windows_open_with = store.get("windows.open_with").as_deref() != Some("disabled");
        let ui_scale = store
            .get("ui.scale")
            .and_then(|v| v.parse::<f32>().ok())
            .unwrap_or(1.0)
            .clamp(0.75, 1.50);
        let pdf_color_preset = store
            .get("pdf.color_preset")
            .map(|v| PdfColorPreset::from_str(&v))
            .unwrap_or(PdfColorPreset::Default);
        let md_font = store
            .get("markdown.font")
            .as_deref()
            .map(MarkdownFont::from_str)
            .unwrap_or(MarkdownFont::Sans);
        let project_root = store
            .get("project.root")
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_dir());
        let mut project_expanded = HashSet::new();
        if let Some(root_path) = &project_root {
            project_expanded.insert(root_path.clone());
        }
        let color_palettes = store
            .get("color_palettes")
            .map(|raw| parse_color_palettes(&raw))
            .unwrap_or_default();

        let mut view = Self {
            tabs,
            active_tab,
            next_tab_id,
            visible_left,
            visible_right,
            tab_sidebar_panels: HashMap::new(),
            left_width: width("panels.left.width", DOCK_DEFAULT_WIDTH),
            left_sidebar_progress: if visible_left.is_some() { 1.0 } else { 0.0 },
            left_sidebar_target: if visible_left.is_some() { 1.0 } else { 0.0 },
            left_sidebar_animating: false,
            sidebar_toggle_pos: 0.0,
            sidebar_toggle_target: 0.0,
            sidebar_toggle_animating: false,
            right_width: width("panels.right.width", DOCK_DEFAULT_WIDTH),
            drag: None,
            recent_files,
            bookmarked_tabs,
            hovered_bookmark_row: None,
            hovered_bookmark_btn: None,
            project_root,
            project_expanded,
            cached_project_entries: Rc::new(Vec::new()),
            hovered_tab: None,
            tab_scroll_offset: 0.0,
            tab_scroll_drag: None,
            tab_reorder: None,
            tab_slide_offsets: HashMap::new(),
            tab_widths: Rc::new(std::cell::RefCell::new(HashMap::new())),
            tab_viewport_width: Rc::new(std::cell::Cell::new(0.0)),
            pending_startup_tab_center: true,
            tab_slide_animating: false,
            hovered_close_tab: None,
            hovered_pin_tab: None,
            tab_context_menu: None,
            tab_context_menu_progress: 0.0,
            store,
            ephemeral_session,
            image_assets: HashMap::new(),
            image_adjustments: HashMap::new(),
            image_proxies: HashMap::new(),
            image_proxy_loading: HashSet::new(),
            image_adjusted_previews: HashMap::new(),
            image_evicted_previews: Vec::new(),
            image_raw_render_in_flight: HashSet::new(),
            image_raw_render_dirty: HashSet::new(),
            raw_slider_drag: None,
            raw_slider_editing: None,
            raw_slider_bounds: Rc::new(std::cell::RefCell::new(HashMap::new())),
            color_palettes,
            eyedropper_hover: None,
            eyedropper_picked: None,
            palette_hovered_swatch: None,
            palette_delete_hover: None,
            palette_renaming: None,
            palette_copied_badge: None,
            image_loading: HashSet::new(),
            image_load_errors: HashSet::new(),
            pdf_docs: HashMap::new(),
            pdf_loading: HashSet::new(),
            pdf_load_errors: HashSet::new(),
            pdf_selection: None,
            pdf_page_bounds: Rc::new(std::cell::RefCell::new(HashMap::new())),
            typst_selection: None,
            typst_page_bounds: Rc::new(std::cell::RefCell::new(HashMap::new())),
            typst_compiled_doc: None,
            typst_compiled_tab: None,
            typst_pending_key: 0,
            typst_debounce_task: None,
            typst_error_copied: false,
            typst_error_copy_gen: 0,
            history: crate::history::HistoryStore::open_default(),
            history_preview: None,
            history_renaming: None,
            history_card_stats_cache: HashMap::new(),
            history_card_stats_pending: HashSet::new(),
            md_preview_sel: None,
            pdf_page_reorder: None,
            pdf_thumb_slide_offsets: HashMap::new(),
            pdf_thumb_heights: Rc::new(std::cell::RefCell::new(HashMap::new())),
            pdf_thumb_slide_animating: false,
            pdf_page_clipboard: None,
            pdf_page_context_menu: None,
            pdf_page_context_menu_progress: 0.0,
            pdf_color_preset,
            pdf_color_popup_open: false,
            pdf_color_popup_progress: 0.0,
            pdf_color_popup_animating: false,
            search_open: false,
            search_progress: 0.0,
            search_animating: false,
            search_query: String::new(),
            search_replace: String::new(),
            search_replace_open: false,
            search_focused: None,
            search_case_sensitive: false,
            search_whole_word: false,
            search_regex: false,
            search_in_selection: false,
            search_selection_range: None,
            search_text_matches: Vec::new(),
            search_pdf_matches: Vec::new(),
            search_current: 0,
            search_regex_error: false,
            ui_scale,
            global_searches: HashMap::new(),
            image_zoom: 1.0,
            image_zoom_target: 1.0,
            image_pan: (0.0, 0.0),
            image_pan_target: (0.0, 0.0),
            image_zoom_tween_active: false,
            image_drag: None,
            image_right_down_pos: None,
            image_context_menu: None,
            image_context_menu_progress: 0.0,
            image_crop_rect: None,
            image_crop_drag: None,
            image_strokes: HashMap::new(),
            image_history: HashMap::new(),
            image_erased: Vec::new(),
            image_current_stroke: None,
            image_drawing: false,
            image_fit: 1.0,
            image_ink_path: String::new(),
            image_last_ink_notify: Instant::now(),
            image_ink_revision: 0,
            image_ink_cache: Rc::new(RefCell::new(None)),
            status_message: None,
            ink_pen_color: INK_PALETTE[15],
            ink_pen_size: 4.0,
            ink_highlighter_color: INK_PALETTE[0],
            ink_highlighter_size: 20.0,
            ink_popup: None,
            ink_popup_display: None,
            ink_popup_progress: 0.0,
            ink_popup_animating: false,
            ink_slider_dragging: false,
            ink_handle: 4.0,
            ink_handle_target: 4.0,
            ink_handle_active: false,
            image_toolbar_tool: 0,
            image_shapes_dropdown_open: false,
            image_shapes_selected: 0,
            editors: HashMap::new(),
            dirty_tabs: HashSet::new(),
            saved_text_hash: saved_hashes,
            editor_version: 0,
            cached_wrap: None,
            cached_wrap_key: (usize::MAX, 0, 0),
            cached_split_wrap: None,
            cached_split_wrap_key: (usize::MAX, 0, 0, 0),
            cached_fence_lines: Rc::new(Vec::new()),
            cached_fence_key: (usize::MAX, 0),
            focus: cx.focus_handle(),
            caret_blink_epoch: Instant::now(),
            last_caret_visible: true,
            blink_started: false,
            scroll_offset: 0.0,
            scroll_drag: None,
            scroll_content_rows: 0,
            scrollbar_hovered: false,
            scroll_x: 0.0,
            scroll_x_drag: None,
            scroll_x_content_w: 0.0,
            scrollbar_x_hovered: false,
            cached_max_line_w: 0.0,
            cached_max_line_key: (usize::MAX, 0),
            mouse_select: false,
            mouse_multi_select: false,
            menu_open: false,
            settings_open: false,
            settings_progress: 0.0,
            settings_animating: false,
            close_confirm: None,
            settings_tab: 0,
            settings_shortcut_query: String::new(),
            settings_shortcut_search_focused: false,
            settings_scroll_handle: ScrollHandle::new(),
            settings_toggle_progress: HashMap::new(),
            settings_toggle_animating: false,
            wrap_text_files,
            wrap_code_files,
            line_numbers,
            syntax_highlighting,
            windows_open_with,
            markdown_mode: MarkdownViewMode::Plain,
            md_font,
            svg_split_view: true,
            typst_split_view: true,
            svg_preview_cache: None,
            md_split_ratio: 0.5,
            md_split_dragging: false,
            md_dropdown: None,
            md_dropdown_display: None,
            md_dropdown_progress: 0.0,
            md_dropdown_animating: false,
            toolbar_tooltip_hover: None,
            toolbar_tooltip_visible: None,
            toolbar_tooltip_display: None,
            toolbar_tooltip_progress: 0.0,
            toolbar_tooltip_animating: false,
            toolbar_tooltip_gen: 0,
            toolbar_tooltip_warm: false,
            toolbar_tooltip_suppressed: None,
            toolbar_tooltip_cool_gen: 0,
            ascii_char_widths: HashMap::new(),
            active_menu: None,
            menu_animation: 0.0,
            icon_animation: 0.0,
            hovered_entry: None,
            fades: HashMap::new(),
            fade_pending: HashMap::new(),
            fade_tween_active: HashSet::new(),
            cursor_trail: Vec::new(),
        };
        view.dirty_tabs = dirty_restored;
        view.rebuild_project_entries();
        view.sync_sidebar_for_active_tab();
        // Restore the ink colour and size settings.
        if let Some(v) = view.store.get("ink.pen.color").and_then(|v| v.parse::<u32>().ok()) {
            view.ink_pen_color = v;
        }
        if let Some(v) = view.store.get("ink.pen.size").and_then(|v| v.parse::<f32>().ok()) {
            view.ink_pen_size = v;
        }
        if let Some(v) = view
            .store
            .get("ink.highlighter.color")
            .and_then(|v| v.parse::<u32>().ok())
        {
            view.ink_highlighter_color = v;
        }
        if let Some(v) = view
            .store
            .get("ink.highlighter.size")
            .and_then(|v| v.parse::<f32>().ok())
        {
            view.ink_highlighter_size = v;
        }
        // Preload reopened files into their buffers and auto-record any
        // external edits made while Peeklet was closed.
        for (id, content) in preloaded {
            if let Some(path) = view
                .tabs
                .iter()
                .find(|t| t.id == id)
                .and_then(|t| t.path.as_deref())
            {
                if viewer_kind(Some(path)) == ViewerKind::Text {
                    view.history.record_external_if_changed(path, &content);
                }
            }
            view.editors
                .entry(id)
                .or_insert_with(EditorState::new)
                .set_text(&content);
        }
        view
    }

    /// Which dock a panel opens in.
    fn dock_of(kind: PanelKind) -> DockSide {
        match kind {
            PanelKind::Files
            | PanelKind::Bookmarks
            | PanelKind::History
            | PanelKind::Info
            | PanelKind::PdfPages
            | PanelKind::CameraRaw
            | PanelKind::ColorPalette => DockSide::Left,
        }
    }

    pub(crate) fn active_file_info(&self) -> FileInfo {
        let Some(path) = self
            .tabs
            .get(self.active_tab)
            .and_then(|tab| tab.path.as_deref())
        else {
            return FileInfo::empty();
        };
        let path_obj = std::path::Path::new(path);
        let name = path_obj
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string());
        let Ok(metadata) = std::fs::metadata(path_obj) else {
            return FileInfo { name, ..FileInfo::empty() };
        };
        let size = format_file_size(metadata.len());
        let modified = metadata
            .modified()
            .ok()
            .map(|time| {
                let date = chrono::DateTime::<chrono::Local>::from(time);
                let month = date.format("%B");
                let clock = date.format("%I:%M %p").to_string();
                format!(
                    "{} {}, {} Â· {}",
                    month,
                    date.day(),
                    date.year(),
                    clock.trim_start_matches('0')
                )
            })
            .unwrap_or_else(|| "—".into());
        let (dimensions, dpi) = if viewer_kind(Some(path)) == ViewerKind::Image {
            image::ImageReader::open(path)
                .ok()
                .and_then(|reader| reader.with_guessed_format().ok())
                .and_then(|reader| reader.into_decoder().ok())
                .map(|decoder| {
                    let (width, height) = decoder.dimensions();
                    (Some(format!("{width} × {height} px")), Some("—".into()))
                })
                .unwrap_or((None, None))
        } else {
            (None, None)
        };
        FileInfo { name, size, dimensions, dpi, modified }
    }

    fn save_layout(&self) {
        self.store.set("recents", &self.recent_files.join("\n"));
        self.store.set("bookmarks", &self.bookmarked_tabs.join("\n"));
        if self.ephemeral_session {
            return;
        }
        let opt = |v: Option<PanelKind>| v.map(|k| k.key()).unwrap_or("");
        self.store.set("panels.left.visible", opt(self.visible_left));
        self.store.set("panels.right.visible", opt(self.visible_right));
        self.store.set("panels.left.width", &self.left_width.to_string());
        self.store.set("panels.right.width", &self.right_width.to_string());
        let records: Vec<TabRecord> = self
            .tabs
            .iter()
            .filter(|t| !t.is_global_search())
            .map(|t| TabRecord {
                title: t.title.clone(),
                path: t.path.clone(),
                pinned: t.pinned,
            })
            .collect();
        let saved_active = self
            .tabs
            .iter()
            .take(self.active_tab + 1)
            .filter(|t| !t.is_global_search())
            .count()
            .saturating_sub(1)
            .min(records.len().saturating_sub(1));
        self.store.set("tabs.active", &saved_active.to_string());
        self.store.set_tabs(&records);
    }

    // ----- tabs -----

    /// Semantic default sidebar panel for the active tab when the user hasn't
    /// explicitly chosen a panel for this tab yet:
    /// - PDF -> Pages
    /// - Markdown / plain text / Typst documents -> Version History
    /// - Code, images, and other media -> Explorer
    fn default_sidebar_panel_for_active_tab(&self) -> PanelKind {
        let Some(path) = self
            .tabs
            .get(self.active_tab)
            .and_then(|t| t.path.as_deref())
        else {
            return PanelKind::Files;
        };
        match viewer_kind(Some(path)) {
            ViewerKind::Pdf => PanelKind::PdfPages,
            ViewerKind::Image => PanelKind::CameraRaw,
            ViewerKind::Text => {
                if is_code_path(path) {
                    PanelKind::Files
                } else {
                    PanelKind::History
                }
            }
            _ => PanelKind::Files,
        }
    }

    fn sync_sidebar_for_active_tab(&mut self) {
        self.history_preview = None;
        self.history_renaming = None;
        self.raw_slider_editing = None;
        if self.visible_left.is_none() {
            return;
        }
        let is_pdf = self.active_is_pdf();
        let is_image = self.active_is_image();
        let remembered = self
            .tabs
            .get(self.active_tab)
            .and_then(|tab| self.tab_sidebar_panels.get(&tab.id).copied());
        let mut target = remembered.unwrap_or_else(|| self.default_sidebar_panel_for_active_tab());
        if (target == PanelKind::PdfPages && !is_pdf)
            || (target == PanelKind::CameraRaw && !is_image)
            || (target == PanelKind::ColorPalette && !is_image && self.color_palettes.is_empty())
        {
            target = self.default_sidebar_panel_for_active_tab();
        }
        self.visible_left = Some(target);
        self.clear_bookmark_hover();
        let idx = self.sidebar_panel_index(Some(target));
        self.sidebar_toggle_pos = idx;
        self.sidebar_toggle_target = idx;
    }

    pub fn activate_tab(&mut self, id: usize, cx: &mut Context<Self>) {
        if let Some(i) = self.tabs.iter().position(|t| t.id == id) {
            self.active_tab = i;
            self.image_zoom = 1.0;
            self.image_zoom_target = 1.0;
            self.image_pan = (0.0, 0.0);
            self.image_pan_target = (0.0, 0.0);
            self.image_drag = None;
            self.image_context_menu = None;
            self.tab_context_menu = None;
            self.set_pdf_color_popup(false, cx);
            self.image_crop_rect = None;
            self.image_crop_drag = None;
            if self.image_toolbar_tool == 5 {
                self.image_toolbar_tool = 0;
            }
            self.sync_sidebar_for_active_tab();
            if self.search_open {
                self.recompute_search_matches(false, None);
            }
            self.save_layout();
            cx.notify();
        }
    }

    pub fn close_tab(&mut self, id: usize, cx: &mut Context<Self>) {
        if self.dirty_tabs.contains(&id) {
            self.close_confirm = Some(id);
            cx.notify();
            return;
        }
        self.close_tab_force(id, cx);
    }

    fn close_tab_force(&mut self, id: usize, cx: &mut Context<Self>) {
        // Persist unsaved buffer before discarding, so reopen can restore.
        let closed_path = self
            .tabs
            .iter()
            .find(|t| t.id == id)
            .and_then(|t| t.path.clone());
        if let Some(path) = closed_path.as_deref() {
            if viewer_kind(Some(path)) == ViewerKind::Image {
                // Image annotations cannot be restored later, so closing the
                // tab throws them away instead of persisting a stale buffer.
                self.image_strokes.remove(path);
                self.image_history.remove(path);
                self.store.set(&format!("dirty:{}", path), "0");
            } else if viewer_kind(Some(path)) == ViewerKind::Pdf {
                if self.dirty_tabs.contains(&id) {
                    if let Some(doc) = self.pdf_docs.get(path) {
                        let encoded = doc
                            .page_order
                            .iter()
                            .map(|n| n.to_string())
                            .collect::<Vec<_>>()
                            .join(",");
                        self.store.set(&format!("pdf_order:{}", path), &encoded);
                        self.store.set(&format!("dirty:{}", path), "1");
                    }
                } else {
                    self.store.set(&format!("pdf_order:{}", path), "");
                    self.store.set(&format!("dirty:{}", path), "0");
                }
            } else if self.dirty_tabs.contains(&id) {
                if let Some(ed) = self.editors.get(&id) {
                    self.store.set(&format!("buffer:{}", path), &ed.text_string());
                    self.store.set(&format!("dirty:{}", path), "1");
                }
            } else {
                self.store.set(&format!("dirty:{}", path), "0");
            }
        }
        self.dirty_tabs.remove(&id);
        self.saved_text_hash.remove(&id);
        self.editors.remove(&id);
        self.global_searches.remove(&id);
        self.tab_sidebar_panels.remove(&id);
        if let Some(i) = self.tabs.iter().position(|t| t.id == id) {
            self.tabs.remove(i);
            if self.tabs.is_empty() {
                self.tabs.push(Tab {
                    id: self.next_tab_id,
                    title: "Welcome".into(),
                    path: None,
                    pinned: false,
                });
                self.next_tab_id += 1;
                self.active_tab = 0;
            } else if i < self.active_tab {
                // Keep the user on the exact same active tab as it shifts left.
                self.active_tab -= 1;
            } else if i == self.active_tab {
                // Closing the active tab selects the tab to its right (now at `i`),
                // or the new last tab if the rightmost tab was closed.
                self.active_tab = i.min(self.tabs.len() - 1);
            }
            self.sync_sidebar_for_active_tab();
            if self.search_open {
                self.recompute_search_matches(false, None);
            }
            self.save_layout();
            cx.notify();
        }
    }

    pub fn close_active_tab(&mut self, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.get(self.active_tab) {
            let id = tab.id;
            self.close_tab(id, cx);
        }
    }

    /// Close every tab except `keep_id` (making `keep_id` the active tab).
    pub fn close_other_tabs(&mut self, keep_id: usize, cx: &mut Context<Self>) {
        let other_ids: Vec<usize> = self
            .tabs
            .iter()
            .filter(|t| t.id != keep_id)
            .map(|t| t.id)
            .collect();
        for id in other_ids {
            self.close_tab_force(id, cx);
        }
        if let Some(idx) = self.tabs.iter().position(|t| t.id == keep_id) {
            self.active_tab = idx;
            self.sync_sidebar_for_active_tab();
            if self.search_open {
                self.recompute_search_matches(false, None);
            }
            self.save_layout();
            cx.notify();
        }
    }

    /// Toggle whether tab `id` is pinned. Pinned tabs stay grouped at the start
    /// of the tab bar; unpinning moves the tab to the start of the unpinned group.
    pub fn toggle_pin_tab(&mut self, id: usize, cx: &mut Context<Self>) {
        let Some(idx) = self.tabs.iter().position(|t| t.id == id) else {
            return;
        };
        let active_id = self.tabs.get(self.active_tab).map(|t| t.id);
        let mut tab = self.tabs.remove(idx);
        tab.pinned = !tab.pinned;
        let pinned_count = self.tabs.iter().filter(|t| t.pinned).count();
        // When pinning, place at the end of the pinned group (index 0 if first pinned);
        // when unpinning, place right after the remaining pinned tabs.
        let target_idx = pinned_count;
        self.tabs.insert(target_idx, tab);
        if let Some(aid) = active_id {
            if let Some(new_active) = self.tabs.iter().position(|t| t.id == aid) {
                self.active_tab = new_active;
            }
        }
        if self.hovered_pin_tab == Some(id) {
            self.hovered_pin_tab = None;
        }
        self.save_layout();
        cx.notify();
    }

    pub fn is_path_bookmarked(&self, path: &str) -> bool {
        self.bookmarked_tabs.iter().any(|p| {
            if cfg!(target_os = "windows") {
                p.eq_ignore_ascii_case(path)
            } else {
                p == path
            }
        })
    }

    pub(crate) fn bookmarked_paths(&self) -> Vec<String> {
        self.bookmarked_tabs.clone()
    }

    pub fn remove_bookmark_path(&mut self, path: &str, cx: &mut Context<Self>) {
        self.bookmarked_tabs.retain(|p| {
            if cfg!(target_os = "windows") {
                !p.eq_ignore_ascii_case(path)
            } else {
                p != path
            }
        });
        self.clear_bookmark_hover();
        self.save_layout();
        cx.notify();
    }

    /// Add or remove the tab's backing file path from `bookmarked_tabs`.
    pub fn toggle_bookmark_tab(&mut self, id: usize, cx: &mut Context<Self>) {
        let Some(path) = self
            .tabs
            .iter()
            .find(|t| t.id == id)
            .and_then(|t| t.path.clone())
        else {
            return;
        };
        if self.is_path_bookmarked(&path) {
            self.bookmarked_tabs.retain(|p| {
                if cfg!(target_os = "windows") {
                    !p.eq_ignore_ascii_case(&path)
                } else {
                    p != &path
                }
            });
        } else {
            self.bookmarked_tabs.push(path);
        }
        self.save_layout();
        cx.notify();
    }

    pub fn open_tab_context_menu(
        &mut self,
        tab_id: usize,
        x: f32,
        y: f32,
        cx: &mut Context<Self>,
    ) {
        self.image_context_menu = None;
        self.clear_fades_with_prefix("ctx-item-");
        self.tab_context_menu = Some((tab_id, x, y));
        self.tab_context_menu_progress = 0.0;
        cx.notify();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(12))
                    .await;
                let mut done = false;
                let alive = this
                    .update(cx, |root, cx| {
                        if root.tab_context_menu.is_none() {
                            done = true;
                            return;
                        }
                        let delta = 1.0 - root.tab_context_menu_progress;
                        if delta.abs() < 0.01 {
                            root.tab_context_menu_progress = 1.0;
                            done = true;
                        } else {
                            root.tab_context_menu_progress += delta * 0.34;
                        }
                        cx.notify();
                    })
                    .is_ok();
                if !alive || done {
                    break;
                }
            }
        })
        .detach();
    }

    pub fn close_tab_context_menu(&mut self, cx: &mut Context<Self>) {
        if self.tab_context_menu.is_some() {
            self.tab_context_menu = None;
            self.clear_fades_with_prefix("ctx-item-");
            cx.notify();
        }
    }

    /// Launch a fresh Peeklet process containing only the file from tab `id`.
    pub fn open_tab_in_new_window(&self, id: usize) {
        let Some(path) = self
            .tabs
            .iter()
            .find(|t| t.id == id)
            .and_then(|t| t.path.as_deref())
        else {
            return;
        };
        if let Ok(exe) = std::env::current_exe() {
            let _ = std::process::Command::new(exe)
                .arg("--new-window")
                .arg(path)
                .spawn();
        }
    }

    fn render_tab_context_menu(
        &self,
        root: WeakEntity<RootView>,
        window: &Window,
        cx: &App,
    ) -> Option<gpui::AnyElement> {
        let (tab_id, raw_x, raw_y) = self.tab_context_menu?;
        let tab = self.tabs.iter().find(|t| t.id == tab_id)?;
        let is_pinned = tab.pinned;
        let has_others = self.tabs.len() > 1;
        let tab_path = tab.path.as_deref();
        let is_bookmarked = tab_path.is_some_and(|p| self.is_path_bookmarked(p));
        let t = *crate::theme::active(cx);

        let root_menu = root.clone();
        let root_close = root.clone();
        let root_others = root.clone();
        let root_pin = root.clone();
        let root_bookmark = root.clone();
        let root_new_win = root.clone();
        let root_dismiss = root;

        use super::context_menu::{ContextMenuEntry, ContextMenuItem};
        let entries = vec![
            ContextMenuEntry::Item(ContextMenuItem {
                id: "tab-ctx-close",
                label: "Close",
                disabled: false,
                hover_fade: self.fade("ctx-item-tab-ctx-close"),
                on_click: Box::new(move |_, cx| {
                    let _ = root_close.update(cx, |root, cx| {
                        root.close_tab_context_menu(cx);
                        root.close_tab(tab_id, cx);
                    });
                }),
            }),
            ContextMenuEntry::Item(ContextMenuItem {
                id: "tab-ctx-close-others",
                label: "Close Others",
                disabled: !has_others,
                hover_fade: self.fade("ctx-item-tab-ctx-close-others"),
                on_click: Box::new(move |_, cx| {
                    let _ = root_others.update(cx, |root, cx| {
                        root.close_tab_context_menu(cx);
                        root.close_other_tabs(tab_id, cx);
                    });
                }),
            }),
            ContextMenuEntry::Separator,
            ContextMenuEntry::Item(ContextMenuItem {
                id: "tab-ctx-pin",
                label: if is_pinned { "Unpin Tab" } else { "Pin Tab" },
                disabled: false,
                hover_fade: self.fade("ctx-item-tab-ctx-pin"),
                on_click: Box::new(move |_, cx| {
                    let _ = root_pin.update(cx, |root, cx| {
                        root.close_tab_context_menu(cx);
                        root.toggle_pin_tab(tab_id, cx);
                    });
                }),
            }),
            ContextMenuEntry::Item(ContextMenuItem {
                id: "tab-ctx-bookmark",
                label: if is_bookmarked {
                    "Remove Bookmark"
                } else {
                    "Bookmark Tab"
                },
                disabled: tab_path.is_none(),
                hover_fade: self.fade("ctx-item-tab-ctx-bookmark"),
                on_click: Box::new(move |_, cx| {
                    let _ = root_bookmark.update(cx, |root, cx| {
                        root.close_tab_context_menu(cx);
                        root.toggle_bookmark_tab(tab_id, cx);
                    });
                }),
            }),
            ContextMenuEntry::Item(ContextMenuItem {
                id: "tab-ctx-new-window",
                label: "Open Tab in New Window",
                disabled: tab_path.is_none(),
                hover_fade: self.fade("ctx-item-tab-ctx-new-window"),
                on_click: Box::new(move |_, cx| {
                    let _ = root_new_win.update(cx, |root, cx| {
                        root.close_tab_context_menu(cx);
                        root.open_tab_in_new_window(tab_id);
                    });
                }),
            }),
        ];

        Some(super::context_menu::render_context_menu(
            root_menu,
            raw_x,
            raw_y,
            188.0,
            self.tab_context_menu_progress,
            entries,
            move |_, cx| {
                let _ = root_dismiss.update(cx, |root, cx| {
                    root.close_tab_context_menu(cx);
                });
            },
            window,
            &t,
        ))
    }

    pub fn open_welcome(&mut self, cx: &mut Context<Self>) {
        if let Some(i) = self.tabs.iter().position(|t| t.title == "Welcome") {
            self.active_tab = i;
        } else {
            let id = self.next_tab_id;
            self.next_tab_id += 1;
            self.tabs.push(Tab { id, title: "Welcome".into(), path: None, pinned: false });
            self.active_tab = self.tabs.len() - 1;
        }
        self.save_layout();
        cx.notify();
    }

    // ----- preview geometry -----

    pub fn left_occupancy(&self) -> f32 {
        if self.visible_left.is_some() {
            self.left_width * self.left_sidebar_progress
        } else {
            0.0
        }
    }

    pub fn right_occupancy(&self) -> f32 {
        if self.visible_right.is_some() {
            self.right_width
        } else {
            0.0
        }
    }

    pub(super) fn dock_occupancy(&self) -> (f32, f32) {
        let left = if self.visible_left.is_some() {
            self.left_width * self.left_sidebar_progress
        } else {
            0.0
        };
        let right = if self.visible_right.is_some() {
            self.right_width
        } else {
            0.0
        };
        (left, right)
    }

    fn geometry(&self, window: &mut Window) -> PreviewGeometry {
        let view_w = window.viewport_size().width.as_f32();
        let (left_occ, right_occ) = self.dock_occupancy();
        let active_path = self.tabs.get(self.active_tab).and_then(|t| t.path.clone());
        let is_code = active_path.as_deref().map(is_code_path).unwrap_or(false);
        let is_markdown = active_path
            .as_deref()
            .map(markdown::is_markdown_path)
            .unwrap_or(false);
        let is_svg = active_path
            .as_deref()
            .map(svg_view::is_svg_path)
            .unwrap_or(false);
        let is_typst = active_path
            .as_deref()
            .map(typst_view::is_typst_path)
            .unwrap_or(false);
        let wrap = if is_code { self.wrap_code_files } else { self.wrap_text_files };
        let gutter = if is_code && self.line_numbers {
            LINE_NUMBER_GUTTER_WIDTH * self.ui_scale
        } else {
            0.0
        };
        let is_split = (is_markdown && self.markdown_mode == MarkdownViewMode::Split)
            || (is_svg && self.svg_split_view)
            || (is_typst && self.typst_split_view);
        let effective_right_occ = if is_split {
            let full_col = (view_w - left_occ - right_occ).max(0.0);
            right_occ + full_col * (1.0 - self.md_split_ratio)
        } else {
            right_occ
        };
        preview_geometry(view_w, left_occ, effective_right_occ, wrap, gutter)
    }

    // ----- undo / redo (active tab's buffer) -----

    pub(super) fn active_editor_mut(&mut self) -> Option<&mut EditorState> {
        let tab = self.tabs.get(self.active_tab)?;
        if tab.is_special() {
            return None;
        }
        Some(self.editors.entry(tab.id).or_insert_with(EditorState::new))
    }

    /// Reset the caret blink phase so it stays visible for a full 530ms half-
    /// period after any click, cursor move, or edit instead of flashing off.
    pub(crate) fn reset_caret_blink(&mut self) {
        self.caret_blink_epoch = Instant::now();
        self.last_caret_visible = true;
    }

    pub fn set_ui_scale(&mut self, scale: f32, cx: &mut Context<Self>) {
        // Snap to clean 5% steps within 75%..=150%.
        let snapped = ((scale * 20.0).round() / 20.0).clamp(0.75, 1.50);
        if (snapped - self.ui_scale).abs() < 0.001 {
            return;
        }
        self.ui_scale = snapped;
        self.store.set("ui.scale", &format!("{snapped:.2}"));
        self.ascii_char_widths.clear();
        self.cached_wrap = None;
        self.cached_wrap_key = (usize::MAX, 0, 0);
        self.cached_split_wrap = None;
        self.cached_split_wrap_key = (usize::MAX, 0, 0, 0);
        cx.notify();
    }

    /// Crisp on/off caret visibility derived from `caret_blink_epoch`.
    pub(crate) fn caret_visible(&self) -> bool {
        const HALF_PERIOD_MS: u128 = 530;
        (self.caret_blink_epoch.elapsed().as_millis() / HALF_PERIOD_MS) % 2 == 0
    }

    /// Switch the active image-toolbar tool via keyboard shortcut (`1`–`6`).
    fn select_image_tool(&mut self, index: usize, cx: &mut Context<Self>) {
        self.set_toolbar_tooltip_hover(None, cx);
        if index != 6 {
            self.eyedropper_hover = None;
            self.eyedropper_picked = None;
        }
        if index == 5 {
            if self.image_toolbar_tool == 5 {
                self.cancel_image_crop(cx);
            } else {
                self.begin_image_crop(cx);
            }
        } else {
            if self.image_toolbar_tool == 5 {
                self.cancel_image_crop(cx);
            }
            self.image_toolbar_tool = index;
            self.set_ink_popup(None, cx);
            if index == 6 {
                if let Some(path) = self
                    .tabs
                    .get(self.active_tab)
                    .and_then(|t| t.path.clone())
                {
                    self.ensure_image_proxy(&path, cx);
                }
            }
        }
        self.image_shapes_dropdown_open = false;
        cx.notify();
    }

    pub(crate) fn sample_image_pixel(&self, path: &str, u: f32, v: f32) -> Option<[u8; 3]> {
        if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
            return None;
        }
        let proxy = self.image_proxies.get(path)?;
        if proxy.width == 0 || proxy.height == 0 {
            return None;
        }
        let px_x = ((u * proxy.width as f32).floor() as u32).min(proxy.width - 1);
        let px_y = ((v * proxy.height as f32).floor() as u32).min(proxy.height - 1);
        let idx = ((px_y * proxy.width + px_x) as usize) * 4;
        if idx + 3 >= proxy.rgba.len() {
            return None;
        }
        let mut rgba = [
            proxy.rgba[idx],
            proxy.rgba[idx + 1],
            proxy.rgba[idx + 2],
            proxy.rgba[idx + 3],
        ];
        if let Some(adj) = self.image_adjustments.get(path) {
            if *adj != super::media_io::ImageAdjustments::default() {
                let mut single = rgba.to_vec();
                super::media_io::apply_image_adjustments(&mut single, 1, 1, adj, false);
                rgba = [single[0], single[1], single[2], single[3]];
            }
        }
        Some([rgba[0], rgba[1], rgba[2]])
    }

    pub(crate) fn pick_eyedropper_color(&mut self, rgb: [u8; 3], cx: &mut Context<Self>) {
        self.eyedropper_picked = Some(rgb);
        let hex = super::color_names::format_hex(rgb);
        let name = super::color_names::nearest_color_name(rgb);
        cx.write_to_clipboard(ClipboardItem::new_string(hex.clone()));
        self.set_status_message(format!("Picked {name} ({hex}) — click a swatch slot to save"));
        cx.notify();
    }

    pub(crate) fn save_color_palettes(&self) {
        self.store
            .set("color_palettes", &serialize_color_palettes(&self.color_palettes));
    }

    pub(crate) fn stamp_palette_swatch(
        &mut self,
        path: &str,
        slot_idx: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(rgb) = self.eyedropper_picked else {
            return;
        };
        let min_len = (slot_idx + 1).max(6);
        if let Some(pos) = self.color_palettes.iter().position(|p| p.path == path) {
            let pal = &mut self.color_palettes[pos];
            if pal.swatches.len() < min_len {
                pal.swatches.resize(min_len, None);
            }
            pal.swatches[slot_idx] = Some(rgb);
        } else {
            let mut swatches = vec![None; min_len];
            swatches[slot_idx] = Some(rgb);
            self.color_palettes.insert(
                0,
                FileColorPalette {
                    file_name: file_name_of(path),
                    name: None,
                    path: path.to_string(),
                    swatches,
                },
            );
        }
        let hex = super::color_names::format_hex(rgb);
        let name = super::color_names::nearest_color_name(rgb);
        self.set_status_message(format!("Saved {name} ({hex}) to palette"));
        self.save_color_palettes();
        cx.notify();
    }

    pub(crate) fn add_palette_slot(&mut self, path: &str, cx: &mut Context<Self>) {
        if let Some(pos) = self.color_palettes.iter().position(|p| p.path == path) {
            let pal = &mut self.color_palettes[pos];
            if pal.swatches.len() < 6 {
                pal.swatches.resize(6, None);
            }
            pal.swatches.push(None);
        } else {
            self.color_palettes.insert(
                0,
                FileColorPalette {
                    file_name: file_name_of(path),
                    name: None,
                    path: path.to_string(),
                    swatches: vec![None; 7],
                },
            );
        }
        self.save_color_palettes();
        cx.notify();
    }

    pub(crate) fn remove_palette_swatch(
        &mut self,
        path: &str,
        slot_idx: usize,
        cx: &mut Context<Self>,
    ) {
        let is_active = self
            .tabs
            .get(self.active_tab)
            .and_then(|t| t.path.as_deref())
            == Some(path);
        if let Some(pos) = self.color_palettes.iter().position(|p| p.path == path) {
            let pal = &mut self.color_palettes[pos];
            if slot_idx < pal.swatches.len() {
                if pal.swatches[slot_idx].is_some() {
                    // Clear the filled swatch back to an empty container (preserving gaps).
                    pal.swatches[slot_idx] = None;
                } else if pal.swatches.len() > 6 {
                    // Remove an extra empty container when more than 6 exist.
                    pal.swatches.remove(slot_idx);
                }
            }
            if !is_active && !pal.has_any_filled() && pal.name.is_none() {
                self.color_palettes.remove(pos);
            }
            self.palette_hovered_swatch = None;
            self.palette_delete_hover = None;
            self.save_color_palettes();
            cx.notify();
        }
    }

    pub(crate) fn start_palette_rename(
        &mut self,
        path: String,
        current_name: String,
        cx: &mut Context<Self>,
    ) {
        self.palette_renaming = Some((path, current_name));
        self.reset_caret_blink();
        cx.notify();
    }

    pub(crate) fn commit_palette_rename(&mut self, cx: &mut Context<Self>) {
        let Some((path, draft)) = self.palette_renaming.take() else {
            return;
        };
        let trimmed = draft.trim().to_string();
        let next_name = if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        };
        if let Some(pal) = self.color_palettes.iter_mut().find(|p| p.path == path) {
            pal.name = next_name;
        } else if next_name.is_some() {
            self.color_palettes.insert(
                0,
                FileColorPalette {
                    file_name: file_name_of(&path),
                    name: next_name,
                    path,
                    swatches: Vec::new(),
                },
            );
        }
        self.save_color_palettes();
        cx.notify();
    }

    pub(crate) fn cancel_palette_rename(&mut self, cx: &mut Context<Self>) {
        self.palette_renaming = None;
        cx.notify();
    }

    pub(crate) fn copy_palette_swatch(
        &mut self,
        path: &str,
        slot_idx: usize,
        rgb: [u8; 3],
        fmt: &'static str,
        cx: &mut Context<Self>,
    ) {
        let value = match fmt {
            "OKLCH" => super::color_names::format_oklch(rgb),
            "RGB" => super::color_names::format_rgb(rgb),
            _ => super::color_names::format_hex(rgb),
        };
        cx.write_to_clipboard(ClipboardItem::new_string(value.clone()));
        self.set_status_message(format!("Copied {value}"));
        let key = (path.to_string(), slot_idx, fmt);
        self.palette_copied_badge = Some(key.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(900))
                .await;
            let _ = this.update(cx, |root, cx| {
                if root.palette_copied_badge.as_ref() == Some(&key) {
                    root.palette_copied_badge = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn handle_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let mods = &ev.keystroke.modifiers;
        // When the Settings modal is open, capture Escape and Shortcuts search input
        // so keystrokes never leak into the underlying document or viewer.
        if self.settings_open {
            let ctrl = (mods.control || mods.platform) && !mods.alt;
            match ev.keystroke.key.as_str() {
                "escape" => {
                    if self.settings_tab == 2 && self.settings_shortcut_search_focused {
                        if !self.settings_shortcut_query.is_empty() {
                            self.settings_shortcut_query.clear();
                        } else {
                            self.settings_shortcut_search_focused = false;
                        }
                        cx.notify();
                    } else {
                        self.set_settings_open(false, cx);
                    }
                    return;
                }
                "f" if ctrl && !mods.shift && self.settings_tab == 2 => {
                    self.settings_shortcut_search_focused = true;
                    self.reset_caret_blink();
                    cx.notify();
                    return;
                }
                _ if self.settings_tab == 2 && self.settings_shortcut_search_focused => {
                    match ev.keystroke.key.as_str() {
                        "backspace" => {
                            if ctrl {
                                self.settings_shortcut_query.clear();
                            } else {
                                self.settings_shortcut_query.pop();
                            }
                            self.reset_caret_blink();
                            cx.notify();
                        }
                        "v" if ctrl => {
                            if let Some(clip) = cx.read_from_clipboard().and_then(|c| c.text()) {
                                let clean = clip.replace(['\r', '\n'], " ");
                                self.settings_shortcut_query.push_str(&clean);
                                self.reset_caret_blink();
                                cx.notify();
                            }
                        }
                        "c" if ctrl => {
                            if !self.settings_shortcut_query.is_empty() {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    self.settings_shortcut_query.clone(),
                                ));
                            }
                        }
                        _ if !ctrl && !mods.alt => {
                            if let Some(ch) = &ev.keystroke.key_char {
                                if !ch.is_empty() && !ch.chars().all(|c| c.is_control()) {
                                    self.settings_shortcut_query.push_str(ch);
                                    self.reset_caret_blink();
                                    cx.notify();
                                }
                            }
                        }
                        _ => {}
                    }
                    return;
                }
                _ => return,
            }
        }
        // Tab cycling (`Ctrl Tab` / `Ctrl Shift Tab` / `Ctrl PageUp` / `Ctrl PageDown`)
        // works across all tab types (images, markdown, code, etc.).
        if (mods.control || mods.platform) && !mods.alt {
            match ev.keystroke.key.as_str() {
                "tab" => {
                    let dir = if mods.shift { -1 } else { 1 };
                    self.cycle_tab(dir, window, cx);
                    return;
                }
                "pagedown" if !mods.shift => {
                    self.cycle_tab(1, window, cx);
                    return;
                }
                "pageup" if !mods.shift => {
                    self.cycle_tab(-1, window, cx);
                    return;
                }
                "f" if !mods.shift => {
                    if self.active_is_global_search() {
                        if let Some(gs) = self.active_global_search_mut() {
                            gs.focused_field = Some(0);
                        }
                        self.reset_caret_blink();
                        cx.notify();
                    } else {
                        self.open_search(window, cx);
                    }
                    return;
                }
                "f" if mods.shift => {
                    self.open_global_search(window, cx);
                    return;
                }
                _ => {}
            }
        }
        // When the active tab is Global Search and its search/replace bar has
        // focus, route typing, navigation, and clipboard shortcuts to it.
        if self.active_is_global_search() {
            let focused_field = self.active_global_search().and_then(|gs| gs.focused_field);
            let ctrl = (mods.control || mods.platform) && !mods.alt;
            if mods.alt && ev.keystroke.key.as_str() == "enter" {
                self.global_search_open_current_match(window, cx);
                return;
            }
            if let Some(focused) = focused_field {
                let vh = Self::viewport_h(window);
                match ev.keystroke.key.as_str() {
                    "escape" => {
                        if let Some(gs) = self.active_global_search_mut() {
                            gs.focused_field = None;
                        }
                        cx.notify();
                        return;
                    }
                    "tab" => {
                        if let Some(gs) = self.active_global_search_mut() {
                            if gs.replace_open {
                                gs.focused_field = Some(if focused == 0 { 1 } else { 0 });
                                self.reset_caret_blink();
                                cx.notify();
                            }
                        }
                        return;
                    }
                    "enter" => {
                        if focused == 1 {
                            self.global_search_replace_current(window, cx);
                        } else if mods.shift {
                            self.global_search_prev(vh, cx);
                        } else {
                            self.global_search_next(vh, cx);
                        }
                        return;
                    }
                    "backspace" => {
                        if let Some(gs) = self.active_global_search_mut() {
                            let target = if focused == 1 {
                                &mut gs.replace
                            } else {
                                &mut gs.query
                            };
                            if ctrl {
                                target.clear();
                            } else {
                                target.pop();
                            }
                            if focused == 0 {
                                gs.excerpt_expansions.clear();
                            }
                        }
                        if focused == 0 {
                            self.recompute_global_search(Some(vh));
                        }
                        self.reset_caret_blink();
                        cx.notify();
                        return;
                    }
                    "v" if ctrl => {
                        if let Some(clip) = cx.read_from_clipboard().and_then(|c| c.text()) {
                            let clean = clip.replace(['\r', '\n'], " ");
                            if let Some(gs) = self.active_global_search_mut() {
                                if focused == 1 {
                                    gs.replace.push_str(&clean);
                                } else {
                                    gs.query.push_str(&clean);
                                    gs.excerpt_expansions.clear();
                                }
                            }
                            if focused == 0 {
                                self.recompute_global_search(Some(vh));
                            }
                            self.reset_caret_blink();
                            cx.notify();
                        }
                        return;
                    }
                    "c" if ctrl => {
                        if let Some(text) = self.active_global_search().map(|gs| {
                            if focused == 1 {
                                gs.replace.clone()
                            } else {
                                gs.query.clone()
                            }
                        }) {
                            if !text.is_empty() {
                                cx.write_to_clipboard(ClipboardItem::new_string(text));
                            }
                        }
                        return;
                    }
                    _ => {
                        if !ctrl && !mods.alt {
                            if let Some(ch) = &ev.keystroke.key_char {
                                if !ch.is_empty() && !ch.chars().all(|c| c.is_control()) {
                                    if let Some(gs) = self.active_global_search_mut() {
                                        if focused == 1 {
                                            gs.replace.push_str(ch);
                                        } else {
                                            gs.query.push_str(ch);
                                            gs.excerpt_expansions.clear();
                                        }
                                    }
                                    if focused == 0 {
                                        self.recompute_global_search(Some(vh));
                                    }
                                    self.reset_caret_blink();
                                    cx.notify();
                                    return;
                                }
                            }
                        }
                        return;
                    }
                }
            }
            return;
        }
        // When editing a numeric Camera Raw slider input box, capture typing/Enter/Tab/Escape.
        if self.raw_slider_editing.is_some() {
            let clean = !mods.control && !mods.platform && !mods.alt;
            match ev.keystroke.key.as_str() {
                "escape" => {
                    self.cancel_raw_slider_edit(cx);
                }
                "enter" => {
                    self.commit_raw_slider_edit(cx);
                }
                "tab" if clean => {
                    self.step_raw_slider_edit(if mods.shift { -1 } else { 1 }, cx);
                }
                "backspace" if clean => {
                    if let Some((_, _, ref mut draft, ref mut select_all)) = self.raw_slider_editing
                    {
                        if *select_all {
                            draft.clear();
                            *select_all = false;
                        } else {
                            draft.pop();
                        }
                        cx.notify();
                    }
                }
                _ if clean => {
                    if let Some(s) = &ev.keystroke.key_char {
                        let filtered: String = s
                            .chars()
                            .filter(|c| c.is_ascii_digit() || *c == '-' || *c == '+' || *c == '.')
                            .collect();
                        if !filtered.is_empty() {
                            if let Some((_, _, ref mut draft, ref mut select_all)) =
                                self.raw_slider_editing
                            {
                                if *select_all {
                                    draft.clear();
                                    *select_all = false;
                                }
                                if draft.len() + filtered.len() <= 7 {
                                    draft.push_str(&filtered);
                                    cx.notify();
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
            return;
        }
        // When renaming a palette in the Color Palette sidebar, capture typing/Enter/Escape.
        if self.palette_renaming.is_some() {
            let clean = !mods.control && !mods.platform && !mods.alt;
            match ev.keystroke.key.as_str() {
                "escape" => {
                    self.cancel_palette_rename(cx);
                }
                "enter" => {
                    self.commit_palette_rename(cx);
                }
                "backspace" if clean => {
                    if let Some((_, ref mut draft)) = self.palette_renaming {
                        draft.pop();
                        self.reset_caret_blink();
                        cx.notify();
                    }
                }
                _ if clean => {
                    if let Some(s) = &ev.keystroke.key_char {
                        let filtered: String = s
                            .chars()
                            .filter(|c| !c.is_control() && *c != '\r' && *c != '\n' && *c != '\t')
                            .collect();
                        if !filtered.is_empty() {
                            if let Some((_, ref mut draft)) = self.palette_renaming {
                                draft.push_str(&filtered);
                                self.reset_caret_blink();
                                cx.notify();
                            }
                        }
                    }
                }
                _ => {}
            }
            return;
        }
        // When renaming a version in the Version History sidebar, capture typing/Enter/Escape.
        if self.history_renaming.is_some() {
            let clean = !mods.control && !mods.platform && !mods.alt;
            match ev.keystroke.key.as_str() {
                "escape" => {
                    self.cancel_history_rename(cx);
                }
                "enter" => {
                    self.commit_history_rename(cx);
                }
                "backspace" if clean => {
                    if let Some((_, ref mut draft)) = self.history_renaming {
                        draft.pop();
                        cx.notify();
                    }
                }
                _ if clean => {
                    if let Some(s) = &ev.keystroke.key_char {
                        let filtered: String = s
                            .chars()
                            .filter(|c| !c.is_control() && *c != '\r' && *c != '\n')
                            .collect();
                        if !filtered.is_empty() {
                            if let Some((_, ref mut draft)) = self.history_renaming {
                                draft.push_str(&filtered);
                                cx.notify();
                            }
                        }
                    }
                }
                _ => {}
            }
            return;
        }
        if self.history_preview.is_some() && ev.keystroke.key.as_str() == "escape" {
            self.close_history_preview(cx);
            return;
        }
        // When the toolbar search/replace input has focus, route typing, Enter,
        // Escape, Backspace, and clipboard shortcuts to it instead of the document.
        if self.search_open && self.search_focused.is_some() {
            let focused = self.search_focused.unwrap_or(0);
            let ctrl = (mods.control || mods.platform) && !mods.alt;
            match ev.keystroke.key.as_str() {
                "escape" => {
                    self.close_search(cx);
                    return;
                }
                "enter" => {
                    if focused == 1 {
                        self.search_replace_current(window, cx);
                    } else if mods.shift {
                        self.search_prev(window, cx);
                    } else {
                        self.search_next(window, cx);
                    }
                    return;
                }
                "tab" => {
                    if self.search_replace_open {
                        self.search_focused = Some(if focused == 0 { 1 } else { 0 });
                        self.reset_caret_blink();
                        cx.notify();
                    }
                    return;
                }
                "backspace" => {
                    let target = if focused == 1 {
                        &mut self.search_replace
                    } else {
                        &mut self.search_query
                    };
                    if ctrl {
                        target.clear();
                    } else {
                        target.pop();
                    }
                    if focused == 0 {
                        self.recompute_search_matches(true, Some(window));
                    }
                    self.reset_caret_blink();
                    cx.notify();
                    return;
                }
                "v" if ctrl => {
                    if let Some(clip) = cx.read_from_clipboard().and_then(|c| c.text()) {
                        let clean = clip.replace(['\r', '\n'], " ");
                        if focused == 1 {
                            self.search_replace.push_str(&clean);
                        } else {
                            self.search_query.push_str(&clean);
                            self.recompute_search_matches(true, Some(window));
                        }
                        self.reset_caret_blink();
                        cx.notify();
                    }
                    return;
                }
                "c" if ctrl => {
                    let text = if focused == 1 {
                        self.search_replace.clone()
                    } else {
                        self.search_query.clone()
                    };
                    if !text.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                    }
                    return;
                }
                _ => {
                    if !ctrl && !mods.alt {
                        if let Some(ch) = &ev.keystroke.key_char {
                            if !ch.is_empty() && !ch.chars().all(|c| c.is_control()) {
                                if focused == 1 {
                                    self.search_replace.push_str(ch);
                                } else {
                                    self.search_query.push_str(ch);
                                    self.recompute_search_matches(true, Some(window));
                                }
                                self.reset_caret_blink();
                                cx.notify();
                                return;
                            }
                        }
                    }
                    return;
                }
            }
        }
        if ev.keystroke.key.as_str() == "escape" && self.search_open {
            self.close_search(cx);
            return;
        }
        // Image viewer tool shortcuts (`1`–`6`, plus `Escape` / `Enter` in crop mode).
        if self.active_is_image() && !self.settings_open && self.close_confirm.is_none() {
            let no_mods = !mods.control && !mods.platform && !mods.alt && !mods.shift;
            if no_mods {
                match ev.keystroke.key.as_str() {
                    "1" => {
                        self.select_image_tool(0, cx);
                        return;
                    }
                    "2" => {
                        self.select_image_tool(1, cx);
                        return;
                    }
                    "3" => {
                        self.select_image_tool(2, cx);
                        return;
                    }
                    "4" => {
                        self.select_image_tool(3, cx);
                        return;
                    }
                    "5" => {
                        self.select_image_tool(4, cx);
                        return;
                    }
                    "6" => {
                        self.select_image_tool(5, cx);
                        return;
                    }
                    "7" => {
                        self.select_image_tool(6, cx);
                        return;
                    }
                    "escape" => {
                        if self.image_toolbar_tool == 5 {
                            self.cancel_image_crop(cx);
                        } else if self.image_toolbar_tool == 6 {
                            self.image_toolbar_tool = 0;
                            self.eyedropper_hover = None;
                            self.eyedropper_picked = None;
                            cx.notify();
                        } else {
                            self.set_ink_popup(None, cx);
                            if self.image_shapes_dropdown_open {
                                self.image_shapes_dropdown_open = false;
                                cx.notify();
                            }
                        }
                        return;
                    }
                    "enter" if self.image_toolbar_tool == 5 => {
                        self.save_image_crop(cx);
                        return;
                    }
                    _ => {}
                }
            }
            return;
        }
        // Clipboard + select-all chords bypass the buffer entirely.
        if (mods.control || mods.platform) && !mods.alt {
            match ev.keystroke.key.as_str() {
                "c" => {
                    if self.active_is_pdf() {
                        if let Some(text) = self.pdf_selected_text() {
                            cx.write_to_clipboard(ClipboardItem::new_string(text));
                        } else {
                            self.copy_selected_pdf_pages(cx);
                        }
                        return;
                    }
                    if self.active_is_typst() {
                        if let (Some(sel), Some(doc)) =
                            (self.typst_selection, self.typst_compiled_doc.as_ref())
                        {
                            if let Some(page) = doc.pages.get(sel.page) {
                                let (selected, _) =
                                    typst_view::typst_selection_spans(&page.spans, sel);
                                if !selected.is_empty() {
                                    cx.write_to_clipboard(ClipboardItem::new_string(selected));
                                    return;
                                }
                            }
                        }
                    }
                    if let Some((a, b, _)) = self.md_preview_sel {
                        if let Some(ed) = self.active_editor_mut() {
                            let lo = a.min(b).min(ed.len_lines().saturating_sub(1));
                            let hi = a.max(b).min(ed.len_lines().saturating_sub(1));
                            let mut lines = Vec::with_capacity(hi - lo + 1);
                            for li in lo..=hi {
                                lines.push(ed.line_text(li));
                            }
                            let joined = lines.join("\n");
                            if !joined.is_empty() {
                                cx.write_to_clipboard(ClipboardItem::new_string(joined));
                                return;
                            }
                        }
                    }
                    if let Some(ed) = self.active_editor_mut() {
                        if let Some(text) = ed.selected_text() {
                            cx.write_to_clipboard(ClipboardItem::new_string(text));
                        }
                    }
                    return;
                }
                "x" if !mods.shift => {
                    if let Some(ed) = self.active_editor_mut() {
                        if let Some(text) = ed.selected_text() {
                            cx.write_to_clipboard(ClipboardItem::new_string(text));
                            ed.delete_selection();
                            self.reset_caret_blink();
                            self.editor_version = self.editor_version.wrapping_add(1);
                            if let Some(tab) = self.tabs.get(self.active_tab) {
                                self.mark_tab_dirty(tab.id);
                            }
                            cx.notify();
                        }
                    }
                    return;
                }
                "v" => {
                    if self.active_is_pdf() {
                        self.paste_pdf_pages(cx);
                        return;
                    }
                    if let Some(ed) = self.active_editor_mut() {
                        if let Some(item) = cx.read_from_clipboard() {
                            if let Some(text) = item.text() {
                                ed.delete_selection();
                                ed.insert_str(&text);
                                self.reset_caret_blink();
                                self.editor_version = self.editor_version.wrapping_add(1);
                                if let Some(tab) = self.tabs.get(self.active_tab) {
                                    self.mark_tab_dirty(tab.id);
                                }
                                cx.notify();
                            }
                        }
                    }
                    return;
                }
                "a" => {
                    if self.active_is_pdf() {
                        self.pdf_select_all(cx);
                        return;
                    }
                    if let Some(ed) = self.active_editor_mut() {
                        ed.select_all();
                        self.reset_caret_blink();
                        cx.notify();
                    }
                    return;
                }
                // Markdown formatting & todo shortcuts.
                "b" if self.active_is_markdown() && !mods.shift => {
                    self.md_wrap_inline("**", "**", cx);
                    return;
                }
                "i" if self.active_is_markdown() && !mods.shift => {
                    self.md_wrap_inline("*", "*", cx);
                    return;
                }
                "k" if self.active_is_markdown() && !mods.shift => {
                    self.md_insert_link(cx);
                    return;
                }
                "e" if self.active_is_markdown() && !mods.shift => {
                    self.md_toggle_code(cx);
                    return;
                }
                "s" | "x" if self.active_is_markdown() && mods.shift => {
                    self.md_wrap_inline("~~", "~~", cx);
                    return;
                }
                "7" | "&" if self.active_is_markdown() && mods.shift => {
                    self.md_toggle_line_prefix("1. ", true, cx);
                    return;
                }
                "8" | "*" if self.active_is_markdown() && mods.shift => {
                    self.md_toggle_line_prefix("- ", false, cx);
                    return;
                }
                "9" | "(" if self.active_is_markdown() && mods.shift => {
                    self.md_toggle_task_list(cx);
                    return;
                }
                "l" if self.active_is_markdown() && !mods.shift => {
                    self.md_toggle_task_list(cx);
                    return;
                }
                "enter" if self.active_is_markdown() && !mods.shift => {
                    if let Some(line_no) = self.active_editor_mut().map(|ed| ed.cursor_line_col().0)
                    {
                        self.md_toggle_task_at_line(line_no, cx);
                    }
                    return;
                }
                // Typst inline formatting shortcuts (`Ctrl+B` -> `*...*`, `Ctrl+I` -> `_..._`, `Ctrl+E` -> `` `...` ``).
                "b" if self.active_is_typst() && !mods.shift => {
                    self.md_wrap_inline("*", "*", cx);
                    return;
                }
                "i" if self.active_is_typst() && !mods.shift => {
                    self.md_wrap_inline("_", "_", cx);
                    return;
                }
                "e" if self.active_is_typst() && !mods.shift => {
                    self.md_wrap_inline("`", "`", cx);
                    return;
                }
                // Universal code & Typst editing chords.
                "/" if !mods.shift => {
                    let ext = self
                        .tabs
                        .get(self.active_tab)
                        .and_then(|t| t.path.as_deref())
                        .and_then(|p| std::path::Path::new(p).extension())
                        .and_then(|e| e.to_str())
                        .unwrap_or_default()
                        .to_ascii_lowercase();
                    if let Some(ed) = self.active_editor_mut() {
                        if toggle_line_comment(ed, &ext) {
                            self.reset_caret_blink();
                            self.editor_version = self.editor_version.wrapping_add(1);
                            if let Some(tab) = self.tabs.get(self.active_tab) {
                                self.mark_tab_dirty(tab.id);
                            }
                            cx.notify();
                        }
                    }
                    return;
                }
                "]" if !mods.shift => {
                    let ext = self
                        .tabs
                        .get(self.active_tab)
                        .and_then(|t| t.path.as_deref())
                        .and_then(|p| std::path::Path::new(p).extension())
                        .and_then(|e| e.to_str())
                        .unwrap_or_default()
                        .to_ascii_lowercase();
                    if let Some(ed) = self.active_editor_mut() {
                        let iw = detect_indent_width(ed, &ext);
                        if indent_lines(ed, iw) {
                            self.reset_caret_blink();
                            self.editor_version = self.editor_version.wrapping_add(1);
                            if let Some(tab) = self.tabs.get(self.active_tab) {
                                self.mark_tab_dirty(tab.id);
                            }
                            cx.notify();
                        }
                    }
                    return;
                }
                "[" if !mods.shift => {
                    let ext = self
                        .tabs
                        .get(self.active_tab)
                        .and_then(|t| t.path.as_deref())
                        .and_then(|p| std::path::Path::new(p).extension())
                        .and_then(|e| e.to_str())
                        .unwrap_or_default()
                        .to_ascii_lowercase();
                    if let Some(ed) = self.active_editor_mut() {
                        let iw = detect_indent_width(ed, &ext);
                        if outdent_lines(ed, iw) {
                            self.reset_caret_blink();
                            self.editor_version = self.editor_version.wrapping_add(1);
                            if let Some(tab) = self.tabs.get(self.active_tab) {
                                self.mark_tab_dirty(tab.id);
                            }
                            cx.notify();
                        }
                    }
                    return;
                }
                "d" if !mods.shift => {
                    if let Some(ed) = self.active_editor_mut() {
                        if ed.select_next_occurrence() {
                            self.reset_caret_blink();
                            cx.notify();
                        }
                    }
                    return;
                }
                "left" => {
                    if let Some(ed) = self.active_editor_mut() {
                        ed.move_word_left(mods.shift);
                        self.reset_caret_blink();
                        cx.notify();
                    }
                    return;
                }
                "right" => {
                    if let Some(ed) = self.active_editor_mut() {
                        ed.move_word_right(mods.shift);
                        self.reset_caret_blink();
                        cx.notify();
                    }
                    return;
                }
                "up" if mods.shift => {
                    if let Some(ed) = self.active_editor_mut() {
                        if ed.add_cursor_vertical(-1) {
                            self.reset_caret_blink();
                            cx.notify();
                        }
                    }
                    return;
                }
                "down" if mods.shift => {
                    if let Some(ed) = self.active_editor_mut() {
                        if ed.add_cursor_vertical(1) {
                            self.reset_caret_blink();
                            cx.notify();
                        }
                    }
                    return;
                }
                "d" if mods.shift => {
                    if let Some(ed) = self.active_editor_mut() {
                        if duplicate_lines(ed) {
                            self.reset_caret_blink();
                            self.editor_version = self.editor_version.wrapping_add(1);
                            if let Some(tab) = self.tabs.get(self.active_tab) {
                                self.mark_tab_dirty(tab.id);
                            }
                            cx.notify();
                        }
                    }
                    return;
                }
                "k" if mods.shift => {
                    if let Some(ed) = self.active_editor_mut() {
                        if delete_lines(ed) {
                            self.reset_caret_blink();
                            self.editor_version = self.editor_version.wrapping_add(1);
                            if let Some(tab) = self.tabs.get(self.active_tab) {
                                self.mark_tab_dirty(tab.id);
                            }
                            cx.notify();
                        }
                    }
                    return;
                }
                _ => return,
            }
        }
        // Alt+Up / Alt+Down moves the current line or selected lines.
        if mods.alt && !mods.control && !mods.platform {
            let dir = match ev.keystroke.key.as_str() {
                "up" => Some(-1),
                "down" => Some(1),
                _ => None,
            };
            if let Some(dir) = dir {
                if let Some(ed) = self.active_editor_mut() {
                    if move_lines(ed, dir) {
                        self.reset_caret_blink();
                        self.editor_version = self.editor_version.wrapping_add(1);
                        if let Some(tab) = self.tabs.get(self.active_tab) {
                            self.mark_tab_dirty(tab.id);
                        }
                        cx.notify();
                    }
                }
                return;
            }
        }
        let is_markdown = self.active_is_markdown();
        let is_typst = self.active_is_typst();
        let active_ext = self
            .tabs
            .get(self.active_tab)
            .and_then(|t| t.path.as_deref())
            .and_then(|p| std::path::Path::new(p).extension())
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let Some(ed) = self.active_editor_mut() else {
            return;
        };
        let key = ev.keystroke.key.as_str();
        let clean = !mods.control && !mods.platform && !mods.alt;
        let extend = mods.shift;
        let multi = ed.has_multi_cursors();
        let mut mutated_text = false;
        match key {
            "escape" if clean && multi => {
                ed.clear_extra_cursors();
            }
            "left" if clean => ed.move_left(extend),
            "right" if clean => ed.move_right(extend),
            "home" if clean => ed.line_home(extend),
            "end" if clean => ed.line_end(extend),
            "up" if clean => {
                ed.clear_extra_cursors();
                self.move_visual(-1, extend, window, cx);
            }
            "down" if clean => {
                ed.clear_extra_cursors();
                self.move_visual(1, extend, window, cx);
            }
            "backspace" if clean => {
                if multi || !smart_backspace_pair(ed) {
                    ed.backspace();
                }
                mutated_text = true;
            }
            "delete" if clean => {
                ed.delete_forward();
                mutated_text = true;
            }
            "enter" if clean => {
                if multi {
                    ed.insert_str("\n");
                } else {
                    let indent_w = detect_indent_width(ed, &active_ext);
                    smart_enter(ed, is_markdown, is_typst, &active_ext, indent_w);
                }
                mutated_text = true;
            }
            "tab" if clean => {
                let indent_w = detect_indent_width(ed, &active_ext);
                if multi {
                    ed.insert_str(&" ".repeat(indent_w));
                    mutated_text = true;
                } else {
                    mutated_text = smart_tab(ed, mods.shift, indent_w);
                }
            }
            _ => {
                if !clean {
                    return;
                }
                match &ev.keystroke.key_char {
                    Some(s) => {
                        let filtered: String = s.chars().filter(|c| *c != '\r').collect();
                        if filtered.is_empty() {
                            return;
                        }
                        let mut chars = filtered.chars();
                        if !multi {
                            if let (Some(ch), None) = (chars.next(), chars.next()) {
                                if let Some(did_mutate) =
                                    smart_type_char(ed, ch, is_markdown, is_typst)
                                {
                                    mutated_text = did_mutate;
                                } else {
                                    ed.insert_str(&filtered);
                                    mutated_text = true;
                                }
                            } else {
                                ed.insert_str(&filtered);
                                mutated_text = true;
                            }
                        } else {
                            ed.insert_str(&filtered);
                            mutated_text = true;
                        }
                    }
                    None => return,
                }
            }
        }
        self.reset_caret_blink();
        if mutated_text {
            self.editor_version = self.editor_version.wrapping_add(1);
            if let Some(tab) = self.tabs.get(self.active_tab) {
                self.mark_tab_dirty(tab.id);
            }
        }
        cx.notify();
    }

    /// Vertical movement by visual (wrapped) row, preserving pixel x.
    fn move_visual(&mut self, dir: i32, extend: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some((tab_id, font_family)) = self
            .tabs
            .get(self.active_tab)
            .filter(|tab| !tab.is_special())
            .map(|tab| (tab.id, self.font_family_for_path(tab.path.as_deref())))
        else {
            return;
        };
        let color = Hsla::from(rgba(crate::theme::active(cx).text_primary));
        let geo = self.geometry(window);
        let ed = self.editors.entry(tab_id).or_insert_with(EditorState::new);
        let (cur_line, cur_byte) = ed.cursor_line_byte();
        // Rows for the cursor line and its neighbors, all sharing the
        // preview's uniform metrics.
        let mut rows: Vec<(crate::editor::VisualRow, f32, FontWeight)> = Vec::new();
        for line in cur_line.saturating_sub(1)..=(cur_line + 1).min(ed.len_lines().saturating_sub(1)) {
            let text = ed.line_text(line);
            let size = PREVIEW_FONT_SIZE * self.ui_scale;
            let weight = FontWeight::NORMAL;
            let mut w = |s: &str| measure_text(window, s, color, size, weight, font_family);
            rows.extend(
                crate::editor::wrap_line(line, &text, geo.measure, &mut w)
                    .into_iter()
                    .map(|r| (r, size, weight)),
            );
        }
        let mut current = None;
        for (i, (row, _, _)) in rows.iter().enumerate() {
            if row.buffer_line == cur_line && row.start_byte <= cur_byte && cur_byte <= row.end_byte
            {
                current = Some(i);
                break;
            }
        }
        let Some(current) = current else { return };
        let target = current as i32 + dir;
        if target < 0 || target >= rows.len() as i32 {
            return;
        }
        let (cur_row, size, weight) = rows[current].clone();
        let (target_row, target_size, target_weight) = rows[target as usize].clone();
        // Caret x on the current row, then the closest byte on the target row
        // using the exact same single-run shaping as rendered text.
        let rel = cur_byte.min(cur_row.end_byte).saturating_sub(cur_row.start_byte);
        let row_text = ed.line_text(cur_row.buffer_line);
        let row_slice = &row_text[cur_row.start_byte..cur_row.end_byte.min(row_text.len())];
        let x = if row_slice.is_empty() {
            0.0
        } else {
            shape_row(window, row_slice, color, size, weight, font_family)
                .x_for_index(rel.min(row_slice.len()))
                .as_f32()
        };
        let target_text = ed.line_text(target_row.buffer_line);
        let target_slice =
            &target_text[target_row.start_byte..target_row.end_byte.min(target_text.len())];
        let lo = if target_slice.is_empty() || x <= 0.0 {
            0
        } else {
            shape_row(window, target_slice, color, target_size, target_weight, font_family)
                .closest_index_for_x(px(x))
        };
        ed.set_cursor_line_byte(target_row.buffer_line, target_row.start_byte + lo, extend);
    }

    /// Wheel scrolling over the preview viewport (vertical + horizontal).
    fn handle_wheel(&mut self, ev: &ScrollWheelEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (raw_dx, raw_dy) = match ev.delta {
            ScrollDelta::Pixels(p) => (p.x.as_f32(), p.y.as_f32()),
            ScrollDelta::Lines(p) => (p.x * 24.0 * self.ui_scale, p.y * PREVIEW_LINE_HEIGHT * self.ui_scale),
        };
        let (dx, dy) = if ev.modifiers.shift && raw_dx == 0.0 {
            (raw_dy, 0.0)
        } else {
            (raw_dx, raw_dy)
        };
        let mut changed = false;
        if dy != 0.0 {
            let max = self.scroll_max_for_geometry(Self::viewport_h(window), 0.0);
            let next = (self.scroll_offset - dy).clamp(0.0, max);
            if (next - self.scroll_offset).abs() > 1e-3 {
                self.scroll_offset = next;
                changed = true;
            }
        }
        if dx != 0.0 {
            let geo = self.geometry(window);
            if geo.measure == f32::MAX {
                let max_x = (self.scroll_x_content_w - geo.text_width).max(0.0);
                let next_x = (self.scroll_x - dx).clamp(0.0, max_x);
                if (next_x - self.scroll_x).abs() > 1e-3 {
                    self.scroll_x = next_x;
                    changed = true;
                }
            }
        }
        if changed {
            cx.notify();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn begin_scroll_x_drag(
        &mut self,
        pointer_x: f32,
        track_left: f32,
        thumb_left: f32,
        thumb_w: f32,
        track_w: f32,
        max_x: f32,
        cx: &mut Context<Self>,
    ) {
        let local_x = pointer_x - track_left;
        if local_x >= thumb_left && local_x <= thumb_left + thumb_w {
            self.scroll_x_drag = Some((pointer_x, self.scroll_x, track_w, thumb_w, max_x));
        } else if max_x > 0.0 {
            let target = (local_x - thumb_w / 2.0).clamp(0.0, (track_w - thumb_w).max(0.0));
            self.scroll_x = target / (track_w - thumb_w).max(1.0) * max_x;
            self.scroll_x_drag = Some((pointer_x, self.scroll_x, track_w, thumb_w, max_x));
        }
        cx.notify();
    }

    fn scroll_x_drag_to(&mut self, pointer_x: f32, cx: &mut Context<Self>) {
        let Some((start_x, start_offset, track_w, thumb_w, max_x)) = self.scroll_x_drag else {
            return;
        };
        let travel = (track_w - thumb_w).max(1.0);
        let delta = (pointer_x - start_x) / travel * max_x;
        self.scroll_x = (start_offset + delta).clamp(0.0, max_x);
        cx.notify();
    }

    fn begin_scroll_drag(&mut self, pointer_y: f32, thumb_top: f32, thumb_height: f32, track_h: f32, view_h: f32, cx: &mut Context<Self>) {
        let track_y = TOP_BAR_HEIGHT * self.ui_scale;
        let local_y = pointer_y - track_y;
        let max = self.scroll_max_for_geometry(view_h, thumb_height);
        if local_y >= thumb_top && local_y <= thumb_top + thumb_height {
            self.scroll_drag = Some((pointer_y, self.scroll_offset));
        } else if max > 0.0 {
            let target = (local_y - thumb_height / 2.0)
                .clamp(0.0, (track_h - thumb_height).max(0.0));
            self.scroll_offset = target / (track_h - thumb_height).max(1.0) * max;
            self.scroll_drag = Some((pointer_y, self.scroll_offset));
        }
        cx.notify();
    }

    fn scroll_drag_to(&mut self, pointer_y: f32, track_h: f32, view_h: f32, thumb_height: f32, cx: &mut Context<Self>) {
        let Some((start_y, start_offset)) = self.scroll_drag else { return };
        let max = self.scroll_max_for_geometry(view_h, thumb_height);
        let travel = (track_h - thumb_height).max(1.0);
        let delta = (pointer_y - start_y) / travel * max;
        self.scroll_offset = (start_offset + delta).clamp(0.0, max);
        cx.notify();
    }

    fn scroll_max_for_geometry(&self, view_h: f32, thumb_height: f32) -> f32 {
        let total_h = content_height_for_rows(self.scroll_content_rows, self.ui_scale);
        let _ = thumb_height;
        (total_h - view_h).max(0.0)
    }

    /// Move the cursor to a window point (click / drag). Coordinates are
    /// mapped through scroll offset, top padding, margins, and the wrap
    /// map, so the cursor lands on the exact character under the pointer.
    fn position_from_point(
        &mut self,
        x_win: f32,
        y_win: f32,
        window: &mut Window,
        extend: bool,
        multi_add: bool,
        multi_extend: bool,
        cx: &mut Context<Self>,
    ) {
        self.md_preview_sel = None;
        self.typst_selection = None;
        let Some(tab_id) = self
            .tabs
            .get(self.active_tab)
            .filter(|tab| !tab.is_special())
            .map(|tab| tab.id)
        else {
            return;
        };
        let color = Hsla::from(rgba(crate::theme::active(cx).text_primary));
        let geo = self.geometry(window);
        let (left_occ, _) = self.dock_occupancy();
        let x_col = x_win - left_occ;
        // Ignore clicks landing on the scrollbar gutter.
        if x_col > geo.col_w - 18.0 {
            return;
        }
        // The text viewport starts below both the top bar and the image/text
        // toolbar. Omitting the toolbar offset makes clicks resolve one or
        // more rows below the pointer.
        let y_view = y_win - (TOP_BAR_HEIGHT + TOOLBAR_HEIGHT) * self.ui_scale;
        let view_h = Self::viewport_h(window);
        let font_family = self.font_family_for_path(
            self.tabs
                .get(self.active_tab)
                .and_then(|tab| tab.path.as_deref()),
        );
        let scale = self.ui_scale;
        let line_h = PREVIEW_LINE_HEIGHT * scale;
        let font_sz = PREVIEW_FONT_SIZE * scale;
        let top_pad = PREVIEW_TOP_PAD * scale;
        let ed = self.editors.entry(tab_id).or_insert_with(EditorState::new);
        let (buffer_line, row_start, row_end) = if geo.measure == f32::MAX {
            // Unwrapped: visual rows map 1-to-1 to buffer lines in O(1).
            let total_rows = ed.len_lines().max(1);
            let total_h = content_height_for_rows(total_rows, scale);
            let max = (total_h - view_h).max(0.0);
            let offset = self.scroll_offset.min(max);
            let content_y = y_view + offset;
            let idx = ((content_y - top_pad) / line_h)
                .floor()
                .max(0.0) as usize;
            let line = idx.min(total_rows - 1);
            (line, 0, usize::MAX)
        } else if let Some(wrap) = self.cached_wrap.as_ref() {
            if wrap.rows.is_empty() {
                return;
            }
            let total_h = content_height_for_rows(self.scroll_content_rows.max(wrap.rows.len()), scale);
            let max = (total_h - view_h).max(0.0);
            let offset = self.scroll_offset.min(max);
            let content_y = y_view + offset;
            let idx = ((content_y - top_pad) / line_h)
                .floor()
                .max(0.0) as usize;
            wrap.rows[idx.min(wrap.rows.len() - 1)]
        } else {
            return;
        };
        let text_left = preview_text_left(&geo);
        let max_x = (self.scroll_x_content_w - geo.text_width).max(0.0);
        let offset_x = if geo.measure == f32::MAX {
            self.scroll_x.clamp(0.0, max_x)
        } else {
            0.0
        };
        let x_text = x_win - text_left + offset_x;
        let row_text = ed.line_text(buffer_line);
        let start = row_start.min(row_text.len());
        let end = row_end.min(row_text.len());
        let row_slice = &row_text[start..end];
        let byte = if row_slice.is_empty() || x_text <= 0.0 {
            0
        } else {
            shape_row(window, row_slice, color, font_sz, FontWeight::NORMAL, font_family)
                .closest_index_for_x(px(x_text))
        };
        let old_cursor = ed.cursor();
        let old_sel = ed.selection_range();
        let old_multi = ed.all_cursor_positions();
        if multi_add {
            ed.add_cursor_line_byte(buffer_line, start + byte);
        } else if multi_extend {
            ed.extend_last_cursor_line_byte(buffer_line, start + byte);
        } else {
            if !extend {
                ed.clear_extra_cursors();
            }
            ed.set_cursor_line_byte(buffer_line, start + byte, extend);
        }
        let changed = ed.cursor() != old_cursor
            || ed.selection_range() != old_sel
            || ed.all_cursor_positions() != old_multi;
        if changed || !extend {
            self.reset_caret_blink();
            cx.notify();
        }
    }

    pub fn undo(&mut self, cx: &mut Context<Self>) {
        if self.undo_annotations() || self.undo_pdf_order() {
            cx.notify();
            return;
        }
        if let Some(ed) = self.active_editor_mut() {
            ed.undo();
        }
        self.reset_caret_blink();
        if let Some(tab) = self.tabs.get(self.active_tab) {
            self.mark_tab_dirty(tab.id);
        } else {
            self.editor_version = self.editor_version.wrapping_add(1);
        }
        cx.notify();
    }

    pub fn redo(&mut self, cx: &mut Context<Self>) {
        if self.redo_annotations() || self.redo_pdf_order() {
            cx.notify();
            return;
        }
        if let Some(ed) = self.active_editor_mut() {
            ed.redo();
        }
        self.reset_caret_blink();
        if let Some(tab) = self.tabs.get(self.active_tab) {
            self.mark_tab_dirty(tab.id);
        } else {
            self.editor_version = self.editor_version.wrapping_add(1);
        }
        cx.notify();
    }

    /// Step back through the active image's annotation history.
    fn undo_annotations(&mut self) -> bool {
        let Some(path) = self.active_image_path() else {
            return false;
        };
        let Some(history) = self.image_history.get_mut(&path) else {
            return false;
        };
        let strokes = self.image_strokes.entry(path.clone()).or_default();
        if !history.undo(Rc::make_mut(strokes)) {
            return false;
        }
        self.invalidate_image_ink_cache();
        self.sync_image_dirty(&path);
        true
    }

    /// Step forward through the active image's annotation history.
    fn redo_annotations(&mut self) -> bool {
        let Some(path) = self.active_image_path() else {
            return false;
        };
        let Some(history) = self.image_history.get_mut(&path) else {
            return false;
        };
        let strokes = self.image_strokes.entry(path.clone()).or_default();
        if !history.redo(Rc::make_mut(strokes)) {
            return false;
        }
        self.invalidate_image_ink_cache();
        self.sync_image_dirty(&path);
        true
    }

    pub(super) fn invalidate_image_ink_cache(&mut self) {
        self.image_ink_revision = self.image_ink_revision.wrapping_add(1);
        *self.image_ink_cache.borrow_mut() = None;
    }

    /// The path of the image in the active tab, if there is one.
    pub(super) fn active_image_path(&self) -> Option<String> {
        let tab = self.tabs.get(self.active_tab)?;
        let path = tab.path.clone()?;
        (viewer_kind(Some(&path)) == ViewerKind::Image).then_some(path)
    }

    /// Update the dirty mark of an image's tab from whether any unbaked
    /// annotation strokes remain. Drawing and then erasing (or undoing) every
    /// stroke clears the dot immediately.
    pub(super) fn sync_image_dirty(&mut self, path: &str) {
        let dirty = self
            .image_strokes
            .get(path)
            .is_some_and(|strokes| !strokes.is_empty());
        let Some(tab) = self.tabs.iter().find(|t| t.path.as_deref() == Some(path)) else {
            return;
        };
        let id = tab.id;
        if dirty {
            self.dirty_tabs.insert(id);
        } else {
            self.dirty_tabs.remove(&id);
        }
    }

    // ----- hamburger menu state -----

    pub fn record_cursor(&mut self, pos: Point<gpui::Pixels>) {
        let now = Instant::now();
        self.cursor_trail.push((pos, now));
        self.cursor_trail
            .retain(|(_, t)| now.duration_since(*t).as_millis() <= 120);
    }

    // Velocity in px over the recent trail.
    pub fn cursor_velocity(&self) -> (f32, f32) {
        let Some((first, t0)) = self.cursor_trail.first() else {
            return (0., 0.);
        };
        let Some((last, t1)) = self.cursor_trail.last() else {
            return (0., 0.);
        };
        let dt = t1.duration_since(*t0).as_secs_f32();
        if dt < f32::EPSILON {
            return (0., 0.);
        }
        (
            (last.x - first.x).as_f32() / dt,
            (last.y - first.y).as_f32() / dt,
        )
    }

    pub fn toggle_menu(&mut self, cx: &mut Context<Self>) {
        self.menu_open = !self.menu_open;
        // Every transition — open or close — starts from cold state. Hover
        // looks must come from live hover events only, never leftovers.
        self.reset_menu_state();
        self.menu_animation = 0.0;
        self.animate_icon(self.menu_open, cx);
        if self.menu_open {
            self.start_menu_animation(cx);
        }
        cx.notify();
    }

    pub fn toggle_settings(&mut self, cx: &mut Context<Self>) {
        self.set_settings_open(!self.settings_open, cx);
    }

    pub fn set_settings_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.settings_open == open {
            return;
        }
        self.settings_open = open;
        if !open {
            self.settings_shortcut_search_focused = false;
        }
        if self.settings_animating {
            cx.notify();
            return;
        }
        self.settings_animating = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(10))
                    .await;
                let keep_going = this
                    .update(cx, |root, cx| {
                        let target = if root.settings_open { 1.0 } else { 0.0 };
                        let delta = target - root.settings_progress;
                        if delta.abs() < 0.01 {
                            root.settings_progress = target;
                            root.settings_animating = false;
                            cx.notify();
                            return false;
                        }
                        root.settings_progress += delta * 0.24;
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }

    pub fn reset_settings_scroll(&mut self, cx: &mut Context<Self>) {
        self.settings_scroll_handle.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    pub fn settings_toggle_visual(&self, kind: &'static str, value: bool) -> f32 {
        self.settings_toggle_progress
            .get(kind)
            .copied()
            .unwrap_or(if value { 1.0 } else { 0.0 })
            .clamp(0.0, 1.0)
    }

    fn animate_settings_toggle(&mut self, kind: &'static str, prev: bool, cx: &mut Context<Self>) {
        self.settings_toggle_progress
            .entry(kind)
            .or_insert(if prev { 1.0 } else { 0.0 });
        if self.settings_toggle_animating {
            return;
        }
        self.settings_toggle_animating = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(10))
                    .await;
                let keep_going = this
                    .update(cx, |root, cx| {
                        let targets = [
                            ("wrap_text", root.wrap_text_files),
                            ("wrap_code", root.wrap_code_files),
                            ("line_numbers", root.line_numbers),
                            ("syntax_highlighting", root.syntax_highlighting),
                            ("windows_open_with", root.windows_open_with),
                        ];
                        let mut any_active = false;
                        for (k, val) in targets {
                            if let Some(cur) = root.settings_toggle_progress.get_mut(k) {
                                let target = if val { 1.0 } else { 0.0 };
                                let delta = target - *cur;
                                if delta.abs() < 0.01 {
                                    *cur = target;
                                } else {
                                    *cur += delta * 0.28;
                                    any_active = true;
                                }
                            }
                        }
                        if !any_active {
                            root.settings_toggle_animating = false;
                        }
                        cx.notify();
                        any_active
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }

    pub fn font_family_for_path(&self, path: Option<&str>) -> &'static str {
        match path {
            Some(p) if is_code_path(p) => crate::theme::FONT_MONO,
            Some(p) if markdown::is_markdown_path(p) => self.md_font.family(),
            _ => crate::theme::FONT_TEXT,
        }
    }

    pub fn set_pdf_color_popup(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.pdf_color_popup_open == open {
            return;
        }
        self.pdf_color_popup_open = open;
        if self.pdf_color_popup_animating {
            cx.notify();
            return;
        }
        self.pdf_color_popup_animating = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(12))
                    .await;
                let mut done = false;
                let alive = this
                    .update(cx, |root, cx| {
                        let target = if root.pdf_color_popup_open { 1.0 } else { 0.0 };
                        let delta = target - root.pdf_color_popup_progress;
                        if delta.abs() < 0.01 {
                            root.pdf_color_popup_progress = target;
                            root.pdf_color_popup_animating = false;
                            done = true;
                        } else {
                            root.pdf_color_popup_progress += delta * 0.34;
                        }
                        cx.notify();
                    })
                    .is_ok();
                if !alive || done {
                    break;
                }
            }
        })
        .detach();
    }

    pub fn set_pdf_color_preset(&mut self, preset: PdfColorPreset, cx: &mut Context<Self>) {
        if self.pdf_color_preset == preset {
            return;
        }
        self.pdf_color_preset = preset;
        self.store.set("pdf.color_preset", preset.as_str());
        self.invalidate_all_pdf_palettes(cx);
        cx.notify();
    }

    // ----- toolbar Ctrl+F find & replace -----

    pub fn search_match_count(&self) -> usize {
        if self.active_is_pdf() {
            self.search_pdf_matches.len()
        } else {
            self.search_text_matches.len()
        }
    }

    fn search_options(&self) -> SearchOptions {
        SearchOptions {
            case_sensitive: self.search_case_sensitive,
            whole_word: self.search_whole_word,
            use_regex: self.search_regex,
        }
    }

    fn animate_search_bar(&mut self, cx: &mut Context<Self>) {
        if self.search_animating {
            cx.notify();
            return;
        }
        self.search_animating = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(12))
                    .await;
                let mut done = false;
                let alive = this
                    .update(cx, |root, cx| {
                        let target = if root.search_open { 1.0 } else { 0.0 };
                        let delta = target - root.search_progress;
                        if delta.abs() < 0.01 {
                            root.search_progress = target;
                            root.search_animating = false;
                            if target == 0.0 {
                                root.search_replace_open = false;
                            }
                            done = true;
                        } else {
                            root.search_progress += delta * 0.30;
                        }
                        cx.notify();
                    })
                    .is_ok();
                if !alive || done {
                    break;
                }
            }
        })
        .detach();
    }

    pub fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(sel) = self.active_editor_mut().and_then(|ed| ed.selected_text()) {
            if !sel.is_empty() && !sel.contains('\n') && sel.len() <= 160 {
                self.search_query = sel;
            }
        }
        self.search_open = true;
        self.search_focused = Some(0);
        self.reset_caret_blink();
        self.recompute_search_matches(true, Some(window));
        self.animate_search_bar(cx);
    }

    pub fn close_search(&mut self, cx: &mut Context<Self>) {
        if !self.search_open && self.search_progress <= 0.005 {
            return;
        }
        self.search_open = false;
        self.search_focused = None;
        self.reset_caret_blink();
        self.search_text_matches.clear();
        self.search_pdf_matches.clear();
        self.search_current = 0;
        self.search_regex_error = false;
        self.animate_search_bar(cx);
    }

    pub fn toggle_search_case(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_case_sensitive = !self.search_case_sensitive;
        self.recompute_search_matches(true, Some(window));
        cx.notify();
    }

    pub fn toggle_search_whole_word(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_whole_word = !self.search_whole_word;
        self.recompute_search_matches(true, Some(window));
        cx.notify();
    }

    pub fn toggle_search_regex(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_regex = !self.search_regex;
        self.recompute_search_matches(true, Some(window));
        cx.notify();
    }

    pub fn toggle_search_replace(&mut self, cx: &mut Context<Self>) {
        self.search_replace_open = !self.search_replace_open;
        if self.search_replace_open {
            self.search_focused = Some(1);
            self.reset_caret_blink();
        } else if self.search_focused == Some(1) {
            self.search_focused = Some(0);
            self.reset_caret_blink();
        }
        cx.notify();
    }

    pub fn toggle_search_in_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_in_selection = !self.search_in_selection;
        if self.search_in_selection {
            self.search_selection_range = self.active_editor_mut().and_then(|ed| {
                let (c0, c1) = ed.selection_range()?;
                Some((ed.char_to_byte(c0), ed.char_to_byte(c1)))
            });
        } else {
            self.search_selection_range = None;
        }
        self.recompute_search_matches(true, Some(window));
        cx.notify();
    }

    pub fn select_all_search_matches(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_is_pdf() {
            self.pdf_select_all(cx);
            return;
        }
        if self.search_text_matches.is_empty() {
            return;
        }
        let matches = self.search_text_matches.clone();
        if let Some(ed) = self.active_editor_mut() {
            let ranges: Vec<(usize, usize)> = matches
                .iter()
                .map(|m| (ed.byte_to_char(m.start), ed.byte_to_char(m.end)))
                .collect();
            let first_c0 = ranges[0].0;
            ed.set_multi_selections(ranges);
            let line = ed.char_to_line(first_c0);
            let view_h = Self::viewport_h(window);
            self.scroll_offset = ((line as f32 * PREVIEW_LINE_HEIGHT * self.ui_scale) - view_h * 0.35).max(0.0);
        }
        self.search_focused = None;
        self.reset_caret_blink();
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub fn recompute_search_matches(
        &mut self,
        jump_to_match: bool,
        window: Option<&mut Window>,
    ) {
        let opts = self.search_options();
        self.search_regex_error = false;
        if self.active_is_pdf() {
            self.search_text_matches.clear();
            let path = self
                .tabs
                .get(self.active_tab)
                .and_then(|t| t.path.clone());
            let res = path
                .as_deref()
                .and_then(|p| self.pdf_docs.get(p))
                .map(|doc| {
                    find_pdf_matches(&doc.page_order, &doc.page_texts, &self.search_query, opts)
                });
            match res {
                Some(Ok(matches)) => self.search_pdf_matches = matches,
                Some(Err(_)) => {
                    self.search_pdf_matches.clear();
                    self.search_regex_error = true;
                }
                None => self.search_pdf_matches.clear(),
            }
            if self.search_pdf_matches.is_empty() {
                self.search_current = 0;
            } else {
                self.search_current = self.search_current.min(self.search_pdf_matches.len() - 1);
                if jump_to_match {
                    if let Some(win) = window {
                        let target_page = self.search_pdf_matches[self.search_current].display_page;
                        self.scroll_pdf_to_page_quiet(target_page, win);
                    }
                }
            }
            return;
        }

        self.search_pdf_matches.clear();
        let text = self
            .active_editor_mut()
            .map(|ed| ed.text_string())
            .unwrap_or_default();
        let scope = if self.search_in_selection {
            self.search_selection_range
        } else {
            None
        };
        match find_text_matches(&text, &self.search_query, opts, scope) {
            Ok(matches) => self.search_text_matches = matches,
            Err(_) => {
                self.search_text_matches.clear();
                self.search_regex_error = true;
            }
        }
        if self.search_text_matches.is_empty() {
            self.search_current = 0;
        } else {
            self.search_current = self.search_current.min(self.search_text_matches.len() - 1);
            if jump_to_match {
                self.focus_current_text_match(window);
            }
        }
    }

    fn focus_current_text_match(&mut self, window: Option<&mut Window>) {
        let Some(m) = self.search_text_matches.get(self.search_current).copied() else {
            return;
        };
        let mut target_line = None;
        if let Some(ed) = self.active_editor_mut() {
            let c0 = ed.byte_to_char(m.start);
            let c1 = ed.byte_to_char(m.end);
            ed.select_char_range(c0, c1);
            target_line = Some(ed.char_to_line(c0));
        }
        if let (Some(line), Some(win)) = (target_line, window) {
            let view_h = Self::viewport_h(win);
            let line_h = PREVIEW_LINE_HEIGHT * self.ui_scale;
            self.scroll_offset = ((line as f32 * line_h) - view_h * 0.35).max(0.0);
            if let Some(prev) = self.history_preview.as_mut() {
                let diff_row = prev
                    .diff
                    .lines
                    .iter()
                    .position(|l| l.line_no == Some(line + 1))
                    .unwrap_or(line.min(prev.diff.lines.len().saturating_sub(1)));
                let total_h =
                    prev.diff.lines.len() as f32 * line_h + PREVIEW_TOP_PAD * 2.0 * self.ui_scale;
                let max_scroll = (total_h - view_h).max(0.0);
                prev.scroll_offset =
                    ((diff_row as f32 * line_h) - view_h * 0.35).clamp(0.0, max_scroll);
            }
        }
    }

    pub fn search_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.search_match_count();
        if count == 0 {
            return;
        }
        self.search_current = (self.search_current + 1) % count;
        if self.active_is_pdf() {
            let page = self.search_pdf_matches[self.search_current].display_page;
            self.jump_to_pdf_page(page, window, cx);
        } else {
            self.focus_current_text_match(Some(window));
            cx.notify();
        }
    }

    pub fn search_prev(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.search_match_count();
        if count == 0 {
            return;
        }
        self.search_current = if self.search_current == 0 {
            count - 1
        } else {
            self.search_current - 1
        };
        if self.active_is_pdf() {
            let page = self.search_pdf_matches[self.search_current].display_page;
            self.jump_to_pdf_page(page, window, cx);
        } else {
            self.focus_current_text_match(Some(window));
            cx.notify();
        }
    }

    // ---------- Global Search (`Ctrl+Shift+F`) ----------

    pub fn active_is_global_search(&self) -> bool {
        self.tabs
            .get(self.active_tab)
            .is_some_and(Tab::is_global_search)
    }

    pub fn active_global_search(&self) -> Option<&GlobalSearchState> {
        let tab = self.tabs.get(self.active_tab)?;
        if !tab.is_global_search() {
            return None;
        }
        self.global_searches.get(&tab.id)
    }

    pub fn active_global_search_mut(&mut self) -> Option<&mut GlobalSearchState> {
        let tab = self.tabs.get(self.active_tab)?;
        if !tab.is_global_search() {
            return None;
        }
        let id = tab.id;
        Some(
            self.global_searches
                .entry(id)
                .or_insert_with(GlobalSearchState::new_focused),
        )
    }

    /// `Ctrl+Shift+F`: open a new `Global Search` tab immediately to the right
    /// of the active tab (or focus the search input if already on one).
    pub fn open_global_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_is_global_search() {
            if let Some(gs) = self.active_global_search_mut() {
                gs.focused_field = Some(0);
            }
            self.reset_caret_blink();
            window.focus(&self.focus, cx);
            cx.notify();
            return;
        }

        let id = self.next_tab_id;
        self.next_tab_id += 1;
        let pinned_end = self.tabs.iter().take_while(|t| t.pinned).count();
        let insert_idx = (self.active_tab + 1)
            .max(pinned_end)
            .min(self.tabs.len());
        self.tabs.insert(
            insert_idx,
            Tab {
                id,
                title: "Global Search".into(),
                path: None,
                pinned: false,
            },
        );
        self.global_searches
            .insert(id, GlobalSearchState::new_focused());
        self.close_search(cx);
        self.activate_tab(id, cx);
        self.reset_caret_blink();
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Re-run the active Global Search tab's query across all currently open tabs.
    /// Reads directly from in-memory `EditorState` ropes and extracted PDF text
    /// spans without touching disk or mounting full files.
    pub fn recompute_global_search(&mut self, viewport_h: Option<f32>) {
        let Some(gs_tab_id) = self
            .tabs
            .get(self.active_tab)
            .filter(|t| t.is_global_search())
            .map(|t| t.id)
        else {
            return;
        };

        // Snapshot lightweight descriptors for all open searchable tabs.
        let mut sources: Vec<GlobalSearchTabSource<'_>> = Vec::new();
        for tab in &self.tabs {
            if tab.is_special() {
                continue;
            }
            match viewer_kind(tab.path.as_deref()) {
                ViewerKind::Text | ViewerKind::Csv | ViewerKind::Svg => {
                    if let Some(ed) = self.editors.get(&tab.id) {
                        sources.push(GlobalSearchTabSource::Text {
                            tab_id: tab.id,
                            title: &tab.title,
                            path: tab.path.as_deref(),
                            text: ed.text_string(),
                        });
                    }
                }
                ViewerKind::Pdf => {
                    if let Some(doc) = tab.path.as_deref().and_then(|p| self.pdf_docs.get(p)) {
                        sources.push(GlobalSearchTabSource::Pdf {
                            tab_id: tab.id,
                            title: &tab.title,
                            path: tab.path.as_deref(),
                            page_order: &doc.page_order,
                            page_texts: &doc.page_texts,
                        });
                    }
                }
                _ => {}
            }
        }

        let gs = self
            .global_searches
            .entry(gs_tab_id)
            .or_insert_with(GlobalSearchState::new_focused);
        gs.run_search(&sources);
        if let Some(vh) = viewport_h {
            let max_s = (gs.total_height - vh.max(120.0)).max(0.0);
            gs.scroll_y = gs.scroll_y.clamp(0.0, max_s);
        }
    }

    pub fn global_search_next(&mut self, viewport_h: f32, cx: &mut Context<Self>) {
        if let Some(gs) = self.active_global_search_mut() {
            let total = gs.total_matches();
            if total == 0 {
                return;
            }
            gs.current_match = (gs.current_match + 1) % total;
            gs.scroll_to_current_match(viewport_h);
            cx.notify();
        }
    }

    pub fn global_search_prev(&mut self, viewport_h: f32, cx: &mut Context<Self>) {
        if let Some(gs) = self.active_global_search_mut() {
            let total = gs.total_matches();
            if total == 0 {
                return;
            }
            gs.current_match = if gs.current_match == 0 {
                total - 1
            } else {
                gs.current_match - 1
            };
            gs.scroll_to_current_match(viewport_h);
            cx.notify();
        }
    }

    pub fn global_search_toggle_case(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(gs) = self.active_global_search_mut() {
            gs.opts.case_sensitive = !gs.opts.case_sensitive;
            gs.excerpt_expansions.clear();
        }
        let vh = Self::viewport_h(window);
        self.recompute_global_search(Some(vh));
        cx.notify();
    }

    pub fn global_search_toggle_word(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(gs) = self.active_global_search_mut() {
            gs.opts.whole_word = !gs.opts.whole_word;
            gs.excerpt_expansions.clear();
        }
        let vh = Self::viewport_h(window);
        self.recompute_global_search(Some(vh));
        cx.notify();
    }

    pub fn global_search_toggle_regex(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(gs) = self.active_global_search_mut() {
            gs.opts.use_regex = !gs.opts.use_regex;
            gs.excerpt_expansions.clear();
        }
        let vh = Self::viewport_h(window);
        self.recompute_global_search(Some(vh));
        cx.notify();
    }

    pub fn global_search_toggle_collapse_all(&mut self, cx: &mut Context<Self>) {
        if let Some(gs) = self.active_global_search_mut() {
            gs.toggle_collapse_all();
            cx.notify();
        }
    }

    pub fn global_search_toggle_replace(&mut self, cx: &mut Context<Self>) {
        if let Some(gs) = self.active_global_search_mut() {
            gs.replace_open = !gs.replace_open;
            if gs.replace_open {
                gs.focused_field = Some(1);
            } else if gs.focused_field == Some(1) {
                gs.focused_field = Some(0);
            }
        }
        self.reset_caret_blink();
        cx.notify();
    }

    pub fn global_search_replace_current(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((loc, replacement)) = self.active_global_search().and_then(|gs| {
            let loc = gs.match_locs.get(gs.current_match).copied()?;
            Some((loc, gs.replace.clone()))
        }) else {
            return;
        };
        if loc.pdf_page.is_some() {
            return;
        }
        let rep_chars = replacement.chars().count();
        let mut modified = false;
        if let Some(ed) = self.editors.get_mut(&loc.tab_id) {
            let c0 = ed.byte_to_char(loc.byte_start);
            let c1 = ed.byte_to_char(loc.byte_end);
            ed.replace_char_range(c0, c1, &replacement, c0 + rep_chars, None);
            modified = true;
        }
        if modified {
            self.mark_tab_dirty(loc.tab_id);
            let vh = Self::viewport_h(window);
            self.recompute_global_search(Some(vh));
            if let Some(gs) = self.active_global_search_mut() {
                gs.scroll_to_current_match(vh);
            }
            cx.notify();
        }
    }

    pub fn global_search_replace_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((locs, replacement)) = self
            .active_global_search()
            .map(|gs| (gs.match_locs.clone(), gs.replace.clone()))
        else {
            return;
        };
        if locs.is_empty() {
            return;
        }
        // Group text matches by tab_id and replace in reverse byte order per tab.
        let mut by_tab: HashMap<usize, Vec<(usize, usize)>> = HashMap::new();
        for loc in locs {
            if loc.pdf_page.is_none() {
                by_tab
                    .entry(loc.tab_id)
                    .or_default()
                    .push((loc.byte_start, loc.byte_end));
            }
        }
        let rep_chars = replacement.chars().count();
        let mut modified_tabs = Vec::new();
        for (tab_id, mut ranges) in by_tab {
            ranges.sort_unstable_by(|a, b| b.0.cmp(&a.0));
            if let Some(ed) = self.editors.get_mut(&tab_id) {
                for (bs, be) in ranges {
                    let c0 = ed.byte_to_char(bs);
                    let c1 = ed.byte_to_char(be);
                    ed.replace_char_range(c0, c1, &replacement, c0 + rep_chars, None);
                }
                modified_tabs.push(tab_id);
            }
        }
        for tab_id in modified_tabs {
            self.mark_tab_dirty(tab_id);
        }
        let vh = Self::viewport_h(window);
        self.recompute_global_search(Some(vh));
        cx.notify();
    }

    pub fn global_search_toggle_collapse_file(
        &mut self,
        target_tab_id: usize,
        cx: &mut Context<Self>,
    ) {
        if let Some(gs) = self.active_global_search_mut() {
            gs.toggle_collapse_tab(target_tab_id);
            cx.notify();
        }
    }

    pub fn global_search_expand_excerpt(
        &mut self,
        target_tab_id: usize,
        excerpt_idx: usize,
        up: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        const EXPAND_STEP: usize = 5;
        if let Some(gs) = self.active_global_search_mut() {
            let entry = gs
                .excerpt_expansions
                .entry((target_tab_id, excerpt_idx))
                .or_insert((0, 0));
            if up {
                entry.0 += EXPAND_STEP;
            } else {
                entry.1 += EXPAND_STEP;
            }
        }
        let vh = Self::viewport_h(window);
        self.recompute_global_search(Some(vh));
        cx.notify();
    }

    pub fn global_search_jump_to_match(
        &mut self,
        target_tab_id: usize,
        byte_start: usize,
        byte_end: usize,
        pdf_page: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.tabs.iter().any(|t| t.id == target_tab_id) {
            return;
        }
        self.activate_tab(target_tab_id, cx);
        if let Some(page) = pdf_page {
            self.jump_to_pdf_page(page, window, cx);
            return;
        }
        let mut target_line = None;
        if let Some(ed) = self.editors.get_mut(&target_tab_id) {
            let c0 = ed.byte_to_char(byte_start);
            let c1 = ed.byte_to_char(byte_end);
            ed.select_char_range(c0, c1);
            target_line = Some(ed.char_to_line(c0));
        }
        if let Some(line) = target_line {
            let view_h = Self::viewport_h(window);
            self.scroll_offset = ((line as f32 * PREVIEW_LINE_HEIGHT * self.ui_scale) - view_h * 0.35).max(0.0);
        }
        self.reset_caret_blink();
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Jump the active editor cursor and viewport to a Typst compilation error's
    /// 0-based `(line, col)` location.
    pub(super) fn jump_to_typst_error(
        &mut self,
        line: usize,
        col: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut target_line = None;
        if let Some(ed) = self.active_editor_mut() {
            if ed.len_lines() > 0 {
                let l = line.min(ed.len_lines() - 1);
                let line_start = ed.line_start_char(l);
                let line_len = ed.line_char_len(l);
                let pos = line_start + col.min(line_len);
                ed.select_char_range(pos, pos);
                target_line = Some(l);
            }
        }
        if let Some(l) = target_line {
            let row_idx = self
                .cached_wrap
                .as_ref()
                .map(|w| w.rows.partition_point(|&(bl, _, _)| bl < l))
                .unwrap_or(l);
            let view_h = Self::viewport_h(window);
            let line_h = PREVIEW_LINE_HEIGHT * self.ui_scale;
            let max_scroll = self.scroll_max_for_geometry(view_h, 0.0);
            self.scroll_offset = ((row_idx as f32 * line_h) - view_h * 0.35).clamp(0.0, max_scroll);
        }
        self.reset_caret_blink();
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub fn global_search_open_current_match(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let loc = self
            .active_global_search()
            .and_then(|gs| gs.match_locs.get(gs.current_match).copied());
        if let Some(loc) = loc {
            self.global_search_jump_to_match(
                loc.tab_id,
                loc.byte_start,
                loc.byte_end,
                loc.pdf_page,
                window,
                cx,
            );
        }
    }

    pub fn scroll_global_search(&mut self, delta_y: f32, viewport_h: f32, cx: &mut Context<Self>) {
        let scale = self.ui_scale;
        if let Some(gs) = self.active_global_search_mut() {
            let max_s = (gs.total_height * scale - viewport_h.max(120.0)).max(0.0);
            let next = (gs.scroll_y - delta_y).clamp(0.0, max_s);
            if (next - gs.scroll_y).abs() > 0.1 {
                gs.scroll_y = next;
                cx.notify();
            }
        }
    }

    pub fn search_replace_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_is_pdf() {
            return;
        }
        let Some(m) = self.search_text_matches.get(self.search_current).copied() else {
            return;
        };
        let replacement = self.search_replace.clone();
        let rep_chars = replacement.chars().count();
        if let Some(ed) = self.active_editor_mut() {
            let c0 = ed.byte_to_char(m.start);
            let c1 = ed.byte_to_char(m.end);
            ed.replace_char_range(c0, c1, &replacement, c0 + rep_chars, None);
        }
        if let Some(tab) = self.tabs.get(self.active_tab) {
            self.mark_tab_dirty(tab.id);
        }
        self.recompute_search_matches(true, Some(window));
        cx.notify();
    }

    pub fn search_replace_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_is_pdf() || self.search_text_matches.is_empty() {
            return;
        }
        let matches = self.search_text_matches.clone();
        let replacement = self.search_replace.clone();
        let rep_chars = replacement.chars().count();
        if let Some(ed) = self.active_editor_mut() {
            for m in matches.into_iter().rev() {
                let c0 = ed.byte_to_char(m.start);
                let c1 = ed.byte_to_char(m.end);
                ed.replace_char_range(c0, c1, &replacement, c0 + rep_chars, None);
            }
        }
        if let Some(tab) = self.tabs.get(self.active_tab) {
            self.mark_tab_dirty(tab.id);
        }
        self.recompute_search_matches(true, Some(window));
        cx.notify();
    }

    pub fn set_md_font(&mut self, font: MarkdownFont, cx: &mut Context<Self>) {
        self.md_font = font;
        self.set_md_dropdown(None, cx);
        self.store.set("markdown.font", font.as_str());
        self.editor_version = self.editor_version.wrapping_add(1);
        cx.notify();
    }

    /// Track toolbar / sidebar button hover with warm-group instant scrubbing.
    ///
    /// First hover waits ~750ms before fading in and warming the group. While warm,
    /// hovering sibling buttons displays their tooltips immediately. Leaving a
    /// button starts a short grace period (for crossing gaps between buttons)
    /// before cooling down; leaving the bar or clicking a button cools immediately.
    pub fn set_toolbar_tooltip_hover(
        &mut self,
        id: Option<&'static str>,
        cx: &mut Context<Self>,
    ) {
        if let Some(target_id) = id {
            if self.toolbar_tooltip_suppressed == Some(target_id) {
                return;
            }
            if self.toolbar_tooltip_hover == Some(target_id) {
                return;
            }
            self.toolbar_tooltip_suppressed = None;
            self.toolbar_tooltip_hover = Some(target_id);
            self.toolbar_tooltip_gen = self.toolbar_tooltip_gen.wrapping_add(1);
            self.toolbar_tooltip_cool_gen = self.toolbar_tooltip_cool_gen.wrapping_add(1);
            let epoch = self.toolbar_tooltip_gen;

            if self.toolbar_tooltip_warm {
                self.toolbar_tooltip_display = Some(target_id);
                self.toolbar_tooltip_visible = Some(target_id);
                self.toolbar_tooltip_progress = 1.0;
                self.toolbar_tooltip_animating = false;
                cx.notify();
                return;
            }

            if self.toolbar_tooltip_visible.is_some() {
                self.toolbar_tooltip_visible = None;
                self.animate_toolbar_tooltip(cx);
            }

            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(750))
                    .await;
                let _ = this.update(cx, |root, cx| {
                    if root.toolbar_tooltip_gen == epoch
                        && root.toolbar_tooltip_hover == Some(target_id)
                        && root.toolbar_tooltip_suppressed != Some(target_id)
                    {
                        root.toolbar_tooltip_warm = true;
                        if root.toolbar_tooltip_display != Some(target_id) {
                            root.toolbar_tooltip_display = Some(target_id);
                            root.toolbar_tooltip_progress = 0.0;
                        }
                        root.toolbar_tooltip_visible = Some(target_id);
                        root.animate_toolbar_tooltip(cx);
                    }
                });
            })
            .detach();
        } else {
            self.toolbar_tooltip_suppressed = None;
            if self.toolbar_tooltip_hover.is_none() {
                return;
            }
            self.toolbar_tooltip_hover = None;
            self.toolbar_tooltip_gen = self.toolbar_tooltip_gen.wrapping_add(1);
            if self.toolbar_tooltip_visible.is_some() {
                self.toolbar_tooltip_visible = None;
                self.animate_toolbar_tooltip(cx);
            }
            if self.toolbar_tooltip_warm {
                self.toolbar_tooltip_cool_gen = self.toolbar_tooltip_cool_gen.wrapping_add(1);
                let cool_epoch = self.toolbar_tooltip_cool_gen;
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(250))
                        .await;
                    let _ = this.update(cx, |root, _| {
                        if root.toolbar_tooltip_cool_gen == cool_epoch
                            && root.toolbar_tooltip_hover.is_none()
                        {
                            root.toolbar_tooltip_warm = false;
                        }
                    });
                })
                .detach();
            }
        }
    }

    /// Clear hover state for a specific button when the cursor leaves it,
    /// without clobbering a sibling button that may have already received hover.
    pub fn clear_toolbar_tooltip_hover(
        &mut self,
        id: &'static str,
        cx: &mut Context<Self>,
    ) {
        if self.toolbar_tooltip_suppressed == Some(id) {
            self.toolbar_tooltip_suppressed = None;
        }
        if self.toolbar_tooltip_hover == Some(id) {
            self.set_toolbar_tooltip_hover(None, cx);
        }
    }

    /// Dismiss the tooltip when a button is clicked and suppress it for that
    /// button until the cursor moves off and back onto it.
    pub fn dismiss_toolbar_tooltip(
        &mut self,
        id: &'static str,
        cx: &mut Context<Self>,
    ) {
        self.toolbar_tooltip_hover = None;
        self.toolbar_tooltip_suppressed = Some(id);
        self.toolbar_tooltip_warm = false;
        self.toolbar_tooltip_gen = self.toolbar_tooltip_gen.wrapping_add(1);
        self.toolbar_tooltip_cool_gen = self.toolbar_tooltip_cool_gen.wrapping_add(1);
        self.toolbar_tooltip_visible = None;
        self.toolbar_tooltip_display = None;
        self.toolbar_tooltip_progress = 0.0;
        self.toolbar_tooltip_animating = false;
        cx.notify();
    }

    /// Cool down the warm tooltip group when the cursor leaves a toolbar or
    /// sidebar bottom bar.
    pub fn cool_toolbar_tooltip(&mut self, cx: &mut Context<Self>) {
        self.toolbar_tooltip_warm = false;
        self.toolbar_tooltip_hover = None;
        self.toolbar_tooltip_suppressed = None;
        self.toolbar_tooltip_gen = self.toolbar_tooltip_gen.wrapping_add(1);
        self.toolbar_tooltip_cool_gen = self.toolbar_tooltip_cool_gen.wrapping_add(1);
        if self.toolbar_tooltip_visible.is_some() {
            self.toolbar_tooltip_visible = None;
            self.animate_toolbar_tooltip(cx);
        }
    }

    fn animate_toolbar_tooltip(&mut self, cx: &mut Context<Self>) {
        if self.toolbar_tooltip_animating {
            cx.notify();
            return;
        }
        self.toolbar_tooltip_animating = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(12))
                    .await;
                let mut done = false;
                let alive = this
                    .update(cx, |root, cx| {
                        let target = if root.toolbar_tooltip_visible.is_some() {
                            1.0
                        } else {
                            0.0
                        };
                        let delta = target - root.toolbar_tooltip_progress;
                        if delta.abs() < 0.01 {
                            root.toolbar_tooltip_progress = target;
                            if target == 0.0 {
                                root.toolbar_tooltip_display = None;
                            }
                            root.toolbar_tooltip_animating = false;
                            done = true;
                        } else {
                            root.toolbar_tooltip_progress += delta * 0.30;
                        }
                        cx.notify();
                    })
                    .is_ok();
                if !alive || done {
                    break;
                }
            }
        })
        .detach();
    }

    /// Open or close a Markdown toolbar dropdown (`Some(0)` = font, `Some(1)` = heading)
    /// with the same smooth fade transition as the stroke editor popup.
    pub fn set_md_dropdown(&mut self, next: Option<u8>, cx: &mut Context<Self>) {
        if self.md_dropdown == next {
            return;
        }
        self.md_dropdown = next;
        if let Some(which) = next {
            if self.md_dropdown_display != Some(which) {
                self.md_dropdown_display = Some(which);
                self.md_dropdown_progress = 0.0;
            }
        }
        if self.md_dropdown_animating {
            cx.notify();
            return;
        }
        self.md_dropdown_animating = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(12))
                    .await;
                let mut done = false;
                let alive = this
                    .update(cx, |root, cx| {
                        let target = if root.md_dropdown.is_some() { 1.0 } else { 0.0 };
                        let delta = target - root.md_dropdown_progress;
                        if delta.abs() < 0.01 {
                            root.md_dropdown_progress = target;
                            if target == 0.0 {
                                root.md_dropdown_display = None;
                            }
                            root.md_dropdown_animating = false;
                            done = true;
                        } else {
                            root.md_dropdown_progress += delta * 0.30;
                        }
                        cx.notify();
                    })
                    .is_ok();
                if !alive || done {
                    break;
                }
            }
        })
        .detach();
    }

    pub fn set_wrap_text_files(&mut self, value: bool, cx: &mut Context<Self>) {
        let prev = self.wrap_text_files;
        self.wrap_text_files = value;
        self.store.set("editor.wrap_text_files", if value { "true" } else { "false" });
        self.animate_settings_toggle("wrap_text", prev, cx);
        cx.notify();
    }

    pub fn set_wrap_code_files(&mut self, value: bool, cx: &mut Context<Self>) {
        let prev = self.wrap_code_files;
        self.wrap_code_files = value;
        self.store.set("editor.wrap_code_files", if value { "true" } else { "false" });
        self.animate_settings_toggle("wrap_code", prev, cx);
        cx.notify();
    }

    pub fn set_line_numbers(&mut self, value: bool, cx: &mut Context<Self>) {
        let prev = self.line_numbers;
        self.line_numbers = value;
        self.store.set("editor.line_numbers", if value { "true" } else { "false" });
        self.animate_settings_toggle("line_numbers", prev, cx);
        cx.notify();
    }

    pub fn set_syntax_highlighting(&mut self, value: bool, cx: &mut Context<Self>) {
        let prev = self.syntax_highlighting;
        self.syntax_highlighting = value;
        self.store.set("editor.syntax_highlighting", if value { "true" } else { "false" });
        self.animate_settings_toggle("syntax_highlighting", prev, cx);
        cx.notify();
    }

    pub fn set_windows_open_with(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let prev = self.windows_open_with;
        self.windows_open_with = enabled;
        self.store.set("windows.open_with", if enabled { "enabled" } else { "disabled" });
        self.animate_settings_toggle("windows_open_with", prev, cx);
        let result = if enabled {
            crate::win_register::register_windows_open_with()
        } else {
            crate::win_register::unregister_windows_open_with()
        };
        match result {
            Ok(()) => self.set_status_message(if enabled {
                "Registered Peeklet in Windows \"Open with\""
            } else {
                "Removed Peeklet from Windows \"Open with\""
            }),
            Err(err) => self.set_status_message(err),
        }
        cx.notify();
    }

    /// Clear submenu, hover tracking, and hover tweens.
    fn reset_menu_state(&mut self) {
        self.active_menu = None;
        self.hovered_entry = None;
        self.fades.retain(|k, _| {
            !k.starts_with("menu-entry-") && !k.starts_with("submenu-")
        });
        self.fade_pending
            .retain(|k, _| !k.starts_with("menu-entry-") && !k.starts_with("submenu-"));
        self.fade_tween_active
            .retain(|k| !k.starts_with("menu-entry-") && !k.starts_with("submenu-"));
    }

    // Fades the menu icon between its idle and active styling.
    pub fn animate_icon(&mut self, opening: bool, cx: &mut Context<Self>) {
        let start = self.icon_animation;
        let end = if opening { 1.0 } else { 0.0 };
        cx.spawn(async move |this, cx| {
            let steps = 6;
            for i in 1..=steps {
                cx.background_executor()
                    .timer(Duration::from_millis(12))
                    .await;
                let _ = this.update(cx, |root, cx| {
                    root.icon_animation = start + (end - start) * (i as f32 / steps as f32);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn start_image_zoom_animation(&mut self, cx: &mut Context<Self>) {
        if self.image_zoom_tween_active {
            return;
        }
        self.image_zoom_tween_active = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(12))
                    .await;
                let mut done = false;
                let _ = this.update(cx, |root, cx| {
                    let zoom_delta = root.image_zoom_target - root.image_zoom;
                    let pan_x_delta = root.image_pan_target.0 - root.image_pan.0;
                    let pan_y_delta = root.image_pan_target.1 - root.image_pan.1;
                    if zoom_delta.abs() < 0.001
                        && pan_x_delta.abs() < 0.05
                        && pan_y_delta.abs() < 0.05
                    {
                        root.image_zoom = root.image_zoom_target;
                        root.image_pan = root.image_pan_target;
                        root.image_zoom_tween_active = false;
                        done = true;
                    } else {
                        // Exponential easing keeps the motion smooth while
                        // still allowing rapid wheel input to retarget it.
                        root.image_zoom += zoom_delta * 0.24;
                        root.image_pan.0 += pan_x_delta * 0.24;
                        root.image_pan.1 += pan_y_delta * 0.24;
                    }
                    cx.notify();
                });
                if done {
                    break;
                }
            }
        })
        .detach();
    }

    pub fn start_menu_animation(&mut self, cx: &mut Context<Self>) {
        self.menu_animation = 0.0;
        cx.spawn(async move |this, cx| {
            let steps = 6;
            for i in 1..=steps {
                cx.background_executor()
                    .timer(Duration::from_millis(12))
                    .await;
                let _ = this.update(cx, |root, cx| {
                    root.menu_animation = i as f32 / steps as f32;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn close_menu(&mut self, cx: &mut Context<Self>) {
        if !self.menu_open {
            return;
        }
        self.menu_open = false;
        self.reset_menu_state();
        self.menu_animation = 0.0;
        self.animate_icon(false, cx);
        cx.notify();
    }

    pub fn set_active_menu(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        if self.active_menu == index {
            return;
        }
        self.active_menu = index;
        cx.notify();
    }

    // ----- hover fades -----

    pub fn fade(&self, key: &str) -> f32 {
        self.fades.get(key).copied().unwrap_or(0.0)
    }

    pub fn fade_or(&self, key: &str, default: f32) -> f32 {
        self.fades.get(key).copied().unwrap_or(default)
    }

    pub fn seed_fade(&mut self, key: &str, value: f32) {
        self.fades.entry(key.to_string()).or_insert(value);
    }

    /// Immediately reset all fade tweens whose key starts with `prefix`.
    /// Prevents sticky hover highlights when a menu or sidebar panel unmounts
    /// before GPUI delivers `on_hover(false)`.
    pub fn clear_fades_with_prefix(&mut self, prefix: &str) {
        self.fades.retain(|k, _| !k.starts_with(prefix));
        self.fade_pending.retain(|k, _| !k.starts_with(prefix));
    }

    pub fn clear_bookmark_hover(&mut self) {
        self.hovered_bookmark_row = None;
        self.hovered_bookmark_btn = None;
        self.clear_fades_with_prefix("bookmark-");
    }

    // Tweens a named fade toward the target (0 or 1). A single ticker per
    // key eases exponentially toward whatever the pending target is, so
    // rapid hover in/out never fights itself.
    pub fn animate_fade(&mut self, key: &str, target: f32, cx: &mut Context<Self>) {
        self.fade_pending.insert(key.to_string(), target);
        if !self.fade_tween_active.insert(key.to_string()) {
            return;
        }
        let key_owned = key.to_string();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(12))
                    .await;
                let mut done = false;
                let _ = this.update(cx, |root, cx| {
                    if let Some(&target) = root.fade_pending.get(&key_owned) {
                        let cur = root.fade(&key_owned);
                        let next = cur + (target - cur) * 0.4;
                        if (next - target).abs() < 0.01 {
                            root.fades.insert(key_owned.clone(), target);
                            done = true;
                        } else {
                            root.fades.insert(key_owned.clone(), next);
                        }
                        cx.notify();
                    } else {
                        done = true;
                    }
                });
                if !done {
                    continue;
                }
                let _ = this.update(cx, |root, _| {
                    root.fade_pending.remove(&key_owned);
                    root.fade_tween_active.remove(&key_owned);
                });
                break;
            }
        })
        .detach();
    }

    pub fn set_hovered_tab(&mut self, id: Option<usize>, cx: &mut Context<Self>) {
        if self.hovered_tab != id {
            self.hovered_tab = id;
            cx.notify();
        }
    }

    pub fn clear_hovered_tab(&mut self, id: usize, cx: &mut Context<Self>) {
        if self.hovered_tab == Some(id) {
            self.hovered_tab = None;
            cx.notify();
        }
    }

    pub fn tab_width_of(&self, tab_id: usize) -> f32 {
        self.tab_widths
            .borrow()
            .get(&tab_id)
            .copied()
            .unwrap_or(TAB_FALLBACK_WIDTH)
    }

    pub fn total_tabs_width(&self) -> f32 {
        let map = self.tab_widths.borrow();
        self.tabs
            .iter()
            .map(|t| map.get(&t.id).copied().unwrap_or(TAB_FALLBACK_WIDTH))
            .sum::<f32>()
            + 16.0
    }

    pub fn max_tab_scroll(&self, viewport_w: f32) -> f32 {
        (self.total_tabs_width() - viewport_w).max(0.0)
    }

    pub fn scroll_tabs(&mut self, delta: f32, viewport_w: f32, cx: &mut Context<Self>) {
        let max = self.max_tab_scroll(viewport_w);
        let next = (self.tab_scroll_offset + delta).clamp(0.0, max);
        if (next - self.tab_scroll_offset).abs() > 0.01 {
            self.tab_scroll_offset = next;
            cx.notify();
        }
    }

    pub fn ensure_tab_visible(&mut self, idx: usize, viewport_w: f32) {
        let map = self.tab_widths.borrow();
        let left: f32 = self
            .tabs
            .iter()
            .take(idx)
            .map(|t| map.get(&t.id).copied().unwrap_or(TAB_FALLBACK_WIDTH))
            .sum();
        let w = self
            .tabs
            .get(idx)
            .and_then(|t| map.get(&t.id).copied())
            .unwrap_or(TAB_FALLBACK_WIDTH);
        drop(map);
        let right = left + w + 16.0;
        let max = self.max_tab_scroll(viewport_w);
        if left < self.tab_scroll_offset {
            self.tab_scroll_offset = left.clamp(0.0, max);
        } else if right > self.tab_scroll_offset + viewport_w {
            self.tab_scroll_offset = (right - viewport_w).clamp(0.0, max);
        }
    }

    /// On startup, if the active tab sits past the horizontal midpoint of the
    /// visible tab bar, scroll so the active tab is centered in the visible
    /// strip (clamped to `[0, max_scroll]`). Otherwise stay at `0.0`.
    pub fn center_active_tab_if_past_middle(&mut self, viewport_w: f32) {
        if self.tabs.is_empty() || viewport_w <= 1.0 {
            self.tab_scroll_offset = 0.0;
            return;
        }
        let idx = self.active_tab.min(self.tabs.len() - 1);
        let map = self.tab_widths.borrow();
        let left: f32 = 8.0
            + self
                .tabs
                .iter()
                .take(idx)
                .map(|t| map.get(&t.id).copied().unwrap_or(TAB_FALLBACK_WIDTH))
                .sum::<f32>();
        let w = self
            .tabs
            .get(idx)
            .and_then(|t| map.get(&t.id).copied())
            .unwrap_or(TAB_FALLBACK_WIDTH);
        drop(map);
        let tab_center = left + w * 0.5;
        let max = self.max_tab_scroll(viewport_w);
        if tab_center > viewport_w * 0.5 && max > 0.0 {
            self.tab_scroll_offset = (tab_center - viewport_w * 0.5).clamp(0.0, max);
        } else {
            self.tab_scroll_offset = 0.0;
        }
    }

    pub fn cycle_tab(&mut self, dir: isize, window: &mut Window, cx: &mut Context<Self>) {
        let n = self.tabs.len();
        if n <= 1 {
            return;
        }
        let next = (self.active_tab as isize + dir).rem_euclid(n as isize) as usize;
        let tab_id = self.tabs[next].id;
        self.activate_tab(tab_id, cx);
        let measured = self.tab_viewport_width.get();
        let tab_vp = if measured > 1.0 {
            measured
        } else {
            (window.viewport_size().width.as_f32() - 380.0).max(160.0)
        };
        self.ensure_tab_visible(next, tab_vp);
        cx.notify();
    }

    pub fn begin_tab_scroll(&mut self, x: f32) {
        self.tab_scroll_drag = Some((x, self.tab_scroll_offset));
    }

    pub fn update_tab_scroll(&mut self, x: f32, viewport_w: f32, cx: &mut Context<Self>) {
        let Some((start_x, start_offset)) = self.tab_scroll_drag else { return };
        let max = self.max_tab_scroll(viewport_w);
        self.tab_scroll_offset = (start_offset + start_x - x).clamp(0.0, max);
        cx.notify();
    }

    pub fn end_tab_scroll(&mut self, cx: &mut Context<Self>) {
        if self.tab_scroll_drag.take().is_some() {
            cx.notify();
        }
    }

    pub fn begin_tab_reorder(&mut self, tab_id: usize, x: f32, cx: &mut Context<Self>) {
        self.tab_reorder = Some(TabReorderDrag {
            tab_id,
            origin_x: x,
            offset_x: 0.0,
            active: false,
        });
        cx.notify();
    }

    pub fn update_tab_reorder(&mut self, x: f32, cx: &mut Context<Self>) {
        let Some(mut drag) = self.tab_reorder else {
            return;
        };
        let dx = x - drag.origin_x;
        if !drag.active {
            if dx.abs() < 6.0 {
                return;
            }
            drag.active = true;
        }
        drag.offset_x = dx;

        let Some(mut idx) = self.tabs.iter().position(|t| t.id == drag.tab_id) else {
            self.tab_reorder = None;
            return;
        };
        let dragged_pinned = self.tabs[idx].pinned;
        let dragged_w = self.tab_width_of(drag.tab_id);
        let mut swapped = false;
        while idx + 1 < self.tabs.len() {
            if self.tabs[idx + 1].pinned != dragged_pinned {
                break;
            }
            let neighbor_id = self.tabs[idx + 1].id;
            let neighbor_w = self.tab_width_of(neighbor_id);
            if drag.offset_x <= neighbor_w * 0.5 {
                break;
            }
            self.tabs.swap(idx, idx + 1);
            if self.active_tab == idx {
                self.active_tab = idx + 1;
            } else if self.active_tab == idx + 1 {
                self.active_tab = idx;
            }
            *self.tab_slide_offsets.entry(neighbor_id).or_insert(0.0) += dragged_w;
            drag.origin_x += neighbor_w;
            drag.offset_x -= neighbor_w;
            idx += 1;
            swapped = true;
        }
        while idx > 0 {
            if self.tabs[idx - 1].pinned != dragged_pinned {
                break;
            }
            let neighbor_id = self.tabs[idx - 1].id;
            let neighbor_w = self.tab_width_of(neighbor_id);
            if drag.offset_x >= -neighbor_w * 0.5 {
                break;
            }
            self.tabs.swap(idx, idx - 1);
            if self.active_tab == idx {
                self.active_tab = idx - 1;
            } else if self.active_tab == idx - 1 {
                self.active_tab = idx;
            }
            *self.tab_slide_offsets.entry(neighbor_id).or_insert(0.0) -= dragged_w;
            drag.origin_x -= neighbor_w;
            drag.offset_x += neighbor_w;
            idx -= 1;
            swapped = true;
        }
        self.tab_reorder = Some(drag);
        if swapped {
            self.save_layout();
            self.animate_tab_slides(cx);
        }
        cx.notify();
    }

    pub fn end_tab_reorder(&mut self, cx: &mut Context<Self>) {
        if let Some(drag) = self.tab_reorder.take() {
            if !drag.active {
                // Click-and-release without dragging: activate the tab now.
                self.activate_tab(drag.tab_id, cx);
            } else if drag.offset_x.abs() > 0.5 {
                // Released after dragging: smoothly slide into the new slot
                // without changing which tab is active.
                *self.tab_slide_offsets.entry(drag.tab_id).or_insert(0.0) += drag.offset_x;
                self.animate_tab_slides(cx);
            }
            cx.notify();
        }
    }

    fn animate_tab_slides(&mut self, cx: &mut Context<Self>) {
        if self.tab_slide_animating {
            return;
        }
        self.tab_slide_animating = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(12))
                    .await;
                let mut done = false;
                let alive = this
                    .update(cx, |root, cx| {
                        root.tab_slide_offsets.retain(|_, v| {
                            *v *= 0.70;
                            v.abs() >= 0.4
                        });
                        if root.tab_slide_offsets.is_empty() {
                            root.tab_slide_animating = false;
                            done = true;
                        }
                        cx.notify();
                    })
                    .is_ok();
                if !alive || done {
                    break;
                }
            }
        })
        .detach();
    }

    // ----- panels -----

    fn animate_left_sidebar(&mut self, target: f32, cx: &mut Context<Self>) {
        self.left_sidebar_target = target;
        if self.left_sidebar_animating {
            return;
        }
        self.left_sidebar_animating = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(12))
                    .await;
                let mut done = false;
                let _ = this.update(cx, |root, cx| {
                    let target = root.left_sidebar_target;
                    let delta = target - root.left_sidebar_progress;
                    if delta.abs() < 0.01 {
                        root.left_sidebar_progress = target;
                        root.left_sidebar_animating = false;
                        if target == 0.0 {
                            root.visible_left = None;
                        }
                        done = true;
                    } else {
                        root.left_sidebar_progress += delta * 0.28;
                    }
                    cx.notify();
                });
                if done {
                    break;
                }
            }
        })
        .detach();
    }

    pub fn toggle_panel(&mut self, kind: PanelKind, cx: &mut Context<Self>) {
        match Self::dock_of(kind) {
            DockSide::Left => {
                if self.visible_left.is_some() && self.left_sidebar_target >= 1.0 {
                    self.animate_left_sidebar(0.0, cx);
                } else {
                    let target = self
                        .tabs
                        .get(self.active_tab)
                        .and_then(|t| self.tab_sidebar_panels.get(&t.id).copied())
                        .filter(|&p| {
                            (p != PanelKind::PdfPages || self.active_is_pdf())
                                && (p != PanelKind::CameraRaw || self.active_is_image())
                                && (p != PanelKind::ColorPalette
                                    || self.active_is_image()
                                    || !self.color_palettes.is_empty())
                        })
                        .unwrap_or_else(|| self.default_sidebar_panel_for_active_tab());
                    self.visible_left = Some(target);
                    let idx = self.sidebar_panel_index(Some(target));
                    self.sidebar_toggle_pos = idx;
                    self.sidebar_toggle_target = idx;
                    if let Some(tab) = self.tabs.get(self.active_tab) {
                        self.tab_sidebar_panels.insert(tab.id, target);
                    }
                    self.animate_left_sidebar(1.0, cx);
                }
            }
            DockSide::Right => {
                self.visible_right =
                    if self.visible_right == Some(kind) { None } else { Some(kind) };
            }
        }
        self.save_layout();
        cx.notify();
    }

    fn sidebar_panel_index(&self, kind: Option<PanelKind>) -> f32 {
        match kind {
            Some(PanelKind::Bookmarks) => 1.0,
            Some(PanelKind::History) => 2.0,
            Some(PanelKind::PdfPages) | Some(PanelKind::CameraRaw) => 3.0,
            Some(PanelKind::ColorPalette) => {
                if self.active_is_image() || self.active_is_pdf() {
                    4.0
                } else {
                    3.0
                }
            }
            _ => 0.0,
        }
    }

    fn animate_sidebar_toggle(&mut self, target: f32, cx: &mut Context<Self>) {
        self.sidebar_toggle_target = target;
        if (self.sidebar_toggle_pos - target).abs() < 0.001 {
            self.sidebar_toggle_pos = target;
            return;
        }
        if self.sidebar_toggle_animating {
            cx.notify();
            return;
        }
        self.sidebar_toggle_animating = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(12))
                    .await;
                let mut done = false;
                let alive = this
                    .update(cx, |root, cx| {
                        let delta = root.sidebar_toggle_target - root.sidebar_toggle_pos;
                        if delta.abs() < 0.005 {
                            root.sidebar_toggle_pos = root.sidebar_toggle_target;
                            root.sidebar_toggle_animating = false;
                            done = true;
                        } else {
                            root.sidebar_toggle_pos += delta * 0.28;
                        }
                        cx.notify();
                    })
                    .is_ok();
                if !alive || done {
                    break;
                }
            }
        })
        .detach();
    }

    /// Switch the sidebar to `kind` (opening the sidebar if currently closed),
    /// without collapsing it if `kind` is already active.
    pub fn select_sidebar_panel(&mut self, kind: PanelKind, cx: &mut Context<Self>) {
        self.clear_bookmark_hover();
        match Self::dock_of(kind) {
            DockSide::Left => {
                self.visible_left = Some(kind);
                if let Some(tab) = self.tabs.get(self.active_tab) {
                    self.tab_sidebar_panels.insert(tab.id, kind);
                }
                let target_idx = self.sidebar_panel_index(Some(kind));
                self.animate_sidebar_toggle(target_idx, cx);
                if self.left_sidebar_target < 1.0 {
                    self.animate_left_sidebar(1.0, cx);
                }
            }
            DockSide::Right => {
                self.visible_right = Some(kind);
            }
        }
        self.save_layout();
        cx.notify();
    }

    pub(crate) fn panel_visible(&self, kind: PanelKind) -> bool {
        match Self::dock_of(kind) {
            DockSide::Left => self.visible_left == Some(kind),
            DockSide::Right => self.visible_right == Some(kind),
        }
    }

    pub(crate) fn active_is_pdf(&self) -> bool {
        self.tabs
            .get(self.active_tab)
            .and_then(|tab| tab.path.as_deref())
            .is_some_and(|path| viewer_kind(Some(path)) == ViewerKind::Pdf)
    }

    pub(crate) fn active_is_image(&self) -> bool {
        self.tabs
            .get(self.active_tab)
            .and_then(|tab| tab.path.as_deref())
            .is_some_and(|path| viewer_kind(Some(path)) == ViewerKind::Image)
    }

    pub(crate) fn active_is_markdown(&self) -> bool {
        self.tabs
            .get(self.active_tab)
            .and_then(|tab| tab.path.as_deref())
            .is_some_and(markdown::is_markdown_path)
    }

    pub fn toggle_markdown_mode(&mut self, target: MarkdownViewMode, cx: &mut Context<Self>) {
        self.markdown_mode = if self.markdown_mode == target {
            MarkdownViewMode::Plain
        } else {
            target
        };
        self.set_md_dropdown(None, cx);
        self.cached_wrap_key = (usize::MAX, 0, 0);
        cx.notify();
    }

    /// Heading level (`1..=6`) on the active cursor line, or `0` for paragraph.
    pub(crate) fn active_markdown_heading_level(&self) -> usize {
        let Some(tab) = self.tabs.get(self.active_tab) else {
            return 0;
        };
        let Some(ed) = self.editors.get(&tab.id) else {
            return 0;
        };
        let (line_no, _) = ed.cursor_line_col();
        if line_no >= ed.len_lines() {
            return 0;
        }
        let line = ed.line_text(line_no);
        let trimmed = line.trim_start();
        let level = trimmed.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&level)
            && (level == trimmed.len() || trimmed.as_bytes()[level] == b' ')
        {
            level
        } else {
            0
        }
    }

    pub(super) fn finish_md_edit(&mut self, cx: &mut Context<Self>) {
        self.reset_caret_blink();
        self.editor_version = self.editor_version.wrapping_add(1);
        if let Some(tab) = self.tabs.get(self.active_tab) {
            self.mark_tab_dirty(tab.id);
        }
        cx.notify();
    }

    /// Remove strokes (or parts of them) near the given image-space point.
    pub fn erase_image_strokes(&mut self, path: &str, point: (f32, f32), radius: f32) {
        let removed = match self.image_strokes.get_mut(path) {
            Some(strokes) => ink::erase(Rc::make_mut(strokes), point.0, point.1, radius),
            None => Vec::new(),
        };
        if removed.is_empty() {
            return;
        }
        // The whole drag is one undo step, so hold on to what it removed.
        self.image_erased.extend(removed);
        self.invalidate_image_ink_cache();
        self.sync_image_dirty(path);
    }

    /// Start an annotation stroke (or an eraser pass) at an image-space point.
    pub fn begin_ink_stroke(
        &mut self,
        path: &str,
        x: f32,
        y: f32,
        pen_width: f32,
        hl_width: f32,
        eraser_radius: f32,
    ) {
        // A previous drag that never got its mouse-up still has to be
        // recorded, otherwise its change would be lost from the history.
        self.flush_erased(path);
        let tool = self.image_toolbar_tool as u8;
        match tool {
            ink::TOOL_PEN | ink::TOOL_HIGHLIGHTER => {
                let width = if tool == ink::TOOL_PEN {
                    pen_width
                } else {
                    hl_width
                };
                self.image_drawing = true;
                self.image_ink_path = path.to_string();
                let color = self.ink_color(tool);
                self.image_current_stroke =
                    Some(InkStroke::new(tool, color, width, vec![(x, y)]));
            }
            ink::TOOL_ERASER => {
                self.image_drawing = true;
                self.image_ink_path = path.to_string();
                self.image_current_stroke = None;
                self.erase_image_strokes(path, (x, y), eraser_radius);
            }
            _ => {}
        }
    }

    /// Extend the stroke in progress to an image-space point.
    pub fn extend_ink_stroke(&mut self, x: f32, y: f32, eraser_radius: f32) -> bool {
        if !self.image_drawing {
            return false;
        }
        if self.image_toolbar_tool as u8 == ink::TOOL_ERASER {
            let path = self.image_ink_path.clone();
            let before = self.image_erased.len();
            self.erase_image_strokes(&path, (x, y), eraser_radius);
            return self.image_erased.len() != before;
        }
        if let Some(stroke) = &mut self.image_current_stroke {
            // Ignore samples that are too close together; they add nothing but
            // path vertices. The spacing is fixed in screen terms so the
            // smoothing is the same at every zoom level.
            let min_dist = (1.5 / self.image_fit).max(0.05);
            let too_close = match stroke.points.last() {
                Some((lx, ly)) => {
                    let dx = x - lx;
                    let dy = y - ly;
                    (dx * dx + dy * dy).sqrt() < min_dist
                }
                None => false,
            };
            if !too_close {
                stroke.points.push((x, y));
                return true;
            }
        }
        false
    }

    /// Finish the stroke in progress and store it.
    pub fn end_ink_stroke(&mut self) {
        self.image_drawing = false;
        let path = std::mem::take(&mut self.image_ink_path);
        if let Some(stroke) = self.image_current_stroke.take() {
            if stroke.points.len() >= 2 {
                let strokes = Rc::make_mut(self.image_strokes.entry(path.clone()).or_default());
                let index = strokes.len();
                strokes.push(stroke.clone());
                self.invalidate_image_ink_cache();
                self.image_history
                    .entry(path.clone())
                    .or_default()
                    .push_added(index, stroke);
                // Annotations are unsaved work, so the tab gets a dirty mark.
                self.mark_path_dirty(&path);
            }
        }
        // The eraser collects what it removed over the whole drag; that is
        // one undo step.
        self.flush_erased(&path);
    }

    /// Record the strokes the eraser removed during the current drag.
    fn flush_erased(&mut self, path: &str) {
        if self.image_erased.is_empty() {
            return;
        }
        let removed = std::mem::take(&mut self.image_erased);
        self.image_history
            .entry(path.to_string())
            .or_default()
            .push_removed(removed);
        self.sync_image_dirty(path);
    }

    /// Mark the tab that shows the file at `path` as having unsaved changes.
    fn mark_path_dirty(&mut self, path: &str) {
        if let Some(tab) = self.tabs.iter().find(|t| t.path.as_deref() == Some(path)) {
            let id = tab.id;
            self.dirty_tabs.insert(id);
        }
    }

    pub(crate) fn pdf_page_assets(
        &self,
    ) -> (Vec<(usize, Option<Arc<gpui::RenderImage>>, f32, f32)>, usize) {
        self.tabs
            .get(self.active_tab)
            .and_then(|tab| tab.path.as_deref())
            .and_then(|path| self.pdf_docs.get(path))
            .map(|doc| {
                let pages = doc
                    .page_order
                    .iter()
                    .copied()
                    .map(|src_idx| {
                        let (w, h) = doc.page_sizes.get(src_idx).copied().unwrap_or((612.0, 792.0));
                        let img = doc
                            .thumbnails
                            .get(src_idx)
                            .and_then(|p| p.as_ref().map(|r| r.image.clone()))
                            .or_else(|| doc.pages.get(&src_idx).map(|r| r.image.clone()));
                        (src_idx, img, w, h)
                    })
                    .collect();
                (pages, doc.active_page)
            })
            .unwrap_or_else(|| (Vec::new(), 0))
    }

    pub fn active_tab_path(&self) -> Option<&str> {
        self.tabs
            .get(self.active_tab)
            .and_then(|tab| tab.path.as_deref())
    }

    fn rebuild_project_entries(&mut self) {
        fn collect(
            root: &RootView,
            dir: &std::path::Path,
            depth: usize,
            ancestors: &[bool],
            out: &mut Vec<ProjectEntry>,
        ) {
            if depth >= 8 {
                return;
            }
            let Ok(read_dir) = std::fs::read_dir(dir) else {
                return;
            };
            let mut entries: Vec<_> = read_dir
                .filter_map(Result::ok)
                .filter(|entry| {
                    let name = entry.file_name();
                    let name = name.to_string_lossy();
                    !name.starts_with('.') && !matches!(name.as_ref(), "target" | "node_modules")
                })
                .collect();
            entries.sort_by_key(|entry| {
                let is_file = entry.file_type().map(|kind| !kind.is_dir()).unwrap_or(true);
                (is_file, entry.file_name())
            });
            let total = entries.len();
            for (idx, entry) in entries.into_iter().enumerate() {
                let path = entry.path();
                let is_dir = entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false);
                let is_last = idx + 1 == total;
                let is_expanded = is_dir && root.project_expanded.contains(&path);
                let my_idx = out.len();
                out.push(ProjectEntry {
                    name: entry.file_name().to_string_lossy().into_owned(),
                    path: path.clone(),
                    is_dir,
                    is_expanded,
                    has_visible_children: false,
                    depth,
                    is_last,
                    ancestor_has_next: ancestors.to_vec(),
                });
                if is_expanded {
                    let before = out.len();
                    let mut next_ancestors = ancestors.to_vec();
                    if depth >= 1 {
                        next_ancestors.push(!is_last);
                    }
                    collect(root, &path, depth + 1, &next_ancestors, out);
                    out[my_idx].has_visible_children = out.len() > before;
                }
            }
        }
        let mut entries = Vec::new();
        if let Some(project_root) = &self.project_root {
            collect(self, project_root, 0, &[], &mut entries);
        }
        self.cached_project_entries = Rc::new(entries);
    }

    pub fn project_entries(&self) -> Rc<Vec<ProjectEntry>> {
        self.cached_project_entries.clone()
    }

    pub fn project_root_name(&self) -> Option<String> {
        self.project_root.as_ref()?.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty())
            .or_else(|| self.project_root.as_ref().map(|path| path.display().to_string()))
    }

    pub fn set_project_folder(&mut self, path: std::path::PathBuf, cx: &mut Context<Self>) {
        self.store.set("project.root", &path.to_string_lossy());
        self.project_root = Some(path.clone());
        self.project_expanded.clear();
        self.project_expanded.insert(path);
        self.rebuild_project_entries();
        self.select_sidebar_panel(PanelKind::Files, cx);
    }

    pub fn toggle_project_folder(&mut self, path: std::path::PathBuf, cx: &mut Context<Self>) {
        if !self.project_expanded.insert(path.clone()) {
            self.project_expanded.remove(&path);
        }
        self.rebuild_project_entries();
        cx.notify();
    }

    pub fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        crate::theme::toggle(cx);
        let mode = match crate::theme::mode(cx) {
            crate::theme::ThemeMode::Light => "light",
            crate::theme::ThemeMode::Dark => "dark",
        };
        self.store.set("theme.mode", mode);
        cx.notify();
    }

    // ----- files -----

    /// Open a path in a tab (or activate its existing tab if already open).
    pub fn open_file_path(&mut self, path: String, cx: &mut Context<Self>) {
        // Deduplicate: if this path is already open in a tab, activate it.
        if let Some(existing) = self.tabs.iter().find(|t| {
            t.path.as_deref().is_some_and(|p| {
                if cfg!(target_os = "windows") {
                    p.eq_ignore_ascii_case(&path)
                } else {
                    p == path
                }
            })
        }) {
            let id = existing.id;
            self.activate_tab(id, cx);
            return;
        }
        // Replace a lone Welcome placeholder tab cleanly.
        if self.tabs.len() == 1 && self.tabs[0].title == "Welcome" && self.tabs[0].path.is_none() {
            self.tabs.clear();
        }
        let title = std::path::Path::new(&path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.clone());
        let content = match viewer_kind(Some(&path)) {
            ViewerKind::Text | ViewerKind::Csv | ViewerKind::Svg => {
                std::fs::read_to_string(&path).unwrap_or_default()
            }
            _ => String::new(),
        };
        self.recent_files.retain(|p| p != &path);
        self.recent_files.insert(0, path.clone());
        self.recent_files.truncate(12);
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        let pinned_count = self.tabs.iter().filter(|t| t.pinned).count();
        let insert_idx = if self.tabs.is_empty() {
            0
        } else {
            (self.active_tab + 1).max(pinned_count).min(self.tabs.len())
        };
        if viewer_kind(Some(&path)) == ViewerKind::Text {
            self.history.record_external_if_changed(&path, &content);
        }
        self.tabs.insert(insert_idx, Tab { id, title, path: Some(path), pinned: false });
        self.active_tab = insert_idx;
        self.image_zoom = 1.0;
        self.image_zoom_target = 1.0;
        self.image_pan = (0.0, 0.0);
        self.image_pan_target = (0.0, 0.0);
        self.image_drag = None;
        self.editors
            .entry(id)
            .or_insert_with(EditorState::new)
            .set_text(&content);
        self.saved_text_hash
            .insert(id, crate::editor::fingerprint_str(&content));
        self.scroll_offset = 0.0;
        self.sync_sidebar_for_active_tab();
        self.save_layout();
        cx.notify();
    }

    fn mark_tab_dirty(&mut self, tab_id: usize) {
        self.editor_version = self.editor_version.wrapping_add(1);
        let Some(tab) = self.tabs.iter().find(|t| t.id == tab_id) else {
            return;
        };
        if tab.path.is_none() {
            return;
        }
        let is_dirty = match (self.editors.get(&tab_id), self.saved_text_hash.get(&tab_id)) {
            (Some(ed), Some(&saved)) => ed.content_fingerprint() != saved,
            _ => true,
        };
        if is_dirty {
            self.dirty_tabs.insert(tab_id);
        } else {
            self.dirty_tabs.remove(&tab_id);
        }
    }

    /// The colour an ink tool draws with.
    pub fn ink_color(&self, tool: u8) -> u32 {
        match tool {
            ink::TOOL_HIGHLIGHTER => self.ink_highlighter_color,
            _ => self.ink_pen_color,
        }
    }

    /// The width an ink tool draws with, in screen pixels at the fit zoom.
    pub fn ink_size(&self, tool: u8) -> f32 {
        match tool {
            ink::TOOL_HIGHLIGHTER => self.ink_highlighter_size,
            _ => self.ink_pen_size,
        }
    }

    /// Pick the colour of an ink tool and remember it.
    pub fn set_ink_color(&mut self, tool: u8, color: u32) {
        match tool {
            ink::TOOL_HIGHLIGHTER => {
                self.ink_highlighter_color = color;
                self.store.set("ink.highlighter.color", &color.to_string());
            }
            ink::TOOL_PEN => {
                self.ink_pen_color = color;
                self.store.set("ink.pen.color", &color.to_string());
            }
            _ => {}
        }
    }

    /// Open or close the ink colour/thickness popup with a smooth transition.
    pub fn set_ink_popup(&mut self, next: Option<u8>, cx: &mut Context<Self>) {
        if self.ink_popup == next {
            return;
        }
        self.ink_popup = next;
        if let Some(tool) = next {
            let current_size = self.ink_size(tool);
            self.ink_handle = current_size;
            self.ink_handle_target = current_size;
            if self.ink_popup_display != Some(tool) {
                self.ink_popup_display = Some(tool);
                self.ink_popup_progress = 0.0;
            }
        } else {
            self.ink_slider_dragging = false;
        }
        if self.ink_popup_animating {
            cx.notify();
            return;
        }
        self.ink_popup_animating = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(12))
                    .await;
                let mut done = false;
                let alive = this
                    .update(cx, |root, cx| {
                        let target = if root.ink_popup.is_some() { 1.0 } else { 0.0 };
                        let delta = target - root.ink_popup_progress;
                        if delta.abs() < 0.01 {
                            root.ink_popup_progress = target;
                            if target == 0.0 {
                                root.ink_popup_display = None;
                            }
                            root.ink_popup_animating = false;
                            done = true;
                        } else {
                            root.ink_popup_progress += delta * 0.30;
                        }
                        cx.notify();
                    })
                    .is_ok();
                if !alive || done {
                    break;
                }
            }
        })
        .detach();
    }

    /// Update the thickness while actively dragging the slider (tracks the
    /// magnetically-pulled pointer position directly without lag).
    pub fn drag_ink_size(&mut self, tool: u8, size: f32) {
        let size = size.clamp(INK_SIZE_MIN, INK_SIZE_MAX);
        self.ink_handle = size;
        self.ink_handle_target = size;
        match tool {
            ink::TOOL_HIGHLIGHTER => self.ink_highlighter_size = size,
            ink::TOOL_PEN => self.ink_pen_size = size,
            _ => {}
        }
    }

    /// Release the thickness slider and smoothly ease it to the nearest
    /// integer pixel tick.
    pub fn release_ink_slider(&mut self, cx: &mut Context<Self>) {
        if !self.ink_slider_dragging {
            return;
        }
        self.ink_slider_dragging = false;
        if let Some(tool) = self.ink_popup {
            let max_step = if tool == ink::TOOL_HIGHLIGHTER { 20.0 } else { 10.0 };
            let snapped = self.ink_size(tool).round().clamp(1.0, max_step);
            self.set_ink_size(tool, snapped, cx);
            cx.notify();
        }
    }

    /// Pick the width of an ink tool and remember it.
    pub fn set_ink_size(&mut self, tool: u8, size: f32, cx: &mut Context<Self>) {
        let size = size.clamp(INK_SIZE_MIN, INK_SIZE_MAX);
        self.slide_ink_handle(size, cx);
        match tool {
            ink::TOOL_HIGHLIGHTER => {
                self.ink_highlighter_size = size;
                self.store.set("ink.highlighter.size", &size.to_string());
            }
            ink::TOOL_PEN => {
                self.ink_pen_size = size;
                self.store.set("ink.pen.size", &size.to_string());
            }
            _ => {}
        }
    }

    /// Slide the thickness handle towards a thickness.
    ///
    /// The handle moves smoothly instead of jumping, so picking a thickness
    /// reads as the slider gliding to the mark.
    fn slide_ink_handle(&mut self, size: f32, cx: &mut Context<Self>) {
        if (self.ink_handle_target - size).abs() < 0.001 {
            return;
        }
        self.ink_handle_target = size;
        if self.ink_handle_active {
            return;
        }
        self.ink_handle_active = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(12))
                    .await;
                let mut done = false;
                let _ = this.update(cx, |root, cx| {
                    let delta = root.ink_handle_target - root.ink_handle;
                    if delta.abs() < 0.01 {
                        root.ink_handle = root.ink_handle_target;
                        root.ink_handle_active = false;
                        done = true;
                    } else {
                        // Exponential easing, so the motion is smooth.
                        root.ink_handle += delta * 0.25;
                    }
                    cx.notify();
                });
                if done {
                    break;
                }
            }
        })
        .detach();
    }

    /// Show a transient message in the status bar.
    pub fn set_status_message(&mut self, message: impl Into<String>) {
        self.status_message = Some((message.into(), Instant::now()));
    }

    pub fn bottom_status(&self) -> Option<Vec<String>> {
        if let Some((message, at)) = &self.status_message {
            if at.elapsed() < Duration::from_secs(8) {
                return Some(vec![message.clone()]);
            }
        }
        let tab = self.tabs.get(self.active_tab)?;
        if tab.is_special() {
            return None;
        }
        let path = tab.path.as_deref();
        let size_bytes = tab
            .path
            .as_ref()
            .and_then(|p| std::fs::metadata(p).ok().map(|m| m.len()))
            .unwrap_or(0);
        let size_str = if size_bytes < 1024 {
            format!("{} B", size_bytes)
        } else if size_bytes < 1024 * 1024 {
            format!("{:.1} KB", size_bytes as f64 / 1024.0)
        } else {
            format!("{:.1} MB", size_bytes as f64 / (1024.0 * 1024.0))
        };

        if viewer_kind(path) == ViewerKind::Image {
            let info = self.active_file_info();
            let dims = info.dimensions.unwrap_or_else(|| "—".into());
            let kind = tab
                .path
                .as_ref()
                .and_then(|p| std::path::Path::new(p).extension().and_then(|e| e.to_str()).map(|s| s.to_uppercase()))
                .unwrap_or_else(|| "IMAGE".to_string());
            return Some(vec![dims, kind, size_str]);
        }

        if viewer_kind(path) == ViewerKind::Pdf {
            let mut parts = Vec::new();
            if let Some(p) = path {
                if let Some(doc) = self.pdf_docs.get(p) {
                    let count = doc.meta.page_count.max(doc.page_sizes.len());
                    if count > 0 {
                        parts.push(format!("Page {} / {}", doc.active_page + 1, count));
                    }
                    if !doc.meta.version.is_empty() {
                        parts.push(format!("PDF {}", doc.meta.version));
                    } else {
                        parts.push("PDF".to_string());
                    }
                } else {
                    parts.push("PDF".to_string());
                }
            }
            parts.push(size_str);
            return Some(parts);
        }

        let id = tab.id;
        let ed = self.editors.get(&id)?;
        let (line, byte) = ed.cursor_line_byte();
        let line_text = ed.line_text(line);
        let col = line_text[..byte.min(line_text.len())].chars().count() + 1;
        let chars = ed.text_string().chars().count();
        let file_type = tab
            .path
            .as_ref()
            .and_then(|p| std::path::Path::new(p).extension().and_then(|e| e.to_str()).map(|s| s.to_string()))
            .unwrap_or_else(|| "Text".to_string());
        let mut parts = vec![
            format!("Ln {}, Col {}", line + 1, col),
            format!("{}", chars),
        ];
        if path.is_some_and(svg_view::is_svg_path) {
            if let Some(dims) = self.svg_dimensions_label(id) {
                parts.push(dims);
            }
        }
        parts.push(file_type);
        parts.push(size_str);
        Some(parts)
    }

    /// Write the active tab's buffer to its file. No-op without a path.
    fn save_active(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active_tab) else {
            return;
        };
        let Some(path) = tab.path.clone() else {
            return;
        };
        if viewer_kind(Some(&path)) == ViewerKind::Image {
            self.save_annotated_image(&path, cx);
            return;
        }
        if viewer_kind(Some(&path)) == ViewerKind::Pdf {
            self.save_reordered_pdf(&path, cx);
            return;
        }
        if let Some(ed) = self.editors.get(&tab.id) {
            let text = ed.text_string();
            // On the very first save of an existing file with no history yet,
            // capture the pre-save on-disk content as the baseline version so
            // the user can immediately diff against and revert their first edit.
            if !self.history.has_versions(&path) {
                if let Ok(prev_disk) = std::fs::read_to_string(&path) {
                    if prev_disk != text {
                        let now = chrono::Local::now().timestamp();
                        self.history.record_text_save_at(
                            &path,
                            &prev_disk,
                            Some("Original"),
                            now - 1,
                        );
                    }
                }
            }
            if std::fs::write(&path, &text).is_ok() {
                self.history.record_text_save(&path, &text, None);
            }
        }
    }

    /// Whether the active tab supports local version history (text/Markdown/Typst/code/SVG + PDF).
    pub(super) fn active_supports_history(&self) -> bool {
        self.tabs
            .get(self.active_tab)
            .and_then(|t| t.path.as_deref())
            .is_some_and(|p| matches!(viewer_kind(Some(p)), ViewerKind::Text | ViewerKind::Pdf))
    }

    pub(super) fn active_history_versions(&self) -> Vec<crate::history::VersionSummary> {
        let Some(path) = self
            .tabs
            .get(self.active_tab)
            .and_then(|t| t.path.as_deref())
        else {
            return Vec::new();
        };
        if !matches!(viewer_kind(Some(path)), ViewerKind::Text | ViewerKind::Pdf) {
            return Vec::new();
        }
        self.history.list_versions(path)
    }

    /// Fast fingerprint of the active tab's current in-memory content (text or
    /// PDF bytes + page order) used to key `history_card_stats_cache`.
    pub(super) fn active_history_fingerprint(&self) -> u64 {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};

        let Some(tab) = self.tabs.get(self.active_tab) else {
            return 0;
        };
        let Some(path) = tab.path.as_deref() else {
            return 0;
        };
        if viewer_kind(Some(path)) == ViewerKind::Pdf {
            if let Some(doc) = self.pdf_docs.get(path) {
                let mut h = DefaultHasher::new();
                doc.bytes.len().hash(&mut h);
                (doc.bytes.as_ptr() as usize).hash(&mut h);
                doc.page_order.hash(&mut h);
                return h.finish();
            }
            return 0;
        }
        self.editors
            .get(&tab.id)
            .map(|e| {
                let mut h = DefaultHasher::new();
                e.content_fingerprint().hash(&mut h);
                h.finish()
            })
            .unwrap_or(0)
    }

    /// Return cached `(added, removed, moved)` comparing Current vs `version_id`
    /// (1-to-1 with the toolbar diff).
    pub(super) fn cached_history_card_stats(
        &self,
        path: &str,
        cur_fp: u64,
        version_id: i64,
    ) -> Option<(usize, usize, usize)> {
        self.history_card_stats_cache
            .get(&(path.to_string(), cur_fp, version_id))
            .copied()
    }

    /// Populate `history_card_stats_cache` for any uncached non-current
    /// versions of the active file (synchronously for text, off-thread for PDF).
    pub(super) fn ensure_history_card_stats(
        &mut self,
        version_ids: Vec<i64>,
        cx: &mut Context<Self>,
    ) {
        let Some((tab_id, path)) = self
            .tabs
            .get(self.active_tab)
            .and_then(|t| t.path.clone().map(|p| (t.id, p)))
        else {
            return;
        };
        let cur_fp = self.active_history_fingerprint();
        let missing: Vec<i64> = version_ids
            .into_iter()
            .filter(|&vid| {
                let key = (path.clone(), cur_fp, vid);
                !self.history_card_stats_cache.contains_key(&key)
                    && !self.history_card_stats_pending.contains(&key)
            })
            .collect();
        if missing.is_empty() {
            return;
        }

        if viewer_kind(Some(&path)) == ViewerKind::Pdf {
            let Some((cur_bytes, cur_order)) = self
                .pdf_docs
                .get(&path)
                .map(|d| (d.bytes.clone(), d.page_order.clone()))
            else {
                return;
            };
            let mut work: Vec<(i64, Vec<u8>)> = Vec::new();
            for vid in missing {
                if let Some(target_bytes) = self.history.load_pdf_version(vid) {
                    self.history_card_stats_pending
                        .insert((path.clone(), cur_fp, vid));
                    work.push((vid, target_bytes));
                }
            }
            if work.is_empty() {
                return;
            }
            let path_bg = path.clone();
            cx.spawn(async move |this, cx| {
                let results: Vec<(i64, (usize, usize, usize))> = cx
                    .background_executor()
                    .spawn(async move {
                        let cur_normalized =
                            super::media_io::save_reordered_pdf_bytes(&cur_bytes, &cur_order)
                                .unwrap_or_else(|_| (*cur_bytes).clone());
                        work.into_iter()
                            .map(|(vid, target_bytes)| {
                                let (a, r, m) = super::media_io::pdf_page_diff_counts(
                                    &cur_normalized,
                                    &target_bytes,
                                );
                                (vid, (a.max(0) as usize, r.max(0) as usize, m.max(0) as usize))
                            })
                            .collect()
                    })
                    .await;
                let _ = this.update(cx, |root, cx| {
                    for (vid, stats) in results {
                        let key = (path_bg.clone(), cur_fp, vid);
                        root.history_card_stats_pending.remove(&key);
                        root.history_card_stats_cache.insert(key, stats);
                    }
                    cx.notify();
                });
            })
            .detach();
            return;
        }

        // Text/Markdown/Typst/code: compute inline diff counts immediately.
        let current_text = self
            .editors
            .get(&tab_id)
            .map(|e| e.text_string())
            .unwrap_or_default();
        let mut updated = false;
        for vid in missing {
            if let Some(target_text) = self.history.load_text_version(vid) {
                let diff = crate::history::compute_inline_diff(&current_text, &target_text);
                self.history_card_stats_cache.insert(
                    (path.clone(), cur_fp, vid),
                    (diff.lines_added, diff.lines_removed, 0),
                );
                updated = true;
            }
        }
        if updated {
            cx.notify();
        }
    }

    pub(super) fn select_history_version(&mut self, version_id: i64, cx: &mut Context<Self>) {
        if self
            .history_preview
            .as_ref()
            .is_some_and(|p| p.version_id == version_id)
        {
            self.history_preview = None;
            cx.notify();
            return;
        }
        let Some((tab_id, path)) = self
            .tabs
            .get(self.active_tab)
            .and_then(|t| t.path.clone().map(|p| (t.id, p)))
        else {
            return;
        };
        let title = self
            .history
            .list_versions(&path)
            .into_iter()
            .find(|v| v.id == version_id)
            .map(|v| {
                v.label
                    .clone()
                    .unwrap_or_else(|| format!("{} · {}", v.date_group(chrono::Local::now()), v.time_label()))
            })
            .unwrap_or_else(|| "Saved version".to_string());

        // PDF version history: build visual page-level diff grid.
        if viewer_kind(Some(&path)) == ViewerKind::Pdf {
            let Some(target_bytes_vec) = self.history.load_pdf_version(version_id) else {
                return;
            };
            let target_bytes = std::sync::Arc::new(target_bytes_vec);
            let Some((cur_bytes, cur_order, cur_sizes)) = self
                .pdf_docs
                .get(&path)
                .map(|d| (d.bytes.clone(), d.page_order.clone(), d.page_sizes.clone()))
            else {
                return;
            };
            let palette = self.pdf_color_preset.palette(crate::theme::mode(cx));

            self.history_preview = Some(HistoryPreview {
                version_id,
                file_path: path.clone(),
                title,
                target_text: String::new(),
                diff: crate::history::InlineDiff {
                    lines: Vec::new(),
                    lines_added: 0,
                    lines_removed: 0,
                    has_changes: false,
                },
                pdf_diff: Some(PdfHistoryDiff {
                    target_bytes: target_bytes.clone(),
                    cards: Vec::new(),
                    added: 0,
                    removed: 0,
                    moved: 0,
                    loading: true,
                }),
                scroll_offset: 0.0,
                changed_line_indices: Vec::new(),
                current_change_idx: 0,
            });
            cx.notify();

            cx.spawn(async move |this, cx| {
                let computed = cx
                    .background_executor()
                    .spawn(async move {
                        let cur_raw_fps = super::media_io::pdf_page_fingerprints(&cur_bytes);
                        let cur_fps: Vec<u64> = cur_order
                            .iter()
                            .enumerate()
                            .map(|(slot, &src)| {
                                cur_raw_fps.get(src).copied().unwrap_or(slot as u64)
                            })
                            .collect();
                        let target_fps = super::media_io::pdf_page_fingerprints(&target_bytes);
                        let target_summary =
                            super::media_io::load_pdf_summary_from_bytes(target_bytes.clone());
                        let target_sizes: Vec<(f32, f32)> = target_summary
                            .as_ref()
                            .map(|s| s.page_sizes.clone())
                            .unwrap_or_else(|| vec![(612.0, 792.0); target_fps.len()]);

                        let mut used_cur = vec![false; cur_fps.len()];
                        let mut target_kinds: Vec<Option<PdfPageDiffKind>> =
                            vec![None; target_fps.len()];
                        let mut added = 0usize;
                        let mut moved = 0usize;

                        // Pass 1: exact-position matches.
                        for (i, &tfp) in target_fps.iter().enumerate() {
                            if cur_fps.get(i) == Some(&tfp) {
                                used_cur[i] = true;
                                target_kinds[i] = Some(PdfPageDiffKind::Unchanged {
                                    page_num: i + 1,
                                });
                            }
                        }
                        // Pass 2: moved or added pages.
                        for (t_idx, &tfp) in target_fps.iter().enumerate() {
                            if target_kinds[t_idx].is_some() {
                                continue;
                            }
                            if let Some(c_idx) = (0..cur_fps.len())
                                .find(|&c| !used_cur[c] && cur_fps[c] == tfp)
                            {
                                used_cur[c_idx] = true;
                                moved += 1;
                                target_kinds[t_idx] = Some(PdfPageDiffKind::Moved {
                                    from: c_idx + 1,
                                    to: t_idx + 1,
                                });
                            } else {
                                added += 1;
                                target_kinds[t_idx] = Some(PdfPageDiffKind::Added {
                                    page_num: t_idx + 1,
                                });
                            }
                        }

                        let target_pdf =
                            hayro::hayro_syntax::Pdf::new(target_bytes.clone()).ok();
                        let target_cache = hayro::RenderCache::new();
                        let mut cards: Vec<PdfDiffCard> =
                            Vec::with_capacity(target_fps.len() + cur_fps.len());
                        for (t_idx, kind_opt) in target_kinds.into_iter().enumerate() {
                            let kind = kind_opt.unwrap_or(PdfPageDiffKind::Unchanged {
                                page_num: t_idx + 1,
                            });
                            let (pt_w, pt_h) = target_sizes
                                .get(t_idx)
                                .copied()
                                .unwrap_or((612.0, 792.0));
                            let (thumb_w, thumb_h, _) =
                                super::media_view::pdf_thumb_card_dims(pt_w, pt_h);
                            let image = target_pdf
                                .as_ref()
                                .and_then(|pdf| {
                                    super::media_io::render_pdf_thumbnail(
                                        pdf,
                                        &target_cache,
                                        t_idx,
                                        palette,
                                    )
                                })
                                .map(|r| r.image);
                            cards.push(PdfDiffCard {
                                kind,
                                thumb_w,
                                thumb_h,
                                image,
                            });
                        }

                        // Pass 3: removed pages (present in current, absent in target).
                        let cur_pdf = hayro::hayro_syntax::Pdf::new(cur_bytes.clone()).ok();
                        let cur_cache = hayro::RenderCache::new();
                        let mut removed = 0usize;
                        for (c_idx, &was_used) in used_cur.iter().enumerate() {
                            if !was_used {
                                removed += 1;
                                let src_idx = cur_order[c_idx];
                                let (pt_w, pt_h) = cur_sizes
                                    .get(src_idx)
                                    .copied()
                                    .unwrap_or((612.0, 792.0));
                                let (thumb_w, thumb_h, _) =
                                    super::media_view::pdf_thumb_card_dims(pt_w, pt_h);
                                let image = cur_pdf
                                    .as_ref()
                                    .and_then(|pdf| {
                                        super::media_io::render_pdf_thumbnail(
                                            pdf,
                                            &cur_cache,
                                            src_idx,
                                            palette,
                                        )
                                    })
                                    .map(|r| r.image);
                                cards.push(PdfDiffCard {
                                    kind: PdfPageDiffKind::Removed {
                                        page_num: c_idx + 1,
                                    },
                                    thumb_w,
                                    thumb_h,
                                    image,
                                });
                            }
                        }
                        (cards, added, removed, moved)
                    })
                    .await;

                let (cards, added, removed, moved) = computed;
                let _ = this.update(cx, |root, cx| {
                    if let Some(prev) = root.history_preview.as_mut() {
                        if prev.version_id == version_id {
                            prev.diff.lines_added = added;
                            prev.diff.lines_removed = removed;
                            prev.diff.has_changes = (added + removed + moved) > 0;
                            if let Some(pdf_diff) = prev.pdf_diff.as_mut() {
                                pdf_diff.cards = cards;
                                pdf_diff.added = added;
                                pdf_diff.removed = removed;
                                pdf_diff.moved = moved;
                                pdf_diff.loading = false;
                            }
                            cx.notify();
                        }
                    }
                });
            })
            .detach();
            return;
        }

        let Some(target_text) = self.history.load_text_version(version_id) else {
            return;
        };
        let current_text = self
            .editors
            .get(&tab_id)
            .map(|e| e.text_string())
            .unwrap_or_default();
        let diff = crate::history::compute_inline_diff(&current_text, &target_text);
        // Group nearby changed lines (within 3 lines of each other) into edit
        // hunks so Up/Down jumps cleanly between clumps of edits instead of
        // nudging 1 line at a time.
        let mut changed_line_indices: Vec<usize> = Vec::new();
        let mut last_changed: Option<usize> = None;
        for (idx, line) in diff.lines.iter().enumerate() {
            let has_diff = line.segments.iter().any(|s| {
                matches!(
                    s,
                    crate::history::DiffSegment::Removed(_)
                        | crate::history::DiffSegment::Added(_)
                )
            });
            if has_diff {
                if last_changed.is_none_or(|prev| idx > prev + 3) {
                    changed_line_indices.push(idx);
                }
                last_changed = Some(idx);
            }
        }
        let line_h = PREVIEW_LINE_HEIGHT * self.ui_scale;
        let initial_scroll = changed_line_indices
            .first()
            .map(|&first| (first.saturating_sub(4) as f32) * line_h)
            .unwrap_or(0.0);
        self.history_preview = Some(HistoryPreview {
            version_id,
            file_path: path,
            title,
            target_text,
            diff,
            pdf_diff: None,
            scroll_offset: initial_scroll,
            changed_line_indices,
            current_change_idx: 0,
        });
        cx.notify();
    }

    pub(super) fn scroll_history_diff(&mut self, dy: f32, view_h: f32, cx: &mut Context<Self>) {
        let line_h = PREVIEW_LINE_HEIGHT * self.ui_scale;
        if let Some(prev) = self.history_preview.as_mut() {
            let total_h = if let Some(ref pdf_diff) = prev.pdf_diff {
                let rows = pdf_diff.cards.len().div_ceil(3).max(1);
                rows as f32 * 270.0 + 120.0
            } else {
                prev.diff.lines.len() as f32 * line_h + PREVIEW_TOP_PAD * 2.0 * self.ui_scale
            };
            let max_scroll = (total_h - view_h).max(0.0);
            prev.scroll_offset = (prev.scroll_offset - dy).clamp(0.0, max_scroll);
            cx.notify();
        }
    }

    pub(super) fn jump_history_change(&mut self, delta: isize, view_h: f32, cx: &mut Context<Self>) {
        let line_h = PREVIEW_LINE_HEIGHT * self.ui_scale;
        if let Some(prev) = self.history_preview.as_mut() {
            let count = prev.changed_line_indices.len();
            if count == 0 {
                return;
            }
            let next = ((prev.current_change_idx as isize + delta).rem_euclid(count as isize)) as usize;
            prev.current_change_idx = next;
            let target_row = prev.changed_line_indices[next];
            let total_h = prev.diff.lines.len() as f32 * line_h + PREVIEW_TOP_PAD * 2.0 * self.ui_scale;
            let max_scroll = (total_h - view_h).max(0.0);
            prev.scroll_offset = ((target_row.saturating_sub(4) as f32) * line_h).clamp(0.0, max_scroll);
            cx.notify();
        }
    }

    pub(super) fn close_history_preview(&mut self, cx: &mut Context<Self>) {
        self.history_preview = None;
        cx.notify();
    }

    /// Non-destructively restore the currently previewed version:
    /// saves the current buffer state into `history.db` first so restoring is
    /// always reversible, then applies and writes the restored snapshot.
    pub(super) fn restore_history_preview(&mut self, cx: &mut Context<Self>) {
        let Some(preview) = self.history_preview.take() else {
            return;
        };
        let Some(tab_id) = self.tabs.get(self.active_tab).map(|t| t.id) else {
            return;
        };

        // PDF restore: save current PDF into history first, write restored bytes
        // to disk, and hot-reload PdfDocState in memory.
        if let Some(pdf_diff) = preview.pdf_diff {
            if let Some(doc) = self.pdf_docs.get(&preview.file_path) {
                if let Ok(cur_bytes) =
                    super::media_io::save_reordered_pdf_bytes(&doc.bytes, &doc.page_order)
                {
                    if cur_bytes.as_slice() != pdf_diff.target_bytes.as_slice() {
                        self.history
                            .record_pdf_save(&preview.file_path, &cur_bytes, None, 0, 0, 0);
                    }
                }
            }
            if std::fs::write(&preview.file_path, pdf_diff.target_bytes.as_slice()).is_ok() {
                let restore_label = format!("Restored: {}", preview.title);
                self.history.record_pdf_save(
                    &preview.file_path,
                    pdf_diff.target_bytes.as_slice(),
                    Some(&restore_label),
                    pdf_diff.added as i64,
                    pdf_diff.removed as i64,
                    pdf_diff.moved as i64,
                );
                if let Some(summary) =
                    super::media_io::load_pdf_summary_from_bytes(pdf_diff.target_bytes.clone())
                {
                    let page_count = summary.page_sizes.len();
                    let identity: Vec<usize> = (0..page_count).collect();
                    if let Some(doc) = self.pdf_docs.get_mut(&preview.file_path) {
                        for (_, p) in doc.pages.drain() {
                            doc.evicted_images.push(p.image);
                        }
                        for thumb in doc.thumbnails.drain(..) {
                            if let Some(t) = thumb {
                                doc.evicted_images.push(t.image);
                            }
                        }
                        doc.meta = summary.meta;
                        doc.bytes = summary.bytes;
                        doc.page_sizes = summary.page_sizes;
                        doc.page_texts = summary.page_texts;
                        doc.pending_pages.clear();
                        doc.thumbnails = vec![None; page_count];
                        doc.thumbs_loading = false;
                        doc.page_order = identity.clone();
                        doc.saved_page_order = identity;
                        doc.order_undo.clear();
                        doc.order_redo.clear();
                        doc.active_page = 0;
                        doc.selected_pages.clear();
                        if page_count > 0 {
                            doc.selected_pages.insert(0);
                        }
                        doc.selection_anchor = (page_count > 0).then_some(0);
                        doc.saved_bytes_dirty = false;
                    }
                }
                self.dirty_tabs.remove(&tab_id);
                self.store.set(&format!("pdf_order:{}", preview.file_path), "");
                self.store.set(&format!("dirty:{}", preview.file_path), "0");
            }
            self.pdf_selection = None;
            self.set_status_message(format!("Restored {}", preview.title));
            cx.notify();
            return;
        }

        if let Some(ed) = self.editors.get(&tab_id) {
            let current = ed.text_string();
            if current != preview.target_text {
                self.history
                    .record_text_save(&preview.file_path, &current, None);
            }
        }
        if let Some(ed) = self.editors.get_mut(&tab_id) {
            ed.set_text(&preview.target_text);
        }
        if std::fs::write(&preview.file_path, &preview.target_text).is_ok() {
            if let Some(ed) = self.editors.get(&tab_id) {
                self.saved_text_hash
                    .insert(tab_id, ed.content_fingerprint());
            }
            self.dirty_tabs.remove(&tab_id);
            let restore_label = format!("Restored: {}", preview.title);
            self.history.record_text_save(
                &preview.file_path,
                &preview.target_text,
                Some(&restore_label),
            );
        }
        self.editor_version = self.editor_version.wrapping_add(1);
        self.cached_wrap = None;
        self.set_status_message(format!("Restored {}", preview.title));
        cx.notify();
    }

    pub(super) fn begin_history_rename(
        &mut self,
        version_id: i64,
        current_label: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.history_renaming = Some((version_id, current_label.unwrap_or_default()));
        cx.notify();
    }

    pub(super) fn commit_history_rename(&mut self, cx: &mut Context<Self>) {
        let Some((id, draft)) = self.history_renaming.take() else {
            return;
        };
        let trimmed = draft.trim();
        let opt = (!trimmed.is_empty()).then_some(trimmed);
        self.history.rename_version(id, opt);
        if let Some(prev) = self.history_preview.as_mut() {
            if prev.version_id == id {
                if let Some(lbl) = opt {
                    prev.title = lbl.to_string();
                }
            }
        }
        cx.notify();
    }

    pub(super) fn cancel_history_rename(&mut self, cx: &mut Context<Self>) {
        self.history_renaming = None;
        cx.notify();
    }

    /// Save the active text file as a fresh version and immediately open inline
    /// naming on it in the Version History sidebar.
    pub(super) fn save_named_checkpoint(&mut self, cx: &mut Context<Self>) {
        let Some((tab_id, path)) = self
            .tabs
            .get(self.active_tab)
            .and_then(|t| t.path.clone().map(|p| (t.id, p)))
        else {
            return;
        };
        if viewer_kind(Some(&path)) == ViewerKind::Pdf {
            let Some((bytes, order)) = self
                .pdf_docs
                .get(&path)
                .map(|d| (d.bytes.clone(), d.page_order.clone()))
            else {
                return;
            };
            let Ok(reordered) = super::media_io::save_reordered_pdf_bytes(&bytes, &order) else {
                return;
            };
            let _ = std::fs::write(&path, &reordered);
            if let Some(doc) = self.pdf_docs.get_mut(&path) {
                doc.saved_page_order = order;
                doc.saved_bytes_dirty = false;
            }
            self.dirty_tabs.remove(&tab_id);
            let summary = self
                .history
                .record_pdf_save(&path, &reordered, Some("Checkpoint"), 0, 0, 0)
                .or_else(|| self.history.list_versions(&path).into_iter().next());
            if let Some(v) = summary {
                self.history_renaming = Some((v.id, String::new()));
            }
            cx.notify();
            return;
        }
        if viewer_kind(Some(&path)) != ViewerKind::Text {
            return;
        }
        let Some(text) = self.editors.get(&tab_id).map(|e| e.text_string()) else {
            return;
        };
        if !self.history.has_versions(&path) {
            if let Ok(prev_disk) = std::fs::read_to_string(&path) {
                if prev_disk != text {
                    let now = chrono::Local::now().timestamp();
                    self.history.record_text_save_at(
                        &path,
                        &prev_disk,
                        Some("Original"),
                        now - 1,
                    );
                }
            }
        }
        let _ = std::fs::write(&path, &text);
        if let Some(ed) = self.editors.get(&tab_id) {
            self.saved_text_hash
                .insert(tab_id, ed.content_fingerprint());
        }
        self.dirty_tabs.remove(&tab_id);
        let summary = self
            .history
            .record_text_save(&path, &text, Some("Checkpoint"))
            .or_else(|| self.history.list_versions(&path).into_iter().next());
        if let Some(v) = summary {
            self.history_renaming = Some((v.id, String::new()));
        }
        cx.notify();
    }

    /// Write the image back with the annotation strokes baked in.
    ///
    /// Strokes are stored in the source image's pixel space, so they are
    /// rasterized at the image's own resolution. A stroke that reaches
    /// outside the image grows the canvas instead of being clipped.
    ///
    /// The work runs on a background thread: decoding and re-encoding a large
    /// photo takes a while and the window has to stay usable meanwhile.
    fn save_annotated_image(&mut self, path: &str, cx: &mut Context<Self>) {
        let strokes = self
            .image_strokes
            .get(path)
            .map(|s| (**s).clone())
            .unwrap_or_default();
        let adj = self
            .image_adjustments
            .get(path)
            .copied()
            .unwrap_or_default();
        if strokes.is_empty() && adj.is_identity() {
            return;
        }
        let path = path.to_string();
        let name = file_name_of(&path);
        self.set_status_message(format!("Saving {name}..."));
        cx.spawn(async move |this, cx| {
            let job_path = path.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    if !adj.is_identity() {
                        super::media_io::bake_adjusted_image(&job_path, &adj, &strokes)
                    } else {
                        bake_annotated_image(&job_path, &strokes)
                    }
                })
                .await;
            let _ = this.update(cx, |root, cx| {
                match result {
                    Ok(loaded) => {
                        root.image_strokes.remove(&path);
                        root.image_history.remove(&path);
                        root.image_erased.clear();
                        root.image_adjustments.remove(&path);
                        root.image_proxies.remove(&path);
                        if let Some(old_prev) = root.image_adjusted_previews.remove(&path) {
                            root.image_evicted_previews.push(old_prev);
                        }
                        root.invalidate_image_ink_cache();
                        root.image_loading.remove(&path);
                        root.image_load_errors.remove(&path);
                        if let Some(loaded) = loaded {
                            root.image_assets.insert(
                                path.clone(),
                                (loaded.image, loaded.width, loaded.height),
                            );
                            root.prune_image_cache(&path);
                        } else {
                            root.image_assets.remove(&path);
                            root.start_image_load(&path, cx);
                        }
                        if let Some(tab) = root.tabs.iter().find(|t| t.path.as_deref() == Some(path.as_str())) {
                            let tab_id = tab.id;
                            root.dirty_tabs.remove(&tab_id);
                        }
                        root.set_status_message(format!("Saved {name}"));
                    }
                    Err(message) => root.set_status_message(message),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Strokes are stored in the source image's pixel space, so they are
    /// rasterized at the image's own resolution. A stroke that reaches
    /// outside the image grows the canvas instead of being clipped.
    /// Save the active tab, asking for a path when it has none.
    /// Never shows a dialog itself: callers run the dialog with no entity
    /// borrow held (a pumping native modal re-enters the app and panics
    /// against a held borrow), then apply the picked path here.
    pub fn save_step(&self) -> SaveStep {
        let Some(tab) = self.tabs.get(self.active_tab) else {
            return SaveStep::Nothing;
        };
        if tab.path.is_some() {
            return SaveStep::WriteActive;
        }
        if tab.is_special() || tab.title.is_empty() {
            return SaveStep::Nothing;
        }
        SaveStep::AskDialog(format!("{}.txt", tab.title))
    }

    /// Apply a save: write the active buffer, adopting `path` first when
    /// the tab had none.
    pub fn save_to(&mut self, path: Option<String>, cx: &mut Context<Self>) {
        if let Some(path) = path {
            let title = std::path::Path::new(&path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or(path.clone());
            if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                tab.path = Some(path);
                tab.title = title;
            }
        }
        self.save_active(cx);
        // Mark clean: update saved fingerprint, remove dirty state and persisted buffer.
        if let Some(tab) = self.tabs.get(self.active_tab) {
            let id = tab.id;
            if let Some(ed) = self.editors.get(&id) {
                self.saved_text_hash.insert(id, ed.content_fingerprint());
            }
            self.dirty_tabs.remove(&id);
            if let Some(path) = tab.path.clone() {
                self.store.set(&format!("dirty:{}", path), "0");
            }
        }
        self.save_layout();
        cx.notify();
    }

    // ----- dock drag-resize (unclamped; docks just can't overlap) -----

    pub fn begin_dock_drag(&mut self, side: DockSide, x: f32, max_total: f32, cx: &mut Context<Self>) {
        self.drag = Some((side, x, max_total));
        cx.notify();
    }

    pub(crate) fn drag_to(&mut self, x: f32, cx: &mut Context<Self>) {
        if let Some((side, last, max_total)) = self.drag {
            let dx = x - last;
            match side {
                DockSide::Left => {
                    let cap = (max_total - self.right_width).max(0.0);
                    self.left_width = (self.left_width + dx).clamp(0.0, cap);
                }
                DockSide::Right => {
                    let cap = (max_total - self.left_width).max(0.0);
                    self.right_width = (self.right_width - dx).clamp(0.0, cap);
                }
            }
            self.drag = Some((side, x, max_total));
            cx.notify();
        }
    }

    pub fn begin_md_split_drag(&mut self, cx: &mut Context<Self>) {
        self.md_split_dragging = true;
        cx.notify();
    }

    fn drag_md_split_to(&mut self, x: f32, view_w: f32, cx: &mut Context<Self>) {
        if !self.md_split_dragging {
            return;
        }
        let (left_occ, right_occ) = self.dock_occupancy();
        let full_col = (view_w - left_occ - right_occ).max(1.0);
        let rel_x = x - left_occ;
        // Magnetic snap to exact center (50/50) within 14px.
        let ratio = if (rel_x - full_col * 0.5).abs() <= 14.0 {
            0.5
        } else {
            (rel_x / full_col).clamp(0.2, 0.8)
        };
        if (self.md_split_ratio - ratio).abs() > 1e-4 {
            self.md_split_ratio = ratio;
            self.cached_wrap_key = (usize::MAX, 0, 0);
            self.cached_split_wrap_key = (usize::MAX, 0, 0, 0);
            cx.notify();
        }
    }

    pub(crate) fn end_drag(&mut self, cx: &mut Context<Self>) {
        self.release_ink_slider(cx);
        let was_split = std::mem::take(&mut self.md_split_dragging);
        let was_scroll_x = self.scroll_x_drag.take().is_some();
        let was_dragging = self.drag.take().is_some() || self.scroll_drag.take().is_some();
        self.mouse_select = false;
        self.mouse_multi_select = false;
        if was_dragging || was_split || was_scroll_x {
            if was_dragging {
                self.save_layout();
            }
            cx.notify();
        }
    }

    /// Viewport height: window minus top and bottom bars and the toolbar.
    pub(super) fn viewport_h(window: &mut Window) -> f32 {
        let scale = window.rem_size().as_f32() / 16.0;
        (window.viewport_size().height.as_f32()
            - (TOP_BAR_HEIGHT + BOTTOM_BAR_HEIGHT + TOOLBAR_HEIGHT) * scale)
            .max(0.0)
    }

    fn scrollbar_thumb_height(&self, window: &mut Window) -> f32 {
        let track_h = Self::viewport_h(window);
        let total_h = content_height_for_rows(self.scroll_content_rows, self.ui_scale);
        (track_h / total_h.max(1.0) * track_h)
            .max(24.0 * self.ui_scale)
            .min(track_h)
    }

    // ----- render -----

    /// Merge syntax foreground spans and search-match background spans into
    /// strictly sorted, non-overlapping `StyledText` highlight ranges.
    fn merge_syntax_and_match_highlights(
        text_len: usize,
        default_color: u32,
        syntax_spans: &[(u32, usize, usize)],
        matches: &[(usize, usize, usize)],
        current_match: usize,
        match_bg: u32,
        active_match_bg: u32,
    ) -> Vec<(std::ops::Range<usize>, HighlightStyle)> {
        if text_len == 0 {
            return Vec::new();
        }
        let mut cuts: Vec<usize> = Vec::with_capacity((syntax_spans.len() + matches.len()) * 2);
        for &(_, s, e) in syntax_spans {
            let s = s.min(text_len);
            let e = e.min(text_len);
            if s < e {
                cuts.push(s);
                cuts.push(e);
            }
        }
        for &(s, e, _) in matches {
            let s = s.min(text_len);
            let e = e.min(text_len);
            if s < e {
                cuts.push(s);
                cuts.push(e);
            }
        }
        if cuts.is_empty() {
            return Vec::new();
        }
        cuts.sort_unstable();
        cuts.dedup();

        let mut out = Vec::with_capacity(cuts.len());
        for w in cuts.windows(2) {
            let (a, b) = (w[0], w[1]);
            if a >= b {
                continue;
            }
            let fg = syntax_spans
                .iter()
                .find(|&&(c, s, e)| c != default_color && s <= a && b <= e)
                .map(|&(c, _, _)| Hsla::from(rgba(c)));
            let bg = matches
                .iter()
                .find(|&&(s, e, _)| s <= a && b <= e)
                .map(|&(_, _, gidx)| {
                    Hsla::from(rgba(if gidx == current_match {
                        active_match_bg
                    } else {
                        match_bg
                    }))
                });
            if fg.is_some() || bg.is_some() {
                out.push((
                    a..b,
                    HighlightStyle {
                        color: fg,
                        background_color: bg,
                        ..Default::default()
                    },
                ));
            }
        }
        out
    }

    #[inline(never)]
    fn render_global_search(
        &mut self,
        root: WeakEntity<RootView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        const ICON_CHEVRON_DOWN: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.8" d="m6 9l6 6l6-6"/></svg>"#;
        const ICON_CHEVRON_RIGHT: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.8" d="m9 6l6 6l-6 6"/></svg>"#;
        const ICON_EXPAND_UP: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.75" d="M12 19V5m0 0l-4 4m4-4l4 4"/></svg>"#;
        const ICON_EXPAND_DOWN: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.75" d="M12 5v14m0 0l-4-4m4 4l4-4"/></svg>"#;

        let t = *crate::theme::active(cx);
        let is_dark = crate::theme::mode(cx) == ThemeMode::Dark;
        let viewport_h = Self::viewport_h(window);
        let (left_occ, right_occ) = self.dock_occupancy();
        let col_w = (window.viewport_size().width.as_f32() - left_occ - right_occ).max(0.0);

        let Some(gs) = self.active_global_search() else {
            return div()
                .ml(px(left_occ))
                .w(px(col_w))
                .h_full()
                .bg(rgba(t.bg_canvas))
                .into_any_element();
        };

        // Blank canvas waiting for search input when query is empty.
        if gs.query.is_empty() {
            return div()
                .id("global-search-empty")
                .ml(px(left_occ))
                .w(px(col_w))
                .h_full()
                .bg(rgba(t.bg_canvas))
                .into_any_element();
        }

        if gs.regex_error || gs.rows.is_empty() {
            let msg = if gs.regex_error {
                "Invalid regular expression"
            } else {
                "No matches found in open tabs"
            };
            return div()
                .id("global-search-no-results")
                .ml(px(left_occ))
                .w(px(col_w))
                .h_full()
                .bg(rgba(t.bg_canvas))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .text_sm()
                        .font_weight(WEIGHT_MEDIUM)
                        .text_color(rgba(if gs.regex_error { t.error } else { t.text_muted }))
                        .child(msg),
                )
                .into_any_element();
        }

        let scale = self.ui_scale;
        let scroll_y = gs.scroll_y;
        let total_height = gs.total_height * scale;
        let current_match = gs.current_match;
        let vis = gs.visible_row_range(viewport_h / scale);
        let match_bg = t.selection;
        let active_match_bg = with_alpha(t.accent, if is_dark { 0.36 } else { 0.26 });
        let syntax_on = self.syntax_highlighting;

        let mut visible_elements: Vec<gpui::AnyElement> = Vec::with_capacity(vis.len());

        for row_idx in vis {
            let y = gs.row_y[row_idx] * scale - scroll_y;
            let row = &gs.rows[row_idx];
            match row {
                GlobalSearchRow::FileHeader {
                    tab_id,
                    title,
                    dir,
                    match_count,
                    collapsed,
                    ..
                } => {
                    let tid = *tab_id;
                    let r_toggle = root.clone();
                    let r_open = root.clone();
                    let chevron = if *collapsed {
                        ICON_CHEVRON_RIGHT
                    } else {
                        ICON_CHEVRON_DOWN
                    };
                    let header = div()
                        .id(format!("gs-hdr-{row_idx}"))
                        .absolute()
                        .left(px(0.))
                        .right(px(0.))
                        .top(px(y))
                        .h(rem(GS_HEADER_H))
                        .px(rem(8.))
                        .flex()
                        .items_center()
                        .child(
                            div()
                                .id(format!("gs-hdr-bar-{row_idx}"))
                                .w_full()
                                .h(rem(28.))
                                .px(rem(8.))
                                .rounded(rem(6.))
                                .bg(rgba(t.bg_sunken))
                                .border_1()
                                .border_color(rgba(t.border_subtle))
                                .hover(|s| {
                                    s.bg(rgba(t.bg_hover))
                                        .border_color(rgba(t.border_color))
                                })
                                .cursor_pointer()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(rem(6.))
                                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                    let _ = r_toggle.update(cx, |root, cx| {
                                        root.global_search_toggle_collapse_file(tid, cx);
                                    });
                                    cx.stop_propagation();
                                })
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(rem(6.))
                                        .overflow_hidden()
                                        .child(
                                            svg()
                                                .data(chevron)
                                                .w(rem(12.))
                                                .h(rem(12.))
                                                .flex_shrink_0()
                                                .text_color(rgba(t.text_muted)),
                                        )
                                        .child(
                                            div()
                                                .min_w(px(0.))
                                                .flex_shrink(1.0)
                                                .text_sm()
                                                .font_weight(WEIGHT_MEDIUM)
                                                .text_color(rgba(t.text_primary))
                                                .whitespace_nowrap()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .child(title.clone()),
                                        )
                                        .when(!dir.is_empty(), |el| {
                                            el.child(
                                                div()
                                                    .min_w(px(0.))
                                                    .flex_shrink(2.0)
                                                    .text_xs()
                                                    .text_color(rgba(t.text_muted))
                                                    .whitespace_nowrap()
                                                    .overflow_hidden()
                                                    .text_ellipsis()
                                                    .child(dir.clone()),
                                            )
                                        })
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .text_xs()
                                                .text_color(rgba(t.text_faint))
                                                .whitespace_nowrap()
                                                .child(format!("{match_count}")),
                                        ),
                                )
                                .child(
                                    div()
                                        .id(format!("gs-open-{row_idx}"))
                                        .flex_shrink_0()
                                        .px(rem(6.))
                                        .py(rem(2.))
                                        .rounded(rem(4.))
                                        .hover(|s| s.bg(rgba(t.bg_active)))
                                        .cursor_pointer()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(rem(6.))
                                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                            let _ = r_open.update(cx, |root, cx| {
                                                root.activate_tab(tid, cx);
                                                window.focus(&root.focus, cx);
                                                cx.notify();
                                            });
                                            cx.stop_propagation();
                                        })
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(WEIGHT_MEDIUM)
                                                .text_color(rgba(t.text_secondary))
                                                .child("Open File"),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(rgba(t.text_faint))
                                                .child("Alt+Enter"),
                                        ),
                                ),
                        )
                        .into_any_element();
                    visible_elements.push(header);
                }
                GlobalSearchRow::TextLine {
                    excerpt_idx,
                    tab_id,
                    line_idx,
                    byte_offset,
                    text,
                    matches,
                    is_first,
                    is_last,
                    can_expand_up,
                    can_expand_down,
                    is_code,
                    ext,
                    ..
                } => {
                    let tid = *tab_id;
                    let ex_idx = *excerpt_idx;
                    let jump_start = matches
                        .first()
                        .map(|&(cs, _, _)| byte_offset + cs)
                        .unwrap_or(*byte_offset);
                    let jump_end = matches
                        .first()
                        .map(|&(_, ce, _)| byte_offset + ce)
                        .unwrap_or(*byte_offset);
                    let r_jump = root.clone();
                    let r_exp_up = root.clone();
                    let r_exp_dn = root.clone();

                    let syntax_spans = if *is_code && syntax_on && !text.is_empty() {
                        highlight_line_spans(text, ext, is_dark, t.text_primary)
                    } else {
                        Vec::new()
                    };
                    let highlights = Self::merge_syntax_and_match_highlights(
                        text.len(),
                        t.text_primary,
                        &syntax_spans,
                        matches,
                        current_match,
                        match_bg,
                        active_match_bg,
                    );
                    let styled = StyledText::new(text.clone()).with_highlights(highlights);
                    let has_active_match = matches.iter().any(|&(_, _, g)| g == current_match);

                    let gutter_action: gpui::AnyElement = if *is_first && *can_expand_up {
                        div()
                            .id(format!("gs-exp-up-{row_idx}"))
                            .w(rem(14.))
                            .h(rem(14.))
                            .rounded(rem(3.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(rgba(t.bg_hover)))
                            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                let _ = r_exp_up.update(cx, |root, cx| {
                                    root.global_search_expand_excerpt(tid, ex_idx, true, window, cx);
                                });
                                cx.stop_propagation();
                            })
                            .child(
                                svg()
                                    .data(ICON_EXPAND_UP)
                                    .w(rem(11.))
                                    .h(rem(11.))
                                    .text_color(rgba(t.text_faint)),
                            )
                            .into_any_element()
                    } else if *is_last && *can_expand_down {
                        div()
                            .id(format!("gs-exp-dn-{row_idx}"))
                            .w(rem(14.))
                            .h(rem(14.))
                            .rounded(rem(3.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(rgba(t.bg_hover)))
                            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                let _ = r_exp_dn.update(cx, |root, cx| {
                                    root.global_search_expand_excerpt(
                                        tid, ex_idx, false, window, cx,
                                    );
                                });
                                cx.stop_propagation();
                            })
                            .child(
                                svg()
                                    .data(ICON_EXPAND_DOWN)
                                    .w(rem(11.))
                                    .h(rem(11.))
                                    .text_color(rgba(t.text_faint)),
                            )
                            .into_any_element()
                    } else {
                        div().w(rem(14.)).h(rem(14.)).into_any_element()
                    };

                    let line_el = div()
                        .id(format!("gs-line-{row_idx}"))
                        .absolute()
                        .left(px(0.))
                        .right(px(0.))
                        .top(px(y))
                        .h(rem(GS_LINE_H))
                        .flex()
                        .flex_row()
                        .items_center()
                        .cursor_pointer()
                        .bg(rgba(if has_active_match {
                            with_alpha(t.bg_hover, 0.55)
                        } else {
                            0x00000000
                        }))
                        .hover(|s| s.bg(rgba(with_alpha(t.bg_hover, 0.5))))
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            let _ = r_jump.update(cx, |root, cx| {
                                root.global_search_jump_to_match(
                                    tid, jump_start, jump_end, None, window, cx,
                                );
                            });
                            cx.stop_propagation();
                        })
                        .child(
                            div()
                                .w(rem(68.))
                                .flex_shrink_0()
                                .pl(rem(10.))
                                .pr(rem(12.))
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .child(gutter_action)
                                .child(
                                    div()
                                        .font_family(crate::theme::FONT_MONO)
                                        .text_xs()
                                        .text_color(rgba(t.text_faint))
                                        .child(format!("{}", line_idx + 1)),
                                ),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .pr(rem(16.))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .font_family(if *is_code {
                                    crate::theme::FONT_MONO
                                } else {
                                    crate::theme::FONT_TEXT
                                })
                                .text_size(rem(13.))
                                .text_color(rgba(t.text_primary))
                                .child(styled),
                        )
                        .into_any_element();
                    visible_elements.push(line_el);
                }
                GlobalSearchRow::ExcerptDivider => {
                    visible_elements.push(
                        div()
                            .absolute()
                            .left(px(0.))
                            .right(px(0.))
                            .top(px(y))
                            .h(rem(GS_DIVIDER_H))
                            .flex()
                            .items_center()
                            .child(div().w_full().h(px(1.)).bg(rgba(t.border_subtle)))
                            .into_any_element(),
                    );
                }
                GlobalSearchRow::PdfLine {
                    tab_id,
                    display_page,
                    snippet,
                    matches,
                    ..
                } => {
                    let tid = *tab_id;
                    let page = *display_page;
                    let r_jump = root.clone();
                    let highlights = Self::merge_syntax_and_match_highlights(
                        snippet.len(),
                        t.text_primary,
                        &[],
                        matches,
                        current_match,
                        match_bg,
                        active_match_bg,
                    );
                    let styled = StyledText::new(snippet.clone()).with_highlights(highlights);
                    let has_active_match = matches.iter().any(|&(_, _, g)| g == current_match);
                    visible_elements.push(
                        div()
                            .id(format!("gs-pdf-{row_idx}"))
                            .absolute()
                            .left(px(0.))
                            .right(px(0.))
                            .top(px(y))
                            .h(rem(GS_PDF_LINE_H))
                            .flex()
                            .flex_row()
                            .items_center()
                            .cursor_pointer()
                            .bg(rgba(if has_active_match {
                                with_alpha(t.bg_hover, 0.55)
                            } else {
                                0x00000000
                            }))
                            .hover(|s| s.bg(rgba(with_alpha(t.bg_hover, 0.5))))
                            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                let _ = r_jump.update(cx, |root, cx| {
                                    root.global_search_jump_to_match(
                                        tid,
                                        0,
                                        0,
                                        Some(page),
                                        window,
                                        cx,
                                    );
                                });
                                cx.stop_propagation();
                            })
                            .child(
                                div()
                                    .w(rem(68.))
                                    .flex_shrink_0()
                                    .pr(rem(12.))
                                    .flex()
                                    .justify_end()
                                    .font_family(crate::theme::FONT_MONO)
                                    .text_xs()
                                    .text_color(rgba(t.text_faint))
                                    .child(format!("p.{}", page + 1)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .pr(rem(16.))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .font_family(crate::theme::FONT_TEXT)
                                    .text_size(rem(13.))
                                    .text_color(rgba(t.text_primary))
                                    .child(styled),
                            )
                            .into_any_element(),
                    );
                }
                GlobalSearchRow::FileSpacer => {}
            }
        }

        // Zed-style flush vertical scrollbar identical to text files.
        let active_match_y = gs
            .match_locs
            .get(current_match)
            .and_then(|loc| gs.row_y.get(loc.row_idx))
            .map(|&ry| {
                let frac = ((ry * scale) / total_height.max(1.0)).clamp(0.0, 1.0);
                (frac * viewport_h.max(1.0)).min((viewport_h - 2.0).max(0.0))
            });
        let scrollbar = (total_height > viewport_h + 1.0).then(|| {
            let track_h = viewport_h.max(1.0);
            let thumb_h = ((track_h / total_height) * track_h).clamp(24.0 * scale, track_h);
            let max_scroll = (total_height - track_h).max(1.0);
            let thumb_top = (scroll_y / max_scroll) * (track_h - thumb_h);
            let r_hover = root.clone();
            let r_click = root.clone();
            div()
                .id("global-search-scrollbar")
                .absolute()
                .top(px(0.))
                .bottom(px(0.))
                .right(px(0.))
                .w(px(8.))
                .cursor_pointer()
                .on_hover(move |hovered, _, cx| {
                    let _ = r_hover.update(cx, |this, cx| {
                        let next = *hovered;
                        if this.scrollbar_hovered != next {
                            this.scrollbar_hovered = next;
                            cx.notify();
                        }
                    });
                })
                .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, _, cx| {
                    let _ = r_click.update(cx, |this, cx| {
                        let top_chrome = (TOP_BAR_HEIGHT + TOOLBAR_HEIGHT) * this.ui_scale;
                        let rel_y = (ev.position.y.as_f32() - top_chrome).clamp(0.0, track_h);
                        let frac = ((rel_y - thumb_h * 0.5) / (track_h - thumb_h).max(1.0))
                            .clamp(0.0, 1.0);
                        if let Some(gs) = this.active_global_search_mut() {
                            gs.scroll_y = frac * max_scroll;
                            cx.notify();
                        }
                    });
                    cx.stop_propagation();
                })
                .child(
                    div()
                        .absolute()
                        .left(px(0.))
                        .right(px(0.))
                        .top(px(thumb_top))
                        .h(px(thumb_h))
                        .bg(rgba(t.text_secondary))
                        .opacity(if self.scrollbar_hovered { 0.30 } else { 0.16 }),
                )
                .when_some(active_match_y, |el, my| {
                    el.child(
                        div()
                            .absolute()
                            .left(px(0.))
                            .right(px(0.))
                            .top(px(my))
                            .h(px(2.))
                            .bg(rgba(t.accent)),
                    )
                })
        });

        let root_wheel = root.clone();
        div()
            .id("global-search-viewport")
            .relative()
            .ml(px(left_occ))
            .w(px(col_w))
            .h_full()
            .overflow_hidden()
            .bg(rgba(t.bg_canvas))
            .on_scroll_wheel(move |ev: &ScrollWheelEvent, _, cx| {
                let dy = match ev.delta {
                    ScrollDelta::Pixels(p) => p.y.as_f32(),
                    ScrollDelta::Lines(p) => p.y * 44.0,
                };
                let _ = root_wheel.update(cx, |root, cx| {
                    root.scroll_global_search(dy, viewport_h, cx);
                });
                cx.stop_propagation();
            })
            .children(visible_elements)
            .when_some(scrollbar, |el, bar| el.child(bar))
            .into_any_element()
    }

    /// Visual thumbnail-grid diff for historical PDF versions: shows Added
    /// (restored), Removed, Moved, and Unchanged pages with status badges.
    fn render_pdf_history_diff(
        &self,
        root: WeakEntity<RootView>,
        window: &Window,
        cx: &App,
    ) -> gpui::AnyElement {
        let Some(prev) = self.history_preview.as_ref() else {
            return div().into_any_element();
        };
        let Some(pdf_diff) = prev.pdf_diff.as_ref() else {
            return div().into_any_element();
        };
        let t = *crate::theme::active(cx);
        let is_dark = crate::theme::mode(cx) == ThemeMode::Dark;
        let thumb_bg = self
            .pdf_color_preset
            .palette(crate::theme::mode(cx))
            .map(|p| p.bg_rgba())
            .unwrap_or(0xffffffff);
        let (green_fg, green_bg, green_border) = if is_dark {
            (0x4ade80ff_u32, 0x16a34a26_u32, 0x4ade8088_u32)
        } else {
            (0x15803dff_u32, 0x16a34a1a_u32, 0x16a34a77_u32)
        };
        let (red_fg, red_bg, red_border) = if is_dark {
            (0xf87171ff_u32, 0xdc262626_u32, 0xf8717188_u32)
        } else {
            (0xb91c1cff_u32, 0xdc26261a_u32, 0xdc262677_u32)
        };
        let (amber_fg, amber_bg, amber_border) = if is_dark {
            (0xfbbf24ff_u32, 0xf59e0b24_u32, 0xfbbf2488_u32)
        } else {
            (0xb45309ff_u32, 0xf59e0b1a_u32, 0xd9770677_u32)
        };

        const ICON_PDF_MOVED: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24"><path d="M0 0h24v24H0z" fill="none"/><path fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M6 3v18M6 3l4 4M6 3L2 7m16 14V3m0 18l4-4m-4 4l-4-4"/></svg>"#;
        const CARD_OUTER_RADIUS: f32 = crate::theme::RADIUS_XL;
        const CARD_PADDING: f32 = 6.0;
        const INNER_RADIUS: f32 = CARD_OUTER_RADIUS - CARD_PADDING;

        let mut summary_pills: Vec<gpui::AnyElement> = Vec::new();
        if pdf_diff.added > 0 {
            summary_pills.push(
                div()
                    .px(px(8.))
                    .py(px(3.))
                    .rounded(px(INNER_RADIUS))
                    .bg(rgba(green_bg))
                    .font_family(crate::theme::FONT_MONO)
                    .text_xs()
                    .text_color(rgba(green_fg))
                    .child(format!("+{} added", pdf_diff.added))
                    .into_any_element(),
            );
        }
        if pdf_diff.removed > 0 {
            summary_pills.push(
                div()
                    .px(px(8.))
                    .py(px(3.))
                    .rounded(px(INNER_RADIUS))
                    .bg(rgba(red_bg))
                    .font_family(crate::theme::FONT_MONO)
                    .text_xs()
                    .text_color(rgba(red_fg))
                    .child(format!("-{} removed", pdf_diff.removed))
                    .into_any_element(),
            );
        }
        if pdf_diff.moved > 0 {
            summary_pills.push(
                div()
                    .px(px(8.))
                    .py(px(3.))
                    .rounded(px(INNER_RADIUS))
                    .bg(rgba(amber_bg))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.))
                    .font_family(crate::theme::FONT_MONO)
                    .text_xs()
                    .text_color(rgba(amber_fg))
                    .child(
                        svg()
                            .data(ICON_PDF_MOVED)
                            .w(px(12.))
                            .h(px(12.))
                            .text_color(rgba(amber_fg)),
                    )
                    .child(format!("{} moved", pdf_diff.moved))
                    .into_any_element(),
            );
        }
        if !pdf_diff.loading && summary_pills.is_empty() {
            summary_pills.push(
                div()
                    .px(px(8.))
                    .py(px(3.))
                    .rounded(px(INNER_RADIUS))
                    .bg(rgba(t.bg_hover))
                    .text_xs()
                    .text_color(rgba(t.text_muted))
                    .child("Identical pages")
                    .into_any_element(),
            );
        }

        let mut card_els: Vec<gpui::AnyElement> = Vec::with_capacity(pdf_diff.cards.len());
        for (idx, card) in pdf_diff.cards.iter().enumerate() {
            let (badge_text, badge_fg, badge_bg, border_col, card_opacity) = match card.kind {
                PdfPageDiffKind::Added { page_num } => (
                    format!("+ Page {page_num}"),
                    green_fg,
                    green_bg,
                    green_border,
                    1.0_f32,
                ),
                PdfPageDiffKind::Removed { page_num } => (
                    format!("- Removed (p.{page_num})"),
                    red_fg,
                    red_bg,
                    red_border,
                    0.6_f32,
                ),
                PdfPageDiffKind::Moved { from, to } => (
                    format!("p.{from} → p.{to}"),
                    amber_fg,
                    amber_bg,
                    amber_border,
                    1.0_f32,
                ),
                PdfPageDiffKind::Unchanged { page_num } => (
                    format!("Page {page_num}"),
                    t.text_muted,
                    t.bg_hover,
                    t.border_color,
                    0.92_f32,
                ),
            };

            card_els.push(
                div()
                    .id(format!("pdf-history-diff-card-{idx}"))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(CARD_PADDING))
                    .p(px(CARD_PADDING))
                    .rounded(px(CARD_OUTER_RADIUS))
                    .bg(rgba(t.bg_elevated))
                    .border_1()
                    .border_color(rgba(border_col))
                    .child(
                        div()
                            .w(px(card.thumb_w))
                            .h(px(card.thumb_h))
                            .rounded(px(INNER_RADIUS))
                            .overflow_hidden()
                            .border_1()
                            .border_color(rgba(t.border_color))
                            .bg(rgba(thumb_bg))
                            .opacity(card_opacity)
                            .when_some(card.image.clone(), |d, img_handle| {
                                d.child(
                                    gpui::img(gpui::ImageSource::Render(img_handle))
                                        .size_full()
                                        .rounded(px((INNER_RADIUS - 1.0).max(2.0)))
                                        .object_fit(gpui::ObjectFit::Fill),
                                )
                            }),
                    )
                    .child(
                        div()
                            .w(px(card.thumb_w))
                            .py(px(4.))
                            .px(px(6.))
                            .rounded(px(INNER_RADIUS))
                            .bg(rgba(badge_bg))
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .gap(px(4.))
                            .overflow_hidden()
                            .font_family(crate::theme::FONT_MONO)
                            .text_xs()
                            .text_color(rgba(badge_fg))
                            .whitespace_nowrap()
                            .when(matches!(card.kind, PdfPageDiffKind::Moved { .. }), |d| {
                                d.child(
                                    svg()
                                        .data(ICON_PDF_MOVED)
                                        .w(px(11.))
                                        .h(px(11.))
                                        .flex_shrink_0()
                                        .text_color(rgba(badge_fg)),
                                )
                            })
                            .child(badge_text),
                    )
                    .into_any_element(),
            );
        }

        let (left_occ, right_occ) = self.dock_occupancy();
        let scroll_offset = prev.scroll_offset;
        let view_h = (window.viewport_size().height.as_f32()
            - TOP_BAR_HEIGHT
            - TOOLBAR_HEIGHT
            - BOTTOM_BAR_HEIGHT)
            .max(120.0);
        let root_wheel = root.clone();

        div()
            .id("pdf-history-diff-viewport")
            .relative()
            .flex_1()
            .size_full()
            .pl(px(left_occ))
            .pr(px(right_occ))
            .overflow_hidden()
            .bg(rgba(t.bg_canvas))
            .on_scroll_wheel(move |ev: &gpui::ScrollWheelEvent, _, cx| {
                let dy = match ev.delta {
                    gpui::ScrollDelta::Lines(l) => l.y * 44.0,
                    gpui::ScrollDelta::Pixels(p) => p.y.as_f32(),
                };
                let _ = root_wheel.update(cx, |root, cx| {
                    root.scroll_history_diff(dy, view_h, cx);
                });
                cx.stop_propagation();
            })
            .child(
                div()
                    .relative()
                    .top(px(-scroll_offset))
                    .w_full()
                    .px(px(28.))
                    .py(px(22.))
                    .flex()
                    .flex_col()
                    .gap(px(18.))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .gap(px(10.))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgba(t.text_primary))
                                    .child(prev.title.clone()),
                            )
                            .children(summary_pills),
                    )
                    .when(pdf_diff.loading, |d| {
                        d.child(
                            div()
                                .text_sm()
                                .text_color(rgba(t.text_muted))
                                .child("Comparing PDF pages…"),
                        )
                    })
                    .when(!pdf_diff.loading, |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .items_start()
                                .gap(px(18.))
                                .children(card_els),
                        )
                    }),
            )
            .into_any_element()
    }

    /// Virtualized inline word-level diff canvas shown when a saved version is
    /// selected in the Version History sidebar: uses the exact full-width
    /// alignment of normal text/code files, with clean red strikethrough and
    /// green inline word highlights (and optional Typst PDF split preview).
    fn render_history_diff_preview(
        &mut self,
        root: WeakEntity<RootView>,
        geo: &PreviewGeometry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        // PDF visual page-level diff grid.
        if self
            .history_preview
            .as_ref()
            .is_some_and(|p| p.pdf_diff.is_some())
        {
            return self.render_pdf_history_diff(root, window, cx);
        }

        let Some((
            version_id,
            file_path,
            target_text,
            scroll_offset,
            total_lines,
        )) = self.history_preview.as_ref().map(|p| {
            (
                p.version_id,
                p.file_path.clone(),
                p.target_text.clone(),
                p.scroll_offset,
                p.diff.lines.len(),
            )
        })
        else {
            return div().into_any_element();
        };
        let t = *crate::theme::active(cx);
        let is_dark = crate::theme::mode(cx) == ThemeMode::Dark;
        let is_code = is_code_path(&file_path);
        let is_markdown = markdown::is_markdown_path(&file_path);
        let md_mode = if is_markdown {
            self.markdown_mode
        } else {
            MarkdownViewMode::Plain
        };
        let is_typst_split = typst_view::is_typst_path(&file_path) && self.typst_split_view;
        let is_svg_split = svg_view::is_svg_path(&file_path) && self.svg_split_view;
        let is_md_split = is_markdown && md_mode == MarkdownViewMode::Split;
        let has_split = is_typst_split || is_svg_split || is_md_split;

        let (left_occ, right_occ) = self.dock_occupancy();
        let full_col = (window.viewport_size().width.as_f32() - left_occ - right_occ).max(0.0);
        let left_w = if has_split { geo.col_w } else { full_col };
        let right_w = if has_split {
            (full_col - geo.col_w - 1.0).max(240.0)
        } else {
            0.0
        };

        if is_typst_split {
            self.schedule_typst_compile_source(
                version_id,
                target_text.clone(),
                Some(file_path.clone()),
                t.bg_canvas,
                t.text_primary,
                cx,
            );
        }

        let scroll_view_h = Self::viewport_h(window).max(80.0);
        let (removed_bg, removed_fg, added_bg, added_fg) = if is_dark {
            (0x5c1d1dff_u32, 0xfca5a5ff_u32, 0x16422bff_u32, 0x86efacff_u32)
        } else {
            (0xfee2e2ff_u32, 0xb91c1cff_u32, 0xdcfce7ff_u32, 0x15803dff_u32)
        };

        let font_family = if is_code {
            crate::theme::FONT_MONO
        } else if is_markdown {
            self.md_font.family()
        } else {
            crate::theme::FONT_TEXT
        };
        let scale = self.ui_scale;
        let font_sz = PREVIEW_FONT_SIZE * scale;
        let line_h = PREVIEW_LINE_HEIGHT * scale;
        let top_pad = PREVIEW_TOP_PAD * scale;
        let gutter_w = if is_code {
            LINE_NUMBER_GUTTER_WIDTH * scale
        } else {
            0.0
        };
        let text_left_rel = (preview_text_left(geo) - left_occ).max(0.0);

        let total_h = total_lines as f32 * line_h + top_pad * 2.0;
        let max_scroll = (total_h - scroll_view_h).max(0.0);
        let scroll = scroll_offset.clamp(0.0, max_scroll);

        // Virtualize: build ONLY the rows visible in the viewport (~30-45 rows).
        let start_row = ((scroll - top_pad).max(0.0) / line_h).floor() as usize;
        let visible_count = (scroll_view_h / line_h).ceil() as usize + 3;
        let end_row = (start_row + visible_count).min(total_lines);
        let offset_y = top_pad + start_row as f32 * line_h - scroll;

        // Track fenced code blocks up to `start_row` when rendering Markdown Live Preview.
        let (mut in_md_fence, mut md_fence_lang) = if is_markdown && md_mode == MarkdownViewMode::Stacked {
            let preview = self.history_preview.as_ref().unwrap();
            let mut in_f = false;
            let mut lang: Option<String> = None;
            for line in preview.diff.lines.iter().take(start_row) {
                if let [crate::history::DiffSegment::Unchanged(s)] = line.segments.as_slice() {
                    if markdown::is_fence_line(s) {
                        if in_f {
                            in_f = false;
                            lang = None;
                        } else {
                            in_f = true;
                            lang = markdown::fence_language(s);
                        }
                    }
                }
            }
            (in_f, lang)
        } else {
            (false, None)
        };

        let search_active = self.search_open && !self.search_query.is_empty();
        let search_opts = self.search_options();
        let search_query = self.search_query.clone();
        let search_match_bg = if is_dark { 0xf59e0b66_u32 } else { 0xfde047aa_u32 };
        let search_cur_line: Option<usize> = if search_active {
            self.search_text_matches
                .get(self.search_current)
                .and_then(|m| {
                    self.tabs
                        .get(self.active_tab)
                        .and_then(|tab| self.editors.get(&tab.id))
                        .map(|ed| ed.char_to_line(ed.byte_to_char(m.start)) + 1)
                })
        } else {
            None
        };
        let search_cur_bg = if is_dark { 0xf59e0bb8_u32 } else { 0xfacc15ee_u32 };

        let preview = self.history_preview.as_ref().unwrap();
        let row_elements: Vec<gpui::AnyElement> = (start_row..end_row)
            .map(|idx| {
                let line = &preview.diff.lines[idx];
                // In Markdown Live Preview (Stacked) mode, render unchanged lines
                // with full formatted Markdown (unless Ctrl+F is active on this line
                // so search highlights remain clearly visible).
                if is_markdown && md_mode == MarkdownViewMode::Stacked && !search_active {
                    if let [crate::history::DiffSegment::Unchanged(s)] = line.segments.as_slice() {
                        let is_fence = markdown::is_fence_line(s);
                        let line_in_code = in_md_fence && !is_fence;
                        let lang_for_line = md_fence_lang.clone();
                        if is_fence {
                            if in_md_fence {
                                in_md_fence = false;
                                md_fence_lang = None;
                            } else {
                                in_md_fence = true;
                                md_fence_lang = markdown::fence_language(s);
                            }
                        }
                        return div()
                            .w_full()
                            .pl(px(text_left_rel))
                            .pr(rem(16.))
                            .child(markdown::render_markdown_wrapped_row(
                                s,
                                0,
                                s,
                                true,
                                line_in_code,
                                lang_for_line.as_deref(),
                                is_dark,
                                markdown::QuotePos::default(),
                                line_h,
                                font_sz,
                                self.md_font.family(),
                                false,
                                &t,
                                None,
                            ))
                            .into_any_element();
                    }
                }

                let is_cur_match_line = search_cur_line.is_some() && line.line_no == search_cur_line;
                let hl_bg = if is_cur_match_line {
                    search_cur_bg
                } else {
                    search_match_bg
                };
                let make_text = |s: &str| -> gpui::AnyElement {
                    if search_active {
                        if let Ok(ms) = find_text_matches(s, &search_query, search_opts, None) {
                            if !ms.is_empty() {
                                let highlights: Vec<(std::ops::Range<usize>, HighlightStyle)> = ms
                                    .into_iter()
                                    .map(|m| {
                                        (
                                            m.start..m.end,
                                            HighlightStyle {
                                                background_color: Some(Hsla::from(rgba(hl_bg))),
                                                ..Default::default()
                                            },
                                        )
                                    })
                                    .collect();
                                return StyledText::new(s.to_string())
                                    .with_highlights(highlights)
                                    .into_any_element();
                            }
                        }
                    }
                    div().child(s.to_string()).into_any_element()
                };

                let line_label = line.line_no.map(|n| n.to_string()).unwrap_or_default();
                div()
                    .w_full()
                    .h(px(line_h))
                    .overflow_hidden()
                    .flex()
                    .flex_row()
                    .items_center()
                    .when(is_code, |row| {
                        row.child(
                            div()
                                .w(px(gutter_w))
                                .flex_shrink_0()
                                .pr(rem(24.))
                                .pl(rem(8.))
                                .text_right()
                                .font_family(crate::theme::FONT_MONO)
                                .text_sm()
                                .text_color(rgba(t.text_secondary))
                                .child(line_label),
                        )
                    })
                    .when(!is_code, |row| {
                        row.pl(px(text_left_rel))
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .pr(rem(16.))
                            .flex()
                            .flex_row()
                            .items_center()
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .font_family(font_family)
                            .text_size(px(font_sz))
                            .children(line.segments.iter().map(|seg| match seg {
                                crate::history::DiffSegment::Unchanged(s) => div()
                                    .flex_shrink_0()
                                    .text_color(rgba(t.text_primary))
                                    .child(make_text(s))
                                    .into_any_element(),
                                crate::history::DiffSegment::Removed(s) => div()
                                    .flex_shrink_0()
                                    .px(rem(3.))
                                    .rounded(rem(4.))
                                    .bg(rgba(removed_bg))
                                    .text_color(rgba(removed_fg))
                                    .line_through()
                                    .child(make_text(s))
                                    .into_any_element(),
                                crate::history::DiffSegment::Added(s) => div()
                                    .flex_shrink_0()
                                    .px(rem(3.))
                                    .rounded(rem(4.))
                                    .bg(rgba(added_bg))
                                    .text_color(rgba(added_fg))
                                    .child(make_text(s))
                                    .into_any_element(),
                            })),
                    )
                    .into_any_element()
            })
            .collect();

        let right_split_pane: Option<gpui::AnyElement> = if is_typst_split {
            Some(typst_view::render_typst_preview_pane(
                self.typst_compiled_doc.as_ref(),
                right_w,
                self.typst_selection,
                self.typst_error_copied,
                self.typst_page_bounds.clone(),
                root.clone(),
                &t,
            ))
        } else if is_svg_split {
            let tab_id = self.tabs.get(self.active_tab).map(|tab| tab.id).unwrap_or(0);
            Some(self.render_svg_preview_pane(tab_id, &target_text, cx))
        } else if is_md_split {
            // Render the historical Markdown version's visible lines in lockstep.
            let target_lines: Vec<&str> = target_text.lines().collect();
            let md_start = start_row.min(target_lines.len());
            let md_end = end_row.min(target_lines.len());
            let mut in_f = false;
            let mut lang: Option<String> = None;
            for &lt in target_lines.iter().take(md_start) {
                if markdown::is_fence_line(lt) {
                    if in_f {
                        in_f = false;
                        lang = None;
                    } else {
                        in_f = true;
                        lang = markdown::fence_language(lt);
                    }
                }
            }
            let md_rows: Vec<gpui::AnyElement> = target_lines[md_start..md_end]
                .iter()
                .map(|&lt| {
                    let is_fence = markdown::is_fence_line(lt);
                    let line_in_code = in_f && !is_fence;
                    let lang_for_line = lang.clone();
                    if is_fence {
                        if in_f {
                            in_f = false;
                            lang = None;
                        } else {
                            in_f = true;
                            lang = markdown::fence_language(lt);
                        }
                    }
                    markdown::render_markdown_wrapped_row(
                        lt,
                        0,
                        lt,
                        true,
                        line_in_code,
                        lang_for_line.as_deref(),
                        is_dark,
                        markdown::QuotePos::default(),
                        line_h,
                        font_sz,
                        self.md_font.family(),
                        false,
                        &t,
                        None,
                    )
                })
                .collect();
            let root_wheel_r = root.clone();
            Some(
                div()
                    .id("history-md-split-pane")
                    .relative()
                    .w_full()
                    .h_full()
                    .overflow_hidden()
                    .bg(rgba(t.bg_canvas))
                    .on_scroll_wheel(move |ev: &ScrollWheelEvent, _, cx| {
                        let dy = match ev.delta {
                            ScrollDelta::Pixels(p) => p.y.as_f32(),
                            ScrollDelta::Lines(p) => p.y * line_h * 2.5,
                        };
                        let _ = root_wheel_r.update(cx, |root, cx| {
                            root.scroll_history_diff(dy, scroll_view_h, cx);
                        });
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .absolute()
                            .left(px(0.))
                            .right(px(0.))
                            .top(px(offset_y))
                            .px(px(MIN_COLUMN_MARGIN))
                            .flex()
                            .flex_col()
                            .children(md_rows),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };

        let root_wheel = root.clone();
        div()
            .id("history-diff-viewport")
            .ml(px(left_occ))
            .w(px(full_col))
            .h_full()
            .min_h_0()
            .overflow_hidden()
            .bg(rgba(t.bg_canvas))
            .flex()
            .flex_row()
            .child(
                div()
                    .id("history-diff-scroll")
                    .relative()
                    .w(px(left_w))
                    .h_full()
                    .min_h_0()
                    .overflow_hidden()
                    .on_scroll_wheel(move |ev: &ScrollWheelEvent, _, cx| {
                        let dy = match ev.delta {
                            ScrollDelta::Pixels(p) => p.y.as_f32(),
                            ScrollDelta::Lines(p) => p.y * line_h * 2.5,
                        };
                        let _ = root_wheel.update(cx, |root, cx| {
                            root.scroll_history_diff(dy, scroll_view_h, cx);
                        });
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .absolute()
                            .left(px(0.))
                            .right(px(0.))
                            .top(px(offset_y))
                            .flex()
                            .flex_col()
                            .children(row_elements),
                    ),
            )
            .when_some(right_split_pane, |container, pane| {
                container
                    .child(
                        div()
                            .w(px(1.))
                            .h_full()
                            .flex_shrink_0()
                            .bg(rgba(t.border_subtle)),
                    )
                    .child(
                        div()
                            .w(px(right_w))
                            .h_full()
                            .min_h_0()
                            .overflow_hidden()
                            .child(pane),
                    )
            })
            .into_any_element()
    }

    fn render_preview(
        &mut self,
        root: WeakEntity<RootView>,
        wrap_cache: Option<Rc<EditorWrapCache>>,
        split_wrap_cache: Option<Rc<EditorWrapCache>>,
        focus: FocusHandle,
        geo: &PreviewGeometry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let (tab_id, title, image_path) = self
            .tabs
            .get(self.active_tab)
            .map(|tab| (Some(tab.id), tab.title.clone(), tab.path.clone()))
            .unwrap_or((None, String::new(), None));
        if title == "Welcome" {
            return self.render_welcome(root, cx);
        }
        if image_path.is_none() && title == "Global Search" {
            return self.render_global_search(root, window, cx);
        }
        if viewer_kind(image_path.as_deref()) == ViewerKind::Image {
            let Some(path) = image_path.as_deref() else {
                unreachable!("image viewer requires a file path");
            };
            return self.render_image_preview(path, root, window, cx);
        }
        if self.history_preview.is_some() {
            return self.render_history_diff_preview(root, geo, window, cx);
        }
        if viewer_kind(image_path.as_deref()) == ViewerKind::Pdf {
            let Some(path) = image_path.as_deref() else { unreachable!("pdf viewer requires a file path"); };
            return self.render_pdf_preview(path, root, window, cx);
        }
        let t = *crate::theme::active(cx);
        let is_svg_split = (image_path.as_deref().is_some_and(svg_view::is_svg_path)
            && self.svg_split_view)
            || (image_path.as_deref().is_some_and(typst_view::is_typst_path)
                && self.typst_split_view);
        let svg_split_pane: Option<gpui::AnyElement> = if is_svg_split {
            if let Some(id) = tab_id {
                if image_path.as_deref().is_some_and(typst_view::is_typst_path) {
                    self.schedule_typst_compile(
                        id,
                        image_path.clone(),
                        t.bg_canvas,
                        t.text_primary,
                        cx,
                    );
                    let (left_occ, right_occ) = self.dock_occupancy();
                    let full_col =
                        (window.viewport_size().width.as_f32() - left_occ - right_occ).max(0.0);
                    let right_w = (full_col - geo.col_w - 1.0).max(240.0);
                    Some(typst_view::render_typst_preview_pane(
                        self.typst_compiled_doc.as_ref(),
                        right_w,
                        self.typst_selection,
                        self.typst_error_copied,
                        self.typst_page_bounds.clone(),
                        root.clone(),
                        &t,
                    ))
                } else {
                    let raw = self
                        .editors
                        .get(&id)
                        .map(|e| e.text_string())
                        .unwrap_or_default();
                    Some(self.render_svg_preview_pane(id, &raw, cx))
                }
            } else {
                None
            }
        } else {
            None
        };
        let is_dark = crate::theme::mode(cx) == ThemeMode::Dark;
        let active_path = image_path.unwrap_or_default();
        let is_code = is_code_path(&active_path);
        let is_markdown = markdown::is_markdown_path(&active_path);
        let md_mode = if is_markdown {
            self.markdown_mode
        } else {
            MarkdownViewMode::Plain
        };
        let highlight = (is_code && self.syntax_highlighting) || is_markdown;
        let preview_ext = std::path::Path::new(&active_path)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let scale = self.ui_scale;
        let font_sz = PREVIEW_FONT_SIZE * scale;
        let line_h = PREVIEW_LINE_HEIGHT * scale;
        let top_pad = PREVIEW_TOP_PAD * scale;
        let caret_h = CARET_HEIGHT * scale;
        let show_line_numbers = self.line_numbers && is_code;
        let gutter_width = if show_line_numbers { LINE_NUMBER_GUTTER_WIDTH * scale } else { 0.0 };

        let ed = tab_id.and_then(|id| self.editors.get(&id));
        let has_selection = ed.is_some_and(|e| e.selection_range().is_some());
        let caret_visible_now = self.caret_visible();
        self.last_caret_visible = caret_visible_now;
        let show_caret =
            caret_visible_now && !has_selection && !(self.search_open && self.search_focused.is_some());

        let left_total_rows = match (&wrap_cache, ed) {
            (Some(wrap), _) => wrap.rows.len().max(1),
            (None, Some(e)) => e.len_lines().max(1),
            (None, None) => 1,
        };
        let right_total_rows = if md_mode == MarkdownViewMode::Split {
            split_wrap_cache
                .as_ref()
                .map(|w| w.rows.len().max(1))
                .unwrap_or(left_total_rows)
        } else {
            0
        };
        let total_rows = left_total_rows
            .max(right_total_rows)
            .max(self.scroll_content_rows)
            .max(1);

        // Scrollbar geometry (Zed-style: thick low-opacity thumb + a 2px
        // accent line at the cursor row).
        let view_h = Self::viewport_h(window);
        let total_h = content_height_for_rows(total_rows, scale);
        let offset = self.scroll_offset.min((total_h - view_h).max(0.0));
        let start_row = (offset / line_h).floor() as usize;
        let visible_count = (view_h / line_h).ceil() as usize + 2;
        let end_row = (start_row + visible_count).min(left_total_rows);
        let top_offset = offset - start_row as f32 * line_h;
        let show_scroll = total_h > view_h;
        let max_x = if geo.measure == f32::MAX {
            (self.scroll_x_content_w - geo.text_width).max(0.0)
        } else {
            0.0
        };
        let offset_x = if geo.measure == f32::MAX {
            self.scroll_x.clamp(0.0, max_x)
        } else {
            0.0
        };
        let show_scroll_x = geo.measure == f32::MAX && max_x > 1.0;
        // Flush with the left edge of the editor column and the right vertical
        // scrollbar, matching the vertical scrollbar's exact geometry.
        let track_w_x = (geo.col_w - if show_scroll { 8.0 } else { 0.0 }).max(0.0);
        let thumb_w_x = if show_scroll_x && self.scroll_x_content_w > 0.0 {
            (geo.text_width / self.scroll_x_content_w * track_w_x)
                .max(24.0)
                .min(track_w_x)
        } else {
            0.0
        };
        let thumb_left_x = if show_scroll_x && max_x > 0.0 {
            (offset_x / max_x) * (track_w_x - thumb_w_x).max(0.0)
        } else {
            0.0
        };
        let track_h = view_h.max(0.0);
        let thumb_h = if show_scroll {
            (view_h / total_h * track_h).max(24.0).min(track_h)
        } else {
            0.0
        };
        let thumb_top = if show_scroll {
            let max = (total_h - view_h).max(0.0);
            if max <= 0.0 {
                0.0
            } else {
                (offset / max) * (track_h - thumb_h).max(0.0)
            }
        } else {
            0.0
        };

        let (cur_line, cur_byte) = ed.map(|e| e.cursor_line_byte()).unwrap_or((0, 0));
        let sel_chars = ed.and_then(|e| e.selection_range());
        let cursor_row_idx = if let Some(wrap) = &wrap_cache {
            let first = wrap.rows.partition_point(|&(l, _, _)| l < cur_line);
            let mut found = first.min(wrap.rows.len().saturating_sub(1));
            for (offset_i, &(l, rs, re)) in wrap.rows[first..].iter().enumerate() {
                if l != cur_line {
                    break;
                }
                found = first + offset_i;
                if rs <= cur_byte && cur_byte <= re {
                    break;
                }
            }
            found
        } else {
            cur_line.min(total_rows - 1)
        };
        let cursor_y = if show_scroll && total_h > 0.0 {
            ((cursor_row_idx as f32 * line_h + line_h / 2.0) / total_h)
                * track_h
        } else {
            0.0
        };

        // Build only the rows currently visible in the viewport: syntax
        // highlighting and glyph shaping never run for off-screen lines.
        let primary_hsla = Hsla::from(rgba(t.text_primary));
        // Build or reuse the O(log F) fence line index once per edit so scrolling
        // never scans lines `0..first_buf_line` on every frame.
        let fence_lines: Rc<Vec<(usize, Option<String>)>> = if md_mode != MarkdownViewMode::Plain {
            let key = (self.active_tab, self.editor_version);
            if self.cached_fence_key == key {
                self.cached_fence_lines.clone()
            } else {
                let mut fences = Vec::new();
                if let Some(ed_ref) = ed {
                    for l in 0..ed_ref.len_lines() {
                        let lt = ed_ref.line_text(l);
                        if markdown::is_fence_line(&lt) {
                            fences.push((l, markdown::fence_language(&lt)));
                        }
                    }
                }
                let rc = Rc::new(fences);
                self.cached_fence_lines = rc.clone();
                self.cached_fence_key = key;
                rc
            }
        } else {
            Rc::new(Vec::new())
        };
        let fence_state_before = |line: usize| -> (bool, Option<String>) {
            let count = fence_lines.partition_point(|(l, _)| *l < line);
            if count % 2 == 1 {
                (true, fence_lines[count - 1].1.clone())
            } else {
                (false, None)
            }
        };

        let code_indent_width = if is_code {
            ed.map(|e| detect_indent_width(e, &preview_ext)).unwrap_or(4)
        } else {
            4
        };
        let indent_step_px = if is_code {
            let space_w = measure_text(
                window,
                " ",
                primary_hsla,
                font_sz,
                FontWeight::NORMAL,
                crate::theme::FONT_MONO,
            );
            space_w * code_indent_width as f32
        } else {
            0.0
        };
        let line_indent_levels = |ed: &EditorState, line_idx: usize, iw: usize| -> usize {
            let leading_cols = |s: &str| -> Option<usize> {
                let mut cols = 0usize;
                for ch in s.chars() {
                    match ch {
                        ' ' => cols += 1,
                        '\t' => cols += iw,
                        _ => return Some(cols / iw),
                    }
                }
                None // blank / whitespace-only line
            };
            if line_idx >= ed.len_lines() {
                return 0;
            }
            if let Some(lvl) = leading_cols(&ed.line_text(line_idx)) {
                return lvl;
            }
            // Blank line: bridge smoothly between nearest non-blank lines above and below.
            let mut above = 0usize;
            for back in 1..=64 {
                if line_idx < back {
                    break;
                }
                if let Some(lvl) = leading_cols(&ed.line_text(line_idx - back)) {
                    above = lvl;
                    break;
                }
            }
            let mut below = 0usize;
            let total = ed.len_lines();
            for fwd in 1..=64 {
                if line_idx + fwd >= total {
                    break;
                }
                if let Some(lvl) = leading_cols(&ed.line_text(line_idx + fwd)) {
                    below = lvl;
                    break;
                }
            }
            above.min(below)
        };

        let mut visible_rows: Vec<VisibleRow> = Vec::with_capacity(end_row.saturating_sub(start_row));
        if let Some(ed) = ed {
            // O(log F) lookup of fenced code block state before the first visible line.
            let (mut in_code_block, mut code_block_lang) =
                if md_mode != MarkdownViewMode::Plain && start_row < end_row {
                    let first_buf_line = if let Some(wrap) = &wrap_cache {
                        wrap.rows.get(start_row).map(|r| r.0).unwrap_or(0)
                    } else {
                        start_row
                    };
                    fence_state_before(first_buf_line)
                } else {
                    (false, None)
                };

            let all_sels = ed.all_selection_ranges();
            let all_cursor_chars = ed.all_cursor_positions();
            let mut cached_line_no: Option<usize> = None;
            let mut cached_line_text = String::new();
            let mut cached_spans: Vec<(u32, usize, usize)> = Vec::new();
            let mut cached_sel_bytes: Vec<(usize, usize)> = Vec::new();
            let mut cached_cursor_bytes: Vec<usize> = Vec::new();
            let mut cached_indent_guides: usize = 0;
            let mut cached_in_code_block = in_code_block;
            let mut cached_code_lang = code_block_lang.clone();

            for row_idx in start_row..end_row {
                let (buffer_line, rs, re) = if let Some(wrap) = &wrap_cache {
                    if row_idx < wrap.rows.len() {
                        wrap.rows[row_idx]
                    } else {
                        (0, 0, 0)
                    }
                } else {
                    (row_idx, 0, usize::MAX)
                };

                if cached_line_no != Some(buffer_line) {
                    cached_line_no = Some(buffer_line);
                    cached_line_text = if buffer_line < ed.len_lines() {
                        ed.line_text(buffer_line)
                    } else {
                        String::new()
                    };
                    cached_indent_guides = if is_code {
                        line_indent_levels(ed, buffer_line, code_indent_width)
                    } else {
                        0
                    };
                    if md_mode != MarkdownViewMode::Plain {
                        if markdown::is_fence_line(&cached_line_text) {
                            cached_in_code_block = in_code_block;
                            cached_code_lang = None;
                            if in_code_block {
                                in_code_block = false;
                                code_block_lang = None;
                            } else {
                                in_code_block = true;
                                code_block_lang = markdown::fence_language(&cached_line_text);
                            }
                        } else {
                            cached_in_code_block = in_code_block;
                            cached_code_lang = code_block_lang.clone();
                        }
                    }
                    cached_spans = if is_markdown {
                        markdown::markdown_symbol_spans(
                            &cached_line_text,
                            t.text_faint,
                            t.accent,
                            t.text_primary,
                        )
                    } else if highlight {
                        highlight_line_spans(&cached_line_text, &preview_ext, is_dark, t.text_primary)
                    } else {
                        Vec::new()
                    };
                    cached_sel_bytes.clear();
                    cached_cursor_bytes.clear();
                    if buffer_line < ed.len_lines() {
                        let ls = ed.line_start_char(buffer_line);
                        let llen = ed.line_char_len(buffer_line);
                        let le = ls + llen;
                        for &(a, b) in &all_sels {
                            if b <= ls {
                                continue;
                            }
                            if a >= le {
                                break;
                            }
                            let o0 = a.max(ls);
                            let o1 = b.min(le);
                            if o0 < o1 {
                                cached_sel_bytes.push((
                                    EditorState::col_to_bytes(&cached_line_text, o0 - ls),
                                    EditorState::col_to_bytes(&cached_line_text, o1 - ls),
                                ));
                            }
                        }
                        for &cpos in &all_cursor_chars {
                            if cpos < ls {
                                continue;
                            }
                            if cpos > le {
                                break;
                            }
                            cached_cursor_bytes.push(EditorState::col_to_bytes(
                                &cached_line_text,
                                cpos - ls,
                            ));
                        }
                    }
                }

                let row_rs = rs.min(cached_line_text.len());
                let row_re = re.min(cached_line_text.len());
                let row_slice = &cached_line_text[row_rs..row_re];
                let highlights = if highlight {
                    row_highlights(row_rs, row_re, t.text_primary, &cached_spans)
                } else {
                    Vec::new()
                };
                let is_last_row_of_line = row_re >= cached_line_text.len();
                let cursors_on_row: Vec<usize> = cached_cursor_bytes
                    .iter()
                    .copied()
                    .filter(|&cb| {
                        row_rs <= cb && (cb < row_re || (is_last_row_of_line && cb == row_re))
                    })
                    .collect();
                let sels_on_row: Vec<(usize, usize)> = cached_sel_bytes
                    .iter()
                    .filter_map(|&(s0, s1)| {
                        let a = s0.max(row_rs);
                        let b = s1.min(row_re);
                        (a < b).then(|| (a - row_rs, b - row_rs))
                    })
                    .collect();

                let (carets, sels_px) = if !cursors_on_row.is_empty() || !sels_on_row.is_empty() {
                    let shaped = if row_slice.is_empty() {
                        None
                    } else {
                        Some(shape_row(
                            window,
                            row_slice,
                            primary_hsla,
                            font_sz,
                            FontWeight::NORMAL,
                            if is_code || in_code_block {
                                crate::theme::FONT_MONO
                            } else if is_markdown {
                                self.md_font.family()
                            } else {
                                crate::theme::FONT_TEXT
                            },
                        ))
                    };
                    let ch = (font_sz + 4.0 * scale).min(line_h - 2.0);
                    let carets: Vec<(f32, f32)> = cursors_on_row
                        .into_iter()
                        .map(|cb| {
                            let rel = (cb - row_rs).min(row_slice.len());
                            let x = shaped
                                .as_ref()
                                .map(|sh| sh.x_for_index(rel).as_f32())
                                .unwrap_or(0.0);
                            (x, ch)
                        })
                        .collect();
                    let sels_px: Vec<(f32, f32)> = if let Some(sh) = shaped.as_ref() {
                        sels_on_row
                            .into_iter()
                            .map(|(a, b)| (sh.x_for_index(a).as_f32(), sh.x_for_index(b).as_f32()))
                            .collect()
                    } else {
                        Vec::new()
                    };
                    (carets, sels_px)
                } else {
                    (Vec::new(), Vec::new())
                };

                visible_rows.push(VisibleRow {
                    text: row_slice.to_string(),
                    row_byte_start: row_rs,
                    highlights,
                    buffer_line,
                    is_first_wrap_row: row_rs == 0,
                    is_last_wrap_row: is_last_row_of_line,
                    in_code_block: cached_in_code_block,
                    code_lang: cached_code_lang.clone(),
                    carets,
                    sels_px,
                    indent_guides: if row_rs == 0 { cached_indent_guides } else { 0 },
                });
            }
        } else {
            visible_rows.push(VisibleRow {
                text: String::new(),
                row_byte_start: 0,
                highlights: Vec::new(),
                buffer_line: 0,
                is_first_wrap_row: true,
                is_last_wrap_row: true,
                in_code_block: false,
                code_lang: None,
                carets: vec![(0.0, caret_h)],
                sels_px: Vec::new(),
                indent_guides: 0,
            });
        }

        // In Split mode, virtualize the right-hand rendered Markdown preview
        // from `split_wrap_cache` (wrapped independently to the right pane's
        // own width) over the exact same `start_row..right_end_row` slice as
        // the left pane so both sides scroll together in lockstep at 60fps
        // with zero text overlap.
        let split_preview_rows: Option<Vec<gpui::AnyElement>> = if md_mode == MarkdownViewMode::Split {
            if let (Some(ed_ref), Some(sw)) = (ed, split_wrap_cache.as_ref()) {
                let right_end = (start_row + visible_count).min(sw.rows.len());
                let mut elements: Vec<gpui::AnyElement> =
                    Vec::with_capacity(right_end.saturating_sub(start_row));
                let first_buf = sw.rows.get(start_row).map(|r| r.0).unwrap_or(0);
                let (mut in_fence, mut fence_lang) = fence_state_before(first_buf);
                let mut last_checked_buf: Option<usize> = None;
                let mut cached_full = String::new();
                for r_idx in start_row..right_end {
                    let (buf_line, rs, re) = sw.rows[r_idx];
                    let is_first = r_idx == 0 || sw.rows[r_idx - 1].0 != buf_line;
                    let is_last = r_idx + 1 >= sw.rows.len() || sw.rows[r_idx + 1].0 != buf_line;
                    if last_checked_buf != Some(buf_line) {
                        cached_full = ed_ref.line_text(buf_line);
                        if markdown::is_fence_line(&cached_full) {
                            if in_fence {
                                in_fence = false;
                                fence_lang = None;
                            } else {
                                in_fence = true;
                                fence_lang = markdown::fence_language(&cached_full);
                            }
                        }
                        last_checked_buf = Some(buf_line);
                    }
                    let is_fence = markdown::is_fence_line(&cached_full);
                    let line_in_code = in_fence && !is_fence;
                    let rs = rs.min(cached_full.len());
                    let re = re.min(cached_full.len());
                    let row_slice = &cached_full[rs..re];

                    if !line_in_code && !is_fence && cached_full.contains('|') {
                        let kind = table_row_kind(ed_ref, buf_line);
                        if kind != markdown::TableRowKind::None {
                            elements.push(markdown::render_markdown_table_line(
                                &cached_full,
                                kind,
                                is_first,
                                line_h,
                                font_sz,
                                self.md_font.family(),
                                &t,
                            ));
                            continue;
                        }
                    }

                    let q_pos = if line_in_code {
                        code_pos_for_row(ed_ref, buf_line, is_first, is_last)
                    } else {
                        quote_pos_for_row(ed_ref, buf_line, is_first, is_last)
                    };
                    let task_checkbox = if is_first {
                        markdown::parse_task_line(&cached_full).map(|(_, is_checked, _)| {
                            let target_line = buf_line;
                            let hover_key = format!("md-task-hover-split-{target_line}");
                            let check_key = format!("md-task-check-{target_line}");
                            let hover_k = self.fade(&hover_key);
                            let check_k =
                                self.fade_or(&check_key, if is_checked { 1.0 } else { 0.0 });
                            let root_toggle = cx.entity().downgrade();
                            let root_hover = cx.entity().downgrade();
                            let hover_key_cb = hover_key.clone();
                            markdown::TaskCheckboxProps {
                                id: hover_key,
                                hover_k,
                                check_k,
                                on_toggle: Box::new(move |_, cx| {
                                    let _ = root_toggle.update(cx, |root, cx| {
                                        root.md_toggle_task_at_line(target_line, cx);
                                    });
                                }),
                                on_hover: Box::new(move |hovered, _, cx| {
                                    let _ = root_hover.update(cx, |root, cx| {
                                        root.animate_fade(
                                            &hover_key_cb,
                                            if hovered { 1.0 } else { 0.0 },
                                            cx,
                                        );
                                    });
                                }),
                            }
                        })
                    } else {
                        None
                    };
                    let row_el = markdown::render_markdown_wrapped_row(
                        row_slice,
                        rs,
                        &cached_full,
                        is_first,
                        line_in_code,
                        fence_lang.as_deref(),
                        is_dark,
                        q_pos,
                        line_h,
                        font_sz,
                        self.md_font.family(),
                        false,
                        &t,
                        task_checkbox,
                    );
                    let is_sel = self.md_preview_sel.is_some_and(|(a, b, _)| {
                        let (lo, hi) = (a.min(b), a.max(b));
                        buf_line >= lo && buf_line <= hi
                    });
                    let r_down = root.clone();
                    let r_move = root.clone();
                    elements.push(
                        div()
                            .w_full()
                            .rounded(px(3.))
                            .cursor_text()
                            .bg(rgba(if is_sel { t.selection } else { 0x00000000 }))
                            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                let _ = r_down.update(cx, |root, cx| {
                                    root.md_preview_sel = Some((buf_line, buf_line, true));
                                    cx.notify();
                                });
                                cx.stop_propagation();
                            })
                            .on_mouse_move(move |_, _, cx| {
                                let _ = r_move.update(cx, |root, cx| {
                                    if let Some((_, cur, dragging)) = &mut root.md_preview_sel {
                                        if *dragging && *cur != buf_line {
                                            *cur = buf_line;
                                            cx.notify();
                                        }
                                    }
                                });
                            })
                            .child(row_el)
                            .into_any_element(),
                    );
                }
                Some(elements)
            } else {
                None
            }
        } else {
            None
        };

        div()
            .flex_1()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .items_center()
            .relative()
            .overflow_hidden()
            .bg(rgba(t.bg_canvas))
            .cursor_text()
            .child(
                div()
                    .id("preview-viewport")
                    .relative()
                    .w_full()
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, {
                        let root = root.clone();
                        let fh = focus.clone();
                        move |ev: &MouseDownEvent, window, cx| {
                            window.focus(&fh, cx);
                            let _ = root.update(cx, |root, cx| {
                                let is_multi = (ev.modifiers.control
                                    || ev.modifiers.platform
                                    || ev.modifiers.alt)
                                    && ev.click_count <= 1;
                                root.position_from_point(
                                    ev.position.x.as_f32(),
                                    ev.position.y.as_f32(),
                                    window,
                                    ev.modifiers.shift && ev.click_count <= 1 && !is_multi,
                                    is_multi,
                                    false,
                                    cx,
                                );
                                if ev.click_count == 2 {
                                    root.mouse_select = false;
                                    root.mouse_multi_select = false;
                                    if let Some(ed) = root.active_editor_mut() {
                                        ed.select_word_at_cursor();
                                    }
                                    root.reset_caret_blink();
                                    cx.notify();
                                } else if ev.click_count >= 3 {
                                    root.mouse_select = false;
                                    root.mouse_multi_select = false;
                                    if let Some(ed) = root.active_editor_mut() {
                                        ed.select_line_at_cursor();
                                    }
                                    root.reset_caret_blink();
                                    cx.notify();
                                } else {
                                    root.mouse_select = true;
                                    root.mouse_multi_select = is_multi;
                                }
                            });
                        }
                    })
                    .on_mouse_move(cx.listener(
                        |this, ev: &gpui::MouseMoveEvent, window, cx| {
                            if this.mouse_select {
                                let multi_ext = this.mouse_multi_select;
                                this.position_from_point(
                                    ev.position.x.as_f32(),
                                    ev.position.y.as_f32(),
                                    window,
                                    !multi_ext,
                                    false,
                                    multi_ext,
                                    cx,
                                );
                            }
                        },
                    ))
                    .on_scroll_wheel(cx.listener(|this, ev: &ScrollWheelEvent, window, cx| {
                        this.handle_wheel(ev, window, cx);
                    }))
                    .child(
                        div()
                            .absolute()
                            .left(px(0.))
                            .right(px(0.))
                            .top(px(-top_offset))
                            .flex()
                            .flex_col()
                            .items_start()
                            .when(show_line_numbers, |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .left(px(preview_text_left(geo) - gutter_width))
                                        .top_0()
                                        .pt(px(top_pad))
                                        .w(px(gutter_width))
                                        .flex()
                                        .flex_col()
                                        .items_end()
                                        .pr(rem(24.))
                                        .pl(rem(8.))
                                        .children(visible_rows.iter().map(|row| {
                                            let label = if row.is_first_wrap_row {
                                                (row.buffer_line + 1).to_string()
                                            } else {
                                                String::new()
                                            };
                                            div()
                                                .h(px(line_h))
                                                .flex()
                                                .items_center()
                                                .justify_end()
                                                .text_sm()
                                                .font_family(crate::theme::FONT_MONO)
                                                .text_color(rgba(t.text_secondary))
                                                .child(label)
                                        })),
                                )
                            })
                            .child(
                                div()
                                    .w(px(geo.text_width))
                                    .ml(px(preview_text_left(geo)))
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .w(px(self.scroll_x_content_w.max(geo.text_width)))
                                            .ml(px(-offset_x))
                                            .flex()
                                            .flex_col()
                                            .pt(px(top_pad))
                                            .children(visible_rows.into_iter().map(|row| {
                                        // In Stacked (live preview) mode, render
                                        // every non-active, unselected Markdown
                                        // line as formatted preview while the
                                        // active cursor line shows raw symbols.
                                        if md_mode == MarkdownViewMode::Stacked
                                            && row.buffer_line != cur_line
                                            && row.sels_px.is_empty()
                                            && row.carets.is_empty()
                                        {
                                            let full_line = ed
                                                .filter(|e| row.buffer_line < e.len_lines())
                                                .map(|e| e.line_text(row.buffer_line))
                                                .unwrap_or_default();
                                            let t_kind = if full_line.contains('|') {
                                                ed.map(|e| table_row_kind(e, row.buffer_line))
                                                    .unwrap_or(markdown::TableRowKind::None)
                                            } else {
                                                markdown::TableRowKind::None
                                            };
                                            if t_kind != markdown::TableRowKind::None {
                                                return markdown::render_markdown_table_line(
                                                    &full_line,
                                                    t_kind,
                                                    row.is_first_wrap_row,
                                                    line_h,
                                                    font_sz,
                                                    self.md_font.family(),
                                                    &t,
                                                );
                                            }
                                            let q_pos = ed
                                                .map(|e| {
                                                    if row.in_code_block {
                                                        code_pos_for_row(
                                                            e,
                                                            row.buffer_line,
                                                            row.is_first_wrap_row,
                                                            row.is_last_wrap_row,
                                                        )
                                                    } else {
                                                        quote_pos_for_row(
                                                            e,
                                                            row.buffer_line,
                                                            row.is_first_wrap_row,
                                                            row.is_last_wrap_row,
                                                        )
                                                    }
                                                })
                                                .unwrap_or_default();
                                            let task_checkbox = if row.is_first_wrap_row {
                                                markdown::parse_task_line(&full_line).map(
                                                    |(_, is_checked, _)| {
                                                        let target_line = row.buffer_line;
                                                        let hover_key = format!(
                                                            "md-task-hover-stacked-{target_line}"
                                                        );
                                                        let check_key =
                                                            format!("md-task-check-{target_line}");
                                                        let hover_k = self.fade(&hover_key);
                                                        let check_k = self.fade_or(
                                                            &check_key,
                                                            if is_checked { 1.0 } else { 0.0 },
                                                        );
                                                        let root_toggle = cx.entity().downgrade();
                                                        let root_hover = cx.entity().downgrade();
                                                        let hover_key_cb = hover_key.clone();
                                                        markdown::TaskCheckboxProps {
                                                            id: hover_key,
                                                            hover_k,
                                                            check_k,
                                                            on_toggle: Box::new(move |_, cx| {
                                                                let _ = root_toggle.update(
                                                                    cx,
                                                                    |root, cx| {
                                                                        root.md_toggle_task_at_line(
                                                                            target_line,
                                                                            cx,
                                                                        );
                                                                    },
                                                                );
                                                            }),
                                                            on_hover: Box::new(
                                                                move |hovered, _, cx| {
                                                                    let _ = root_hover.update(
                                                                        cx,
                                                                        |root, cx| {
                                                                            root.animate_fade(
                                                                                &hover_key_cb,
                                                                                if hovered {
                                                                                    1.0
                                                                                } else {
                                                                                    0.0
                                                                                },
                                                                                cx,
                                                                            );
                                                                        },
                                                                    );
                                                                },
                                                            ),
                                                        }
                                                    },
                                                )
                                            } else {
                                                None
                                            };
                                            return markdown::render_markdown_wrapped_row(
                                                &row.text,
                                                row.row_byte_start,
                                                &full_line,
                                                row.is_first_wrap_row,
                                                row.in_code_block,
                                                row.code_lang.as_deref(),
                                                is_dark,
                                                q_pos,
                                                line_h,
                                                font_sz,
                                                self.md_font.family(),
                                                false,
                                                &t,
                                                task_checkbox,
                                            );
                                        }

                                        // Render the whole row as one StyledText
                                        // run so kerning and subpixel glyph
                                        // advances match `shape_row` exactly.
                                        // Selection and caret are overlays.
                                        let styled = StyledText::new(row.text)
                                            .with_highlights(row.highlights);
                                        div()
                                            .relative()
                                            .w_full()
                                            .h(px(line_h))
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .whitespace_nowrap()
                                            .overflow_hidden()
                                            .font_family(if is_code || row.in_code_block {
                                                crate::theme::FONT_MONO
                                            } else if is_markdown {
                                                self.md_font.family()
                                            } else {
                                                crate::theme::FONT_TEXT
                                            })
                                            .text_size(px(font_sz))
                                            .font_weight(FontWeight::NORMAL)
                                            .text_color(rgba(t.text_primary))
                                            .when(!row.sels_px.is_empty(), |r| {
                                                r.children(row.sels_px.into_iter().map(|(x0, x1)| {
                                                    div()
                                                        .absolute()
                                                        .left(px(x0))
                                                        .top(px(0.))
                                                        .w(px((x1 - x0).max(0.0)))
                                                        .h_full()
                                                        .bg(rgba(t.selection))
                                                }))
                                            })
                                            .when(row.indent_guides > 0 && indent_step_px > 0.0, |r| {
                                                r.children((0..row.indent_guides).map(|k| {
                                                    div()
                                                        .absolute()
                                                        .left(px(k as f32 * indent_step_px))
                                                        .top(px(0.))
                                                        .w(px(1.))
                                                        .h_full()
                                                        .bg(rgba(t.border_subtle))
                                                }))
                                            })
                                            .child(styled)
                                            .when(show_caret && !row.carets.is_empty(), |r| {
                                                r.children(row.carets.into_iter().map(|(x, h)| {
                                                    div()
                                                        .absolute()
                                                        .left(px(x))
                                                        .top(px((line_h - h) / 2.0))
                                                        .w(px(1.5))
                                                        .h(px(h))
                                                        .bg(rgba(t.text_primary))
                                                }))
                                            })
                                            .into_any_element()
                                    }))
                                    )
                            )
                            .when_some(split_preview_rows, |d, preview_rows| {
                                let (left_occ, right_occ) = self.dock_occupancy();
                                let full_col =
                                    (window.viewport_size().width.as_f32() - left_occ - right_occ)
                                        .max(0.0);
                                let split_x = geo.left_occ + geo.col_w;
                                let right_w = (full_col - geo.col_w - 1.0).max(0.0);
                                let root_split = root.clone();
                                d.child(
                                    div()
                                        .absolute()
                                        .left(px(split_x + 1.0))
                                        .top(px(0.))
                                        .w(px(right_w))
                                        .flex()
                                        .flex_col()
                                        .pt(px(top_pad))
                                        .px(px(MIN_COLUMN_MARGIN))
                                        .cursor_default()
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation();
                                        })
                                        .children(preview_rows),
                                )
                                .child(
                                    div()
                                        .id("md-split-divider")
                                        .absolute()
                                        .left(px(split_x - 3.0))
                                        .top(px(top_offset))
                                        .w(px(7.))
                                        .h(px(view_h))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_col_resize()
                                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                            let _ = root_split.update(cx, |root, cx| {
                                                root.begin_md_split_drag(cx);
                                            });
                                            cx.stop_propagation();
                                        })
                                        .child(
                                            div()
                                                .w(px(1.))
                                                .h_full()
                                                .bg(rgba(t.border_subtle)),
                                        ),
                                )
                            })
                )
                .when(show_scroll_x, |v| {
                    let track_left_x = geo.left_occ;
                    v.child(
                        div()
                            .id("manuscript-scrollbar-x")
                            .absolute()
                            .left(px(track_left_x))
                            .bottom(px(0.))
                            .w(px(track_w_x))
                            .h(px(8.))
                            .cursor_pointer()
                            .on_hover({
                                let root = root.clone();
                                move |hovered, _, cx| {
                                    let _ = root.update(cx, |this, cx| {
                                        let next = *hovered;
                                        if this.scrollbar_x_hovered != next {
                                            this.scrollbar_x_hovered = next;
                                            cx.notify();
                                        }
                                    });
                                }
                            })
                            .on_mouse_down(MouseButton::Left, {
                                let root = root.clone();
                                move |ev: &MouseDownEvent, _, cx| {
                                    let _ = root.update(cx, |this, cx| {
                                        this.begin_scroll_x_drag(
                                            ev.position.x.as_f32(),
                                            track_left_x,
                                            thumb_left_x,
                                            thumb_w_x,
                                            track_w_x,
                                            max_x,
                                            cx,
                                        );
                                    });
                                    cx.stop_propagation();
                                }
                            })
                            .child(
                                div()
                                    .absolute()
                                    .left(px(thumb_left_x))
                                    .top(px(0.))
                                    .bottom(px(0.))
                                    .w(px(thumb_w_x))
                                    .bg(rgba(t.text_secondary))
                                    .opacity(if self.scrollbar_x_hovered || self.scroll_x_drag.is_some() {
                                        0.30
                                    } else {
                                        0.16
                                    }),
                            ),
                    )
                })
                .when(show_scroll, |v| {
                    let mut sb = div()
                        .id("manuscript-scrollbar")
                        .absolute()
                        .top(px(0.))
                        .bottom(px(0.))
                        .w(px(8.))
                        .cursor_pointer();
                    if is_svg_split {
                        sb = sb.left(px((geo.left_occ + geo.col_w - 8.0).max(0.0)));
                    } else {
                        sb = sb.right(px(0.));
                    }
                    v.child(
                        sb
                            .on_hover({
                                let root = root.clone();
                                move |hovered, _, cx| {
                                    let _ = root.update(cx, |this, cx| {
                                        let next = *hovered;
                                        if this.scrollbar_hovered != next {
                                            this.scrollbar_hovered = next;
                                            cx.notify();
                                        }
                                    });
                                }
                            })
                            .on_mouse_down(MouseButton::Left, {
                                let root = root.clone();
                                move |ev: &MouseDownEvent, _, cx| {
                                    let _ = root.update(cx, |this, cx| {
                                        this.begin_scroll_drag(
                                            ev.position.y.as_f32(),
                                            thumb_top,
                                            thumb_h,
                                                track_h,
                                                view_h,
                                            cx,
                                        );
                                    });
                                    cx.stop_propagation();
                                }
                            })
                            .child(
                                div()
                                    .absolute()
                                    .left(px(0.))
                                    .right(px(0.))
                                    .top(px(thumb_top))
                                    .h(px(thumb_h))
                                    .bg(rgba(t.text_secondary))
                                    .opacity(if self.scrollbar_hovered { 0.30 } else { 0.16 }),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .left(px(0.))
                                    .right(px(0.))
                                    .top(px(cursor_y))
                                    .h(px(2.))
                                    .bg(rgba(t.accent)),
                            ),
                    )
                })
                .when_some(svg_split_pane, |v, svg_pane| {
                    let (left_occ, right_occ) = self.dock_occupancy();
                    let full_col =
                        (window.viewport_size().width.as_f32() - left_occ - right_occ).max(0.0);
                    let split_x = geo.left_occ + geo.col_w;
                    let right_w = (full_col - geo.col_w - 1.0).max(0.0);
                    let root_split = root.clone();
                    v.child(
                        div()
                            .absolute()
                            .left(px(split_x + 1.0))
                            .top(px(0.))
                            .w(px(right_w))
                            .h(px(view_h))
                            .flex()
                            .cursor_default()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation();
                            })
                            .child(svg_pane),
                    )
                    .child(
                        div()
                            .id("svg-split-divider")
                            .absolute()
                            .left(px(split_x - 3.0))
                            .top(px(0.))
                            .w(px(7.))
                            .h(px(view_h))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_col_resize()
                            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                let _ = root_split.update(cx, |root, cx| {
                                    root.begin_md_split_drag(cx);
                                });
                                cx.stop_propagation();
                            })
                            .child(
                                div()
                                    .w(px(1.))
                                    .h_full()
                                    .bg(rgba(t.border_subtle)),
                            ),
                    )
                })
            )
            .into_any_element()
    }

}

impl Render for RootView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        window.set_rem_size(px(16.0 * self.ui_scale));
        let t = *crate::theme::active(cx);
        let root = cx.entity().downgrade();

        if self.pending_startup_tab_center {
            let vp_w = self.tab_viewport_width.get();
            if vp_w > 1.0 && self.tab_widths.borrow().len() >= self.tabs.len() {
                self.pending_startup_tab_center = false;
                self.center_active_tab_if_past_middle(vp_w);
            }
        }

        // Crisp instant caret blink ticker, started once for the entity's
        // lifetime. Only notifies when `caret_visible()` actually flips so
        // clicking or moving the cursor never triggers an early flash.
        if !self.blink_started {
            self.blink_started = true;
            // Re-render once right after initial paint so `#tab-viewport` and
            // tab widths are measured and the active tab centers if past middle.
            cx.spawn(async move |weak, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(20))
                    .await;
                let _ = weak.update(cx, |root, cx| {
                    if root.pending_startup_tab_center {
                        let vp_w = root.tab_viewport_width.get();
                        if vp_w > 1.0 {
                            root.pending_startup_tab_center = false;
                            root.center_active_tab_if_past_middle(vp_w);
                            cx.notify();
                        }
                    }
                });
            })
            .detach();
            cx.spawn(async move |weak, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(80))
                        .await;
                    let alive = weak
                        .update(cx, |root, cx| {
                            let search_active =
                                (root.search_open && root.search_focused.is_some())
                                    || root.active_global_search().is_some_and(|gs| gs.is_focused())
                                    || (root.settings_open
                                        && root.settings_tab == 2
                                        && root.settings_shortcut_search_focused);
                            if !search_active {
                                let is_text_tab = root.tabs.get(root.active_tab).is_some_and(|tab| {
                                    !tab.is_special()
                                        && matches!(
                                            viewer_kind(tab.path.as_deref()),
                                            ViewerKind::Text | ViewerKind::Svg | ViewerKind::Csv
                                        )
                                });
                                if !is_text_tab {
                                    return;
                                }
                                let has_sel = root
                                    .tabs
                                    .get(root.active_tab)
                                    .and_then(|tab| root.editors.get(&tab.id))
                                    .is_some_and(|ed| ed.selection_range().is_some());
                                if has_sel {
                                    return;
                                }
                            }
                            let visible = root.caret_visible();
                            if visible != root.last_caret_visible {
                                root.last_caret_visible = visible;
                                cx.notify();
                            }
                        })
                        .is_ok();
                    if !alive {
                        break;
                    }
                }
            })
            .detach();
        }

        // Geometry first: everything preview-related derives from it.
        let geo = self.geometry(window);

        // Build or reuse the wrap map only when wrapping is enabled and the
        // buffer text or wrap width changed. Unwrapped files and cursor /
        // selection changes do O(1) work here.
        let active_text_tab_id = self
            .tabs
            .get(self.active_tab)
            .filter(|tab| {
                !tab.is_special()
                    && matches!(
                        viewer_kind(tab.path.as_deref()),
                        ViewerKind::Text | ViewerKind::Svg | ViewerKind::Csv
                    )
            })
            .map(|tab| tab.id);
        let active_font_family = self.font_family_for_path(
            self.tabs
                .get(self.active_tab)
                .and_then(|tab| tab.path.as_deref()),
        );
        let measure_bits = if geo.measure == f32::MAX {
            u32::MAX
        } else {
            geo.measure.round() as u32
        };
        let wrap_key = (self.active_tab, self.editor_version, measure_bits);
        // Populate the printable-ASCII glyph width LUT once per font family
        // so wrapping and unwrapped horizontal scroll bounds run with zero per-line shaping.
        if active_text_tab_id.is_some() && !self.ascii_char_widths.contains_key(active_font_family)
        {
            let color = Hsla::from(rgba(t.text_primary));
            let mut lut = [0.0f32; 128];
            let mut max_w = 0.0f32;
            let mut buf = [0u8; 1];
            for b in 32u8..=126u8 {
                buf[0] = b;
                let s = std::str::from_utf8(&buf).unwrap();
                let w = measure_text(
                    window,
                    s,
                    color,
                    PREVIEW_FONT_SIZE * self.ui_scale,
                    FontWeight::NORMAL,
                    active_font_family,
                );
                lut[b as usize] = w;
                if w > max_w {
                    max_w = w;
                }
            }
            lut[b'\t' as usize] = lut[b' ' as usize] * 4.0;
            self.ascii_char_widths
                .insert(active_font_family, (lut, max_w.max(1.0)));
        }

        let (active_lut, active_max_w) = self
            .ascii_char_widths
            .get(active_font_family)
            .copied()
            .unwrap_or(([8.0; 128], 8.0));

        let wrap_cache: Option<Rc<EditorWrapCache>> =
            if active_text_tab_id.is_none() || geo.measure == f32::MAX {
                None
            } else if self.cached_wrap_key == wrap_key {
                self.cached_wrap.clone()
            } else {
                let color = Hsla::from(rgba(t.text_primary));
                let lut = active_lut;
                let max_w = active_max_w;

            let built = active_text_tab_id.map(|id| {
                let ed = self.editors.entry(id).or_insert_with(EditorState::new);
                let mut rows = Vec::with_capacity(ed.len_lines());
                for line_no in 0..ed.len_lines() {
                    let text = ed.line_text(line_no);
                    if text.is_empty()
                        || (text.is_ascii() && (text.len() as f32) * max_w <= geo.measure)
                    {
                        rows.push((line_no, 0, text.len()));
                        continue;
                    }
                    if text.is_ascii() {
                        let mut width_of = |s: &str| {
                            s.bytes().map(|b| lut[b as usize]).sum::<f32>() * 1.01
                        };
                        for row in crate::editor::wrap_line(line_no, &text, geo.measure, &mut width_of) {
                            rows.push((row.buffer_line, row.start_byte, row.end_byte));
                        }
                    } else {
                        let mut width_of = |s: &str| {
                            measure_text(
                                window,
                                s,
                                color,
                                PREVIEW_FONT_SIZE * self.ui_scale,
                                FontWeight::NORMAL,
                                active_font_family,
                            )
                        };
                        for row in crate::editor::wrap_line(line_no, &text, geo.measure, &mut width_of) {
                            rows.push((row.buffer_line, row.start_byte, row.end_byte));
                        }
                    }
                }
                Rc::new(EditorWrapCache { rows })
            });
            self.cached_wrap = built.clone();
            self.cached_wrap_key = wrap_key;
            built
        };

        // Compute cached max line pixel width for unwrapped horizontal scrolling.
        if geo.measure == f32::MAX {
            if let Some(id) = active_text_tab_id {
                let max_key = (self.active_tab, self.editor_version);
                if self.cached_max_line_key != max_key {
                    let ed = self.editors.entry(id).or_insert_with(EditorState::new);
                    let lut = active_lut;
                    let mut widest = 0.0f32;
                    for line_no in 0..ed.len_lines() {
                        let text = ed.line_text(line_no);
                        let w: f32 = text
                            .bytes()
                            .map(|b| if b < 128 { lut[b as usize] } else { 8.5 })
                            .sum();
                        if w > widest {
                            widest = w;
                        }
                    }
                    self.cached_max_line_w = widest + 40.0;
                    self.cached_max_line_key = max_key;
                }
                self.scroll_x_content_w = self.cached_max_line_w;
            } else {
                self.scroll_x_content_w = 0.0;
            }
        } else {
            self.scroll_x_content_w = 0.0;
            self.scroll_x = 0.0;
        }
        let split_wrap_cache: Option<Rc<EditorWrapCache>> =
            if active_text_tab_id.is_some()
                && self.active_is_markdown()
                && self.markdown_mode == MarkdownViewMode::Split
            {
                let (left_occ, right_occ) = self.dock_occupancy();
                let full_col =
                    (window.viewport_size().width.as_f32() - left_occ - right_occ).max(0.0);
                let right_w = (full_col - geo.col_w - 1.0).max(0.0);
                let right_measure = (right_w - MIN_COLUMN_MARGIN * 2.0).max(80.0);
                let split_key = (
                    self.active_tab,
                    self.editor_version,
                    right_measure.round() as u32,
                    self.md_font as u8,
                );
                if self.cached_split_wrap_key == split_key {
                    self.cached_split_wrap.clone()
                } else {
                    let color = Hsla::from(rgba(t.text_primary));
                    let lut = active_lut;
                    let max_w = active_max_w;
                    let built = active_text_tab_id.map(|id| {
                        let ed = self.editors.entry(id).or_insert_with(EditorState::new);
                        let mut rows = Vec::with_capacity(ed.len_lines());
                        let mut in_fence = false;
                        for line_no in 0..ed.len_lines() {
                            let text = ed.line_text(line_no);
                            let is_fence = markdown::is_fence_line(&text);
                            if is_fence {
                                in_fence = !in_fence;
                                rows.push((line_no, 0, text.len()));
                                continue;
                            }
                            // Table rows render with natural cell wrapping in `render_markdown_table_line`,
                            // so reserve enough `PREVIEW_LINE_HEIGHT` slots to match the tallest wrapped
                            // cell and keep cumulative scroll height accurate.
                            if !in_fence && text.contains('|') {
                                let t_kind = table_row_kind(ed, line_no);
                                if t_kind != markdown::TableRowKind::None {
                                    let slots = match t_kind {
                                        markdown::TableRowKind::Separator => 1,
                                        markdown::TableRowKind::Header
                                        | markdown::TableRowKind::Body { .. } => {
                                            let cells = markdown::parse_table_cells(&text)
                                                .unwrap_or_default();
                                            let col_count = cells.len().max(1);
                                            let cell_w =
                                                (right_measure / col_count as f32 - 18.0).max(36.0);
                                            let mut max_cell_lines = 1usize;
                                            for cell in &cells {
                                                if cell.is_empty() {
                                                    continue;
                                                }
                                                let mut width_of = |s: &str| {
                                                    s.bytes()
                                                        .map(|b| {
                                                            if b < 128 {
                                                                lut[b as usize]
                                                            } else {
                                                                max_w
                                                            }
                                                        })
                                                        .sum::<f32>()
                                                        * 1.02
                                                };
                                                let wrapped = crate::editor::wrap_line(
                                                    line_no,
                                                    cell,
                                                    cell_w,
                                                    &mut width_of,
                                                );
                                                max_cell_lines =
                                                    max_cell_lines.max(wrapped.len().max(1));
                                            }
                                            ((max_cell_lines as f32 * 21.5 + 10.0)
                                                / PREVIEW_LINE_HEIGHT)
                                                .ceil()
                                                .max(1.0) as usize
                                        }
                                        markdown::TableRowKind::None => 1,
                                    };
                                    rows.push((line_no, 0, text.len()));
                                    for _ in 1..slots {
                                        rows.push((line_no, text.len(), text.len()));
                                    }
                                    continue;
                                }
                            }
                            if !in_fence {
                                if let Some(latex) = super::math::parse_display_math_line(&text) {
                                    let slots = if latex.contains("\\frac")
                                        || latex.contains("\\dfrac")
                                        || latex.contains("\\int")
                                        || latex.contains("\\sum")
                                        || latex.contains("\\prod")
                                        || latex.contains("\\sqrt")
                                    {
                                        3
                                    } else {
                                        2
                                    };
                                    rows.push((line_no, 0, text.len()));
                                    for _ in 1..slots {
                                        rows.push((line_no, text.len(), text.len()));
                                    }
                                    continue;
                                }
                            }
                            let trimmed = text.trim_start();
                            let line_measure = if in_fence {
                                (right_measure - 20.0).max(60.0)
                            } else if trimmed.starts_with("### ") {
                                (right_measure * (PREVIEW_FONT_SIZE / 16.0)).max(60.0)
                            } else if trimmed.starts_with("## ") {
                                (right_measure * (PREVIEW_FONT_SIZE / 18.0)).max(60.0)
                            } else if trimmed.starts_with("# ") {
                                (right_measure * (PREVIEW_FONT_SIZE / 20.0)).max(60.0)
                            } else if trimmed.starts_with("> ")
                                || trimmed.starts_with("- ")
                                || trimmed.starts_with("* ")
                            {
                                (right_measure - 24.0).max(60.0)
                            } else {
                                right_measure
                            };
                            if text.is_empty()
                                || (text.is_ascii()
                                    && (text.len() as f32) * max_w <= line_measure)
                            {
                                rows.push((line_no, 0, text.len()));
                                continue;
                            }
                            if text.is_ascii() {
                                let mut width_of = |s: &str| {
                                    s.bytes().map(|b| lut[b as usize]).sum::<f32>() * 1.01
                                };
                                for row in crate::editor::wrap_line(
                                    line_no,
                                    &text,
                                    line_measure,
                                    &mut width_of,
                                ) {
                                    rows.push((row.buffer_line, row.start_byte, row.end_byte));
                                }
                            } else {
                                let mut width_of = |s: &str| {
                                    measure_text(
                                        window,
                                        s,
                                        color,
                                        PREVIEW_FONT_SIZE * self.ui_scale,
                                        FontWeight::NORMAL,
                                        active_font_family,
                                    )
                                };
                                for row in crate::editor::wrap_line(
                                    line_no,
                                    &text,
                                    line_measure,
                                    &mut width_of,
                                ) {
                                    rows.push((row.buffer_line, row.start_byte, row.end_byte));
                                }
                            }
                        }
                        Rc::new(EditorWrapCache { rows })
                    });
                    self.cached_split_wrap = built.clone();
                    self.cached_split_wrap_key = split_key;
                    built
                }
            } else {
                None
            };

        let pdf_can_undo = self.pdf_can_undo();
        let pdf_can_redo = self.pdf_can_redo();
        let is_stacked_md = self.active_is_markdown()
            && self.markdown_mode == MarkdownViewMode::Stacked;
        let active_ed = active_text_tab_id.and_then(|id| {
            self.editors.entry(id).or_insert_with(EditorState::new);
            self.editors.get(&id)
        });
        let can_undo = active_ed.is_some_and(|ed| ed.can_undo()) || pdf_can_undo;
        let can_redo = active_ed.is_some_and(|ed| ed.can_redo()) || pdf_can_redo;
        let stacked_math_extra = if is_stacked_md {
            active_ed
                .map(|ed| {
                    let mut extra = 0usize;
                    let mut in_fence = false;
                    for i in 0..ed.len_lines() {
                        let line = ed.line_text(i);
                        if markdown::is_fence_line(&line) {
                            in_fence = !in_fence;
                            continue;
                        }
                        if !in_fence {
                            if let Some(latex) = super::math::parse_display_math_line(&line) {
                                extra += if latex.contains("\\frac")
                                    || latex.contains("\\dfrac")
                                    || latex.contains("\\int")
                                    || latex.contains("\\sum")
                                    || latex.contains("\\prod")
                                    || latex.contains("\\sqrt")
                                {
                                    2
                                } else {
                                    1
                                };
                            }
                        }
                    }
                    extra
                })
                .unwrap_or(0)
        } else {
            0
        };
        let left_rows = match (&wrap_cache, active_ed) {
            (Some(wrap), _) => wrap.rows.len() + stacked_math_extra,
            (None, Some(ed)) => ed.len_lines() + stacked_math_extra,
            (None, None) => 0,
        };
        let right_rows = split_wrap_cache
            .as_ref()
            .map(|w| w.rows.len())
            .unwrap_or(0);
        self.scroll_content_rows = left_rows.max(right_rows);
        let sidebar_width = self.left_width * self.left_sidebar_progress;
        let sidebar_dock = self.visible_left.map(|kind| DockView {
            root: root.clone(),
            side: DockSide::Left,
            visible: kind,
            width: sidebar_width,
            header: Some(
                div()
                    .h(rem(TOP_BAR_HEIGHT))
                    .bg(rgba(t.bg_canvas))
                    .border_b_1()
                    .border_color(rgba(t.border_subtle))
                    .into_any_element(),
            ),
            footer: Some(SidebarBottomBar { root: root.clone() }.into_any_element()),
        });

        div()
            .id("root")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .font_weight(FontWeight::NORMAL)
            .bg(rgba(t.bg_canvas))
            .text_color(rgba(t.text_primary))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                this.handle_key(ev, window, cx);
            }))
            // Track drags across the entire window (including over the top and
            // bottom bars) so scrollbar/split/sidebar drags never stall until
            // the left button is actually released.
            .on_mouse_move(cx.listener(|this, ev: &gpui::MouseMoveEvent, window, cx| {
                this.drag_to(ev.position.x.as_f32(), cx);
                this.update_tab_reorder(ev.position.x.as_f32(), cx);
                this.update_pdf_page_reorder(ev.position.y.as_f32(), cx);
                this.drag_md_split_to(
                    ev.position.x.as_f32(),
                    window.viewport_size().width.as_f32(),
                    cx,
                );
                this.drag_image_crop_to(ev.position.x.as_f32(), ev.position.y.as_f32(), cx);
                this.update_raw_slider_drag(
                    ev.position.x.as_f32(),
                    ev.pressed_button == Some(MouseButton::Left),
                    cx,
                );
                this.scroll_x_drag_to(ev.position.x.as_f32(), cx);
                let thumb_h = this.scrollbar_thumb_height(window);
                let view_h = Self::viewport_h(window);
                this.scroll_drag_to(ev.position.y.as_f32(), view_h, view_h, thumb_h, cx);
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _: &gpui::MouseUpEvent, window, cx| {
                this.image_crop_drag = None;
                this.raw_slider_drag = None;
                if let Some(sel) = &mut this.pdf_selection {
                    sel.dragging = false;
                }
                if let Some(sel) = &mut this.typst_selection {
                    sel.dragging = false;
                }
                if let Some(sel) = &mut this.md_preview_sel {
                    sel.2 = false;
                }
                this.end_tab_reorder(cx);
                this.end_pdf_page_reorder(window, cx);
                this.end_drag(cx);
            }))
            .on_mouse_up(MouseButton::Right, cx.listener(|this, _, _, cx| {
                this.image_drag = None;
                cx.notify();
            }))
            .on_mouse_up(MouseButton::Middle, cx.listener(|this, _, _, cx| {
                this.image_drag = None;
                cx.notify();
            }))
            .child(div().h(rem(TOP_BAR_HEIGHT)).flex_shrink_0())
            // Middle row: docks flank the tab bar + preview column, and
            // span exactly that height (below top bar, above bottom bar).
            .child(
                div()
                    .id("middle-row")
                    .flex_1()
                    .flex()
                    .flex_row()
                    .min_h(px(0.))
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                        this.close_menu(cx);
                        this.set_ink_popup(None, cx);
                        this.set_md_dropdown(None, cx);
                        this.set_pdf_color_popup(false, cx);
                        if this.search_focused.is_some() {
                            this.search_focused = None;
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .flex()
                            .flex_col()
                            .min_h(px(0.))
                            .child(Toolbar { root: root.clone() })
                            .child(self.render_preview(
                                root.clone(),
                                wrap_cache,
                                split_wrap_cache,
                                self.focus.clone(),
                                &geo,
                                window,
                                cx,
                            )),
                    ),
            )
            .child(BottomBar { root: root.clone() })
            .when_some(sidebar_dock, |root, dock| {
                root.child(
                    div()
                        .absolute()
                        .top(px(0.))
                        .bottom(px(0.))
                        .left(px(0.))
                        .w(px(sidebar_width))
                        .occlude()
                        .bg(rgba(t.bg_canvas))
                        .on_scroll_wheel(|_, _, cx| {
                            cx.stop_propagation();
                        })
                        .on_mouse_move(cx.listener(|this, ev: &gpui::MouseMoveEvent, _, cx| {
                            this.drag_to(ev.position.x.as_f32(), cx);
                            this.update_pdf_page_reorder(ev.position.y.as_f32(), cx);
                        }))
                        .on_mouse_up(MouseButton::Left, cx.listener(|this, _, window, cx| {
                            this.end_pdf_page_reorder(window, cx);
                            this.end_drag(cx);
                        }))
                        .child(dock),
                )
            })
            .child(
                div()
                    .absolute()
                    .top(px(0.))
                    .left(px(0.))
                    .right(px(0.))
                    .h(rem(TOP_BAR_HEIGHT))
                    .child(TopBar {
                        root: root.clone(),
                        menu_open: self.menu_open,
                        icon_animation: self.icon_animation,
                        tabs: self.tabs.clone(),
                        active: self.active_tab,
                        hovered: self.hovered_tab,
                        dirty: self.dirty_tabs.clone(),
                        can_undo,
                        can_redo,
                        sidebar_progress: self.left_sidebar_progress,
                        sidebar_width,
                    }),
            )
            // Menu overlay, painted last so it sits above the middle row:
            // click-away catcher first, dropdown panel after.
            .when(self.menu_open, |d| {
                let shell = root.clone();
                d.child(
                    div()
                        .absolute()
                        .top(rem(TOP_BAR_HEIGHT))
                        .bottom(px(0.))
                        .left(px(0.))
                        .right(px(0.))
                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                            let _ = shell.update(cx, |root, cx| root.close_menu(cx));
                        }),
                )
                .child(AppMenu {
                    root: root.clone(),
                    active: self.active_menu,
                    animation: self.menu_animation,
                })
            })
            .when_some(self.render_image_context_menu(root.clone(), window, cx), |d, menu| {
                d.child(deferred(menu).with_priority(5))
            })
            .when_some(self.render_pdf_page_context_menu(root.clone(), window, cx), |d, menu| {
                d.child(deferred(menu).with_priority(6))
            })
            .when_some(self.render_tab_context_menu(root.clone(), window, cx), |d, menu| {
                d.child(deferred(menu).with_priority(1050))
            })
            .when(self.close_confirm.is_some(), |d| {
                let shell = root.clone();
                let shell_save = shell.clone();
                let shell_discard = shell.clone();
                let shell_cancel = shell.clone();
                let path = self.close_confirm.and_then(|id| self.tabs.iter().find(|t| t.id == id).and_then(|t| t.path.clone())).unwrap_or_default();
                let file_name = std::path::Path::new(&path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(path.clone());
                let id = self.close_confirm.unwrap();
                d.child(deferred(
                    div()
                        .absolute()
                        .top(px(0.)).bottom(px(0.)).left(px(0.)).right(px(0.))
                        .bg(rgba(0x00000066))
                        .flex().items_center().justify_center()
                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                            let _ = shell.update(cx, |root, cx| {
                                root.close_confirm = None;
                                cx.notify();
                            });
                        })
                        .child(
                            div()
                                .w(rem(420.)).rounded(rem(crate::theme::RADIUS_XL))
                                .bg(rgba(t.bg_canvas)).border_1().border_color(rgba(t.border_subtle))
                                .p(rem(10.)).flex().flex_col().gap(rem(8.))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(div().text_sm().child(format!("Do you want to save changes to \"{}\"?", file_name)))
                                .child(
                                    div().flex().flex_row().gap(rem(8.))
                                        .child(modal_button(t, "Save", true, move |cx| {
                                            let _ = shell_save.update(cx, |root, cx| {
                                                if let Some(i) = root.tabs.iter().position(|t| t.id == id) { root.active_tab = i; }
                                                root.save_to(None, cx);
                                                root.close_confirm = None;
                                                root.close_tab_force(id, cx);
                                            });
                                        }))
                                        .child(modal_button(t, "Don't Save", false, move |cx| {
                                            let _ = shell_discard.update(cx, |root, cx| {
                                                root.close_confirm = None;
                                                root.close_tab_force(id, cx);
                                            });
                                        }))
                                        .child(modal_button(t, "Cancel", false, move |cx| {
                                            let _ = shell_cancel.update(cx, |root, cx| {
                                                root.close_confirm = None;
                                                cx.notify();
                                            });
                                        })),
                                ),
                        ),
                ).with_priority(10000))
            })
            .when(
                self.active_is_image()
                    && self.image_toolbar_tool == 6
                    && self.eyedropper_hover.is_some(),
                |d| {
                    let (rgb, pos) = self.eyedropper_hover.unwrap();
                    let name = super::color_names::nearest_color_name(rgb);
                    let hex = super::color_names::format_hex(rgb);
                    let swatch_rgba = super::color_names::rgb_to_rgba_u32(rgb);
                    let vp = window.viewport_size();
                    let pill_x = (pos.x.as_f32() + 12.0).min((vp.width.as_f32() - 190.0).max(8.0));
                    let pill_y = (pos.y.as_f32() + 12.0).min((vp.height.as_f32() - 46.0).max(8.0));
                    d.child(
                        deferred(
                            div()
                                .absolute()
                                .left(px(pill_x))
                                .top(px(pill_y))
                                .p(px(2.))
                                .pr(rem(10.))
                                .rounded(rem(8.))
                                .bg(rgba(t.bg_elevated))
                                .border_1()
                                .border_color(rgba(t.border_color))
                                .shadow(vec![t.shadow_md()])
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(rem(8.))
                                .child(
                                    div()
                                        .w(rem(30.))
                                        .h(rem(30.))
                                        .rounded(rem(6.))
                                        .flex_shrink_0()
                                        .bg(rgba(swatch_rgba)),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .child(
                                            div()
                                                .font_family(crate::theme::FONT_PLAYFUL)
                                                .text_size(rem(13.5))
                                                .line_height(rem(15.))
                                                .text_color(rgba(t.text_primary))
                                                .whitespace_nowrap()
                                                .child(name),
                                        )
                                        .child(
                                            div()
                                                .font_family(crate::theme::FONT_MONO)
                                                .text_size(rem(10.5))
                                                .line_height(rem(13.))
                                                .text_color(rgba(t.text_muted))
                                                .whitespace_nowrap()
                                                .child(hex),
                                        ),
                                ),
                        )
                        .with_priority(9000),
                    )
                },
            )
            .when(self.settings_open || self.settings_progress > 0.005, |d| {
                let is_dark = crate::theme::mode(cx) == ThemeMode::Dark;
                d.child(render_settings_modal(
                    t,
                    root.clone(),
                    SettingsModalState {
                        tab: self.settings_tab,
                        is_dark,
                        ui_scale: self.ui_scale,
                        windows_open_with: self.windows_open_with,
                        windows_open_with_t: self.settings_toggle_visual("windows_open_with", self.windows_open_with),
                        wrap_text: self.wrap_text_files,
                        wrap_text_t: self.settings_toggle_visual("wrap_text", self.wrap_text_files),
                        wrap_code: self.wrap_code_files,
                        wrap_code_t: self.settings_toggle_visual("wrap_code", self.wrap_code_files),
                        line_numbers: self.line_numbers,
                        line_numbers_t: self.settings_toggle_visual("line_numbers", self.line_numbers),
                        syntax_highlighting: self.syntax_highlighting,
                        syntax_highlighting_t: self.settings_toggle_visual("syntax_highlighting", self.syntax_highlighting),
                        shortcut_query: &self.settings_shortcut_query,
                        shortcut_search_focused: self.settings_shortcut_search_focused,
                        caret_visible: self.caret_visible(),
                        scroll_handle: &self.settings_scroll_handle,
                        progress: self.settings_progress.clamp(0.0, 1.0),
                    },
                ))
            })
    }
}

impl Drop for RootView {
    fn drop(&mut self) {
        for id in self.dirty_tabs.clone() {
            if let Some(tab) = self.tabs.iter().find(|t| t.id == id) {
                if let Some(path) = &tab.path {
                    // Only text buffers can be restored later; image
                    // annotations are dropped with the session.
                    if viewer_kind(Some(path)) == ViewerKind::Image {
                        self.store.set(&format!("dirty:{}", path), "0");
                        continue;
                    }
                    if let Some(ed) = self.editors.get(&id) {
                        self.store.set(&format!("buffer:{}", path), &ed.text_string());
                        self.store.set(&format!("dirty:{}", path), "1");
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_geometry_reserves_gutter_width() {
        let geo = preview_geometry(1000.0, 0.0, 0.0, false, LINE_NUMBER_GUTTER_WIDTH);
        assert_eq!(geo.margin, LINE_NUMBER_GUTTER_WIDTH);
        assert!(preview_text_left(&geo) - LINE_NUMBER_GUTTER_WIDTH >= 0.0);
    }

}

