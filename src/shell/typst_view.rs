//! Unified Typst compilation engine for:
//! 1. Textbook-quality Markdown KaTeX (`$...$` / `$$...$$`) via `mitex` + `typst` + `typst-svg`.
//! 2. Live Split-View preview for `.typ` Typst documents.

use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock};

use chrono::{Datelike, Local};
use gpui::{
    AnyElement, Bounds, ClipboardItem, Context, ImageFormat, ImageSource, MouseButton,
    MouseDownEvent, MouseMoveEvent, ObjectFit, Pixels, WeakEntity, canvas, div, img, prelude::*,
    px, rgba, svg,
};
use typst::diag::{FileError, FileResult};
use typst::foundations::{Bytes, Datetime, Duration};
use typst::layout::{Frame, FrameItem, Point as TypstPoint};
use typst::syntax::{FileId, RootedPath, Source, VirtualPath, VirtualRoot};
use typst::text::{Font, FontBook, FontInfo};
use typst::utils::LazyHash;
use typst::{Library, LibraryExt, World, WorldExt};
use typst_layout::PagedDocument;
use typst_svg::SvgOptions;

use crate::theme::{FONT_MONO, Theme, WEIGHT_MEDIUM, rem};

use super::root::RootView;

const COPY_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24">
	<path d="M0 0h24v24H0z" fill="none" />
	<g fill="none" stroke="currentColor" stroke-width="2">
		<rect width="10.5" height="10.5" x="8.5" y="8.5" rx="3.5" />
		<path stroke-linecap="round" stroke-linejoin="round" d="M15.5 8.5A3.5 3.5 0 0 0 12 5H8.5A3.5 3.5 0 0 0 5 8.5V12a3.5 3.5 0 0 0 3.5 3.5" />
	</g>
</svg>"#;

const COPY_DONE_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24">
	<path d="M0 0h24v24H0z" fill="none" />
	<g fill="none" stroke="currentColor" stroke-width="2">
		<rect width="10.5" height="10.5" x="8.5" y="8.5" rx="3.5" />
		<path stroke-linecap="round" stroke-linejoin="round" d="M15.5 8.5A3.5 3.5 0 0 0 12 5H8.5A3.5 3.5 0 0 0 5 8.5V12a3.5 3.5 0 0 0 3.5 3.5" />
		<path stroke-linecap="round" d="m11.5 13.79l1.49 1.48c.06.07.16.07.22 0l2.69-2.68" />
	</g>
</svg>"#;

impl RootView {
    pub fn active_is_typst(&self) -> bool {
        self.tabs
            .get(self.active_tab)
            .and_then(|t| t.path.as_deref())
            .is_some_and(is_typst_path)
    }

    pub fn toggle_typst_split_view(&mut self, cx: &mut Context<Self>) {
        self.typst_split_view = !self.typst_split_view;
        self.cached_wrap = None;
        cx.notify();
    }

    pub(super) fn copy_typst_error(&mut self, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.typst_error_copied = true;
        self.typst_error_copy_gen = self.typst_error_copy_gen.wrapping_add(1);
        let epoch = self.typst_error_copy_gen;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(2500))
                .await;
            let _ = this.update(cx, |root, cx| {
                if root.typst_error_copy_gen == epoch {
                    root.typst_error_copied = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Schedule an off-thread Typst preview recompile with a 500ms typing
    /// debounce (0ms on initial open, tab switch, or theme change).
    /// Defers reading/cloning buffer text until after the debounce expires.
    pub(super) fn schedule_typst_compile(
        &mut self,
        tab_id: usize,
        file_path: Option<String>,
        bg: u32,
        fg: u32,
        cx: &mut Context<Self>,
    ) {
        let mut h = DefaultHasher::new();
        tab_id.hash(&mut h);
        self.editor_version.hash(&mut h);
        file_path.hash(&mut h);
        bg.hash(&mut h);
        fg.hash(&mut h);
        let desired_key = h.finish();
        if self.typst_pending_key == desired_key {
            return;
        }
        self.typst_pending_key = desired_key;

        let immediate =
            self.typst_compiled_doc.is_none() || self.typst_compiled_tab != Some((tab_id, bg, fg));
        let delay = if immediate {
            std::time::Duration::ZERO
        } else {
            std::time::Duration::from_millis(500)
        };

        self.typst_debounce_task = Some(cx.spawn(async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            let raw_opt = this
                .update(cx, |root, _| {
                    if root.typst_pending_key != desired_key {
                        return None;
                    }
                    Some(
                        root.editors
                            .get(&tab_id)
                            .map(|e| e.text_string())
                            .unwrap_or_default(),
                    )
                })
                .ok()
                .flatten();
            let Some(raw) = raw_opt else {
                return;
            };
            let compiled = cx
                .background_executor()
                .spawn(async move {
                    compile_typst_document(&raw, file_path.as_deref(), bg, fg)
                })
                .await;
            let _ = this.update(cx, |root, cx| {
                if root.typst_pending_key == desired_key {
                    root.typst_compiled_doc = Some(compiled);
                    root.typst_compiled_tab = Some((tab_id, bg, fg));
                    cx.notify();
                }
            });
        }));
    }

    /// Compile an explicit Typst source string (e.g. a historical version in
    /// Version History split preview) immediately off the UI thread.
    pub(super) fn schedule_typst_compile_source(
        &mut self,
        source_tag: i64,
        source: String,
        file_path: Option<String>,
        bg: u32,
        fg: u32,
        cx: &mut Context<Self>,
    ) {
        let mut h = DefaultHasher::new();
        "history-preview".hash(&mut h);
        source_tag.hash(&mut h);
        file_path.hash(&mut h);
        bg.hash(&mut h);
        fg.hash(&mut h);
        let desired_key = h.finish();
        if self.typst_pending_key == desired_key {
            return;
        }
        self.typst_pending_key = desired_key;

        self.typst_debounce_task = Some(cx.spawn(async move |this, cx| {
            let compiled = cx
                .background_executor()
                .spawn(async move {
                    compile_typst_document(&source, file_path.as_deref(), bg, fg)
                })
                .await;
            let _ = this.update(cx, |root, cx| {
                if root.typst_pending_key == desired_key {
                    root.typst_compiled_doc = Some(compiled);
                    root.typst_compiled_tab = None;
                    cx.notify();
                }
            });
        }));
    }
}

/// Whether a file path is a Typst source document (`.typ`).
pub fn is_typst_path(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("typ"))
}

struct FontSlot {
    data: &'static [u8],
    face_index: u32,
    font: OnceLock<Option<Font>>,
}

struct TypstResources {
    library: LazyHash<Library>,
    book: LazyHash<FontBook>,
    slots: Vec<FontSlot>,
}

fn resources() -> &'static TypstResources {
    static RES: OnceLock<TypstResources> = OnceLock::new();
    RES.get_or_init(|| {
        let mut book = FontBook::new();
        let mut slots = Vec::new();
        // Index only lightweight `FontInfo` metadata upfront; actual `Font`
        // glyph tables are parsed lazily on first use to keep RAM low.
        for data in typst_assets::fonts() {
            for (face_index, info) in FontInfo::iter(data).enumerate() {
                book.push(info);
                slots.push(FontSlot {
                    data,
                    face_index: face_index as u32,
                    font: OnceLock::new(),
                });
            }
        }
        TypstResources {
            library: LazyHash::new(Library::default()),
            book: LazyHash::new(book),
            slots,
        }
    })
}

struct PeekletTypstWorld {
    main_id: FileId,
    main_source: Source,
    root_dir: Option<PathBuf>,
}

impl PeekletTypstWorld {
    fn new(source_text: String, root_dir: Option<PathBuf>) -> Self {
        let vpath = VirtualPath::new("main.typ").expect("valid virtual path");
        let main_id = FileId::new(RootedPath::new(VirtualRoot::Project, vpath));
        let main_source = Source::new(main_id, source_text);
        Self {
            main_id,
            main_source,
            root_dir,
        }
    }

    fn resolve_path(&self, id: FileId) -> FileResult<PathBuf> {
        let Some(root) = &self.root_dir else {
            return Err(FileError::NotFound(PathBuf::from(
                id.vpath().get_without_slash(),
            )));
        };
        id.vpath()
            .realize(root)
            .map_err(|_| FileError::AccessDenied)
    }
}

impl World for PeekletTypstWorld {
    fn library(&self) -> &LazyHash<Library> {
        &resources().library
    }

    fn book(&self) -> &LazyHash<FontBook> {
        &resources().book
    }

    fn main(&self) -> FileId {
        self.main_id
    }

    fn source(&self, id: FileId) -> FileResult<Source> {
        if id == self.main_id {
            return Ok(self.main_source.clone());
        }
        let path = self.resolve_path(id)?;
        let text = std::fs::read_to_string(&path).map_err(|e| FileError::from_io(e, &path))?;
        Ok(Source::new(id, text))
    }

    fn file(&self, id: FileId) -> FileResult<Bytes> {
        let path = self.resolve_path(id)?;
        let data = std::fs::read(&path).map_err(|e| FileError::from_io(e, &path))?;
        Ok(Bytes::new(data))
    }

    fn font(&self, index: usize) -> Option<Font> {
        let slot = resources().slots.get(index)?;
        slot.font
            .get_or_init(|| Font::new(Bytes::new(slot.data), slot.face_index))
            .clone()
    }

    fn today(&self, _offset: Option<Duration>) -> Option<Datetime> {
        let now = Local::now().date_naive();
        Datetime::from_ymd(now.year(), now.month() as u8, now.day() as u8)
    }
}

// ---------- SVG dimension scaling for HiDPI GPUI `img()` ----------

/// Parse `<svg ... width="12.34pt" height="56.78pt" ...>` dimensions (in pt/px)
/// and scale the root `width`/`height` attributes by `raster_scale` so GPUI's
/// SVG rasterizer produces crisp HiDPI output while we display it at logical
/// `(w, h)`.
fn prepare_typst_svg(svg: &str, raster_scale: f32) -> (Vec<u8>, f32, f32) {
    let mut w_val = 20.0_f32;
    let mut h_val = 16.0_f32;
    if let Some(tag_end) = svg.find('>') {
        let open_tag = &svg[..=tag_end];
        if let Some(w) = extract_pt_attr(open_tag, "width") {
            w_val = w;
        }
        if let Some(h) = extract_pt_attr(open_tag, "height") {
            h_val = h;
        }
        let rw = (w_val * raster_scale).ceil().max(1.0);
        let rh = (h_val * raster_scale).ceil().max(1.0);
        let patched = replace_attr(open_tag, "width", &format!("{rw:.1}px"));
        let patched = replace_attr(&patched, "height", &format!("{rh:.1}px"));
        let mut out = String::with_capacity(svg.len() + 32);
        out.push_str(&patched);
        out.push_str(&svg[tag_end + 1..]);
        return (out.into_bytes(), w_val, h_val);
    }
    (svg.as_bytes().to_vec(), w_val, h_val)
}

fn extract_pt_attr(tag: &str, name: &str) -> Option<f32> {
    let needle = format!("{name}=\"");
    let start = tag.find(&needle)? + needle.len();
    let end = tag[start..].find('"')? + start;
    let raw = tag[start..end].trim();
    if let Some(pt) = raw.strip_suffix("pt") {
        // 1pt = 4/3 CSS px.
        pt.trim().parse::<f32>().ok().map(|v| v * (4.0 / 3.0))
    } else if let Some(px_s) = raw.strip_suffix("px") {
        px_s.trim().parse::<f32>().ok()
    } else {
        raw.parse::<f32>().ok()
    }
}

fn replace_attr(tag: &str, name: &str, new_val: &str) -> String {
    let needle = format!("{name}=\"");
    if let Some(pos) = tag.find(&needle) {
        let val_start = pos + needle.len();
        if let Some(rel_end) = tag[val_start..].find('"') {
            let mut out = String::with_capacity(tag.len() + new_val.len());
            out.push_str(&tag[..val_start]);
            out.push_str(new_val);
            out.push_str(&tag[val_start + rel_end..]);
            return out;
        }
    }
    tag.to_string()
}

// ---------- Markdown KaTeX Math (`mitex` + `typst` + `typst-svg`) ----------

#[derive(Clone)]
pub struct RenderedMathSvg {
    pub image: Arc<gpui::Image>,
    pub width: f32,
    pub height: f32,
}

/// Convert a LaTeX math expression into a cached, theme-colored, HiDPI SVG
/// using `mitex` + `typst` + `typst-svg`.
pub fn render_latex_math_svg(
    latex: &str,
    font_size_px: f32,
    display: bool,
    text_color: u32,
) -> Option<RenderedMathSvg> {
    const MAX_CACHE: usize = 256;
    static CACHE: OnceLock<Mutex<HashMap<u64, Option<RenderedMathSvg>>>> = OnceLock::new();

    let size_tenths = (font_size_px * 10.0).round() as u32;
    let mut hasher = DefaultHasher::new();
    latex.hash(&mut hasher);
    display.hash(&mut hasher);
    size_tenths.hash(&mut hasher);
    text_color.hash(&mut hasher);
    let key = hasher.finish();

    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock() {
        if let Some(hit) = guard.get(&key) {
            return hit.clone();
        }
    }

    let result = compile_latex_math_uncached(latex, font_size_px, display, text_color);

    if let Ok(mut guard) = cache.lock() {
        if guard.len() >= MAX_CACHE {
            guard.clear();
        }
        guard.insert(key, result.clone());
    }
    result
}

fn compile_latex_math_uncached(
    latex: &str,
    font_size_px: f32,
    display: bool,
    text_color: u32,
) -> Option<RenderedMathSvg> {
    let typst_math = mitex::convert_math(latex, None).ok()?;
    // Match KaTeX's ~1.2x visual sizing relative to body text so math symbols,
    // subscripts, and fractions stay crisp and readable.
    let pt = (font_size_px * if display { 0.96 } else { 0.86 }).max(8.0);
    let r = (text_color >> 24) & 0xff;
    let g = (text_color >> 16) & 0xff;
    let b = (text_color >> 8) & 0xff;
    let hex = format!("{r:02x}{g:02x}{b:02x}");

    // Lightweight MiTeX helper shims + subtle 0.25pt stroke so New Computer
    // Modern Math's thin hairlines (e.g. Δ, ∫, fraction bars) render solidly
    // without dropping pixels at standard desktop DPI.
    let body = if display {
        format!("$ {typst_math} $")
    } else {
        format!("${typst_math}$")
    };
    let src = format!(
        "#set page(width: auto, height: auto, margin: 1.5pt, fill: none)\n\
         #set text(size: {pt:.2}pt, fill: rgb(\"#{hex}\"), stroke: 0.25pt + rgb(\"#{hex}\"))\n\
         #let mitexdisplay(x) = math.display(x)\n\
         #let mitexinline(x) = math.inline(x)\n\
         #let mitexscript(x) = math.script(x)\n\
         #let mitexsscript(x) = math.sscript(x)\n\
         #let mitexsqrt(..args) = {{ let a = args.pos(); if a.len() == 2 {{ math.root(a.at(0), a.at(1)) }} else {{ math.sqrt(a.at(0)) }} }}\n\
         #let mitexbold(x) = math.bold(x)\n\
         #let mitexmathbf(x) = math.bold(math.upright(x))\n\
         #let mitexmathrm(x) = math.upright(x)\n\
         #let mitexmathit(x) = math.italic(x)\n\
         #let mitexmathcal(x) = math.cal(x)\n\
         #let mitexmathbb(x) = math.bb(x)\n\
         #let mitexmathfrak(x) = math.frak(x)\n\
         #let mitexmathsf(x) = math.sans(x)\n\
         #let mitexmathtt(x) = math.mono(x)\n\
         #let mitexquad = h(1em)\n\
         #let mitexqquad = h(2em)\n\
         {body}\n"
    );

    let world = PeekletTypstWorld::new(src, None);
    let warned = typst::compile::<PagedDocument>(&world);
    // Evict Typst's global `comemo` memoization cache unconditionally (even on
    // compile error) so ASTs/frames never accumulate in RAM.
    typst::comemo::evict(0);
    let doc = warned.output.ok()?;
    let page = doc.pages().first()?;
    let svg = typst_svg::svg(page, &SvgOptions::default());
    // Rasterize 1:1 with logical display size so GPUI doesn't bilinear-downsample
    // thin glyph strokes without mipmaps.
    let (bytes, w, h) = prepare_typst_svg(&svg, 1.0);
    let image = Arc::new(gpui::Image::from_bytes(ImageFormat::Svg, bytes));
    Some(RenderedMathSvg {
        image,
        width: w,
        height: h,
    })
}

// ---------- Full `.typ` Document Live Preview ----------

#[derive(Clone, Debug)]
pub struct TypstTextSpan {
    /// Normalized `0.0..=1.0` page coordinates.
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub text: String,
}

#[derive(Clone, Copy, Debug)]
pub struct TypstSelection {
    pub page: usize,
    pub anchor: (f32, f32),
    pub current: (f32, f32),
    pub dragging: bool,
}

#[derive(Clone)]
pub struct RenderedTypstPage {
    pub image: Arc<gpui::Image>,
    pub width: f32,
    pub height: f32,
    pub spans: Vec<TypstTextSpan>,
}

#[derive(Clone, Debug)]
pub struct TypstError {
    pub message: String,
    /// 0-based line index in the main `.typ` document (if the error belongs to it).
    pub line: Option<usize>,
    /// 0-based column index in the main `.typ` document.
    pub col: Option<usize>,
}

#[derive(Clone)]
pub struct CompiledTypstDoc {
    pub pages: Vec<RenderedTypstPage>,
    pub errors: Vec<TypstError>,
}

fn collect_frame_spans(
    frame: &Frame,
    offset: TypstPoint,
    page_w: f32,
    page_h: f32,
    out: &mut Vec<TypstTextSpan>,
) {
    if page_w <= 0.0 || page_h <= 0.0 {
        return;
    }
    for (pos, item) in frame.items() {
        let abs = TypstPoint::new(offset.x + pos.x, offset.y + pos.y);
        match item {
            FrameItem::Group(group) => {
                collect_frame_spans(&group.frame, abs, page_w, page_h, out);
            }
            FrameItem::Text(text_item) => {
                let s = text_item.text.as_str();
                if s.is_empty() {
                    continue;
                }
                let size_pt = text_item.size.to_pt() as f32;
                let width_pt = text_item.width().to_pt() as f32;
                let x = abs.x.to_pt() as f32;
                // Typst text origin `abs.y` is the baseline.
                let baseline_y = abs.y.to_pt() as f32;
                let top_y = (baseline_y - size_pt * 0.85).max(0.0);
                let bot_y = (baseline_y + size_pt * 0.25).min(page_h);
                out.push(TypstTextSpan {
                    x0: (x / page_w).clamp(0.0, 1.0),
                    y0: (top_y / page_h).clamp(0.0, 1.0),
                    x1: ((x + width_pt.max(2.0)) / page_w).clamp(0.0, 1.0),
                    y1: (bot_y / page_h).clamp(0.0, 1.0),
                    text: s.to_string(),
                });
            }
            _ => {}
        }
    }
}

/// Extract the selected substring and highlight rects `(x0, y0, x1, y1)` for a
/// Typst page selection (using reading-order selection identical to PDF).
pub fn typst_selection_spans(
    spans: &[TypstTextSpan],
    sel: TypstSelection,
) -> (String, Vec<(f32, f32, f32, f32)>) {
    let (ax, ay) = sel.anchor;
    let (cx, cy) = sel.current;
    if (ax - cx).abs() < 0.002 && (ay - cy).abs() < 0.002 {
        return (String::new(), Vec::new());
    }
    let ((sx, sy), (ex, ey)) = if ay < cy - 0.01 || ((ay - cy).abs() <= 0.01 && ax <= cx) {
        ((ax, ay), (cx, cy))
    } else {
        ((cx, cy), (ax, ay))
    };

    let mut text_out = String::new();
    let mut rects = Vec::new();
    let mut last_y: Option<f32> = None;

    for sp in spans {
        let mid_y = (sp.y0 + sp.y1) * 0.5;
        let line_tol = (sp.y1 - sp.y0).max(0.012) * 0.6;
        if sp.y1 < sy - line_tol * 0.4 || sp.y0 > ey + line_tol * 0.4 {
            continue;
        }
        let on_first = (mid_y - sy).abs() <= line_tol || sp.y0 <= sy && sy <= sp.y1;
        let on_last = (mid_y - ey).abs() <= line_tol || sp.y0 <= ey && ey <= sp.y1;
        let rx0 = if on_first { sx.max(sp.x0) } else { sp.x0 };
        let rx1 = if on_last { ex.min(sp.x1) } else { sp.x1 };
        if rx1 <= rx0 + 0.001 {
            continue;
        }
        let w = (sp.x1 - sp.x0).max(0.0001);
        let f0 = ((rx0 - sp.x0) / w).clamp(0.0, 1.0);
        let f1 = ((rx1 - sp.x0) / w).clamp(0.0, 1.0);
        let chars: Vec<char> = sp.text.chars().collect();
        let n = chars.len();
        if n == 0 {
            continue;
        }
        let i0 = ((f0 * n as f32).floor() as usize).min(n);
        let i1 = ((f1 * n as f32).ceil() as usize).clamp(i0, n);
        if i0 < i1 {
            if let Some(prev_y) = last_y {
                if (mid_y - prev_y).abs() > line_tol {
                    text_out.push('\n');
                } else if !text_out.ends_with(' ') && !text_out.ends_with('\n') {
                    text_out.push(' ');
                }
            }
            for &ch in &chars[i0..i1] {
                text_out.push(ch);
            }
            last_y = Some(mid_y);
            rects.push((rx0, sp.y0, rx1, sp.y1));
        }
    }
    (text_out, rects)
}

/// Compile a `.typ` document (cached by `(file_path, content_hash, theme)`)
/// into theme-compatible vector SVG pages with selectable text spans.
/// Resizing the split pane scales on the GPU without recompiling or leaking textures.
pub fn compile_typst_document(
    source_text: &str,
    file_path: Option<&str>,
    page_bg: u32,
    text_fg: u32,
) -> CompiledTypstDoc {
    static CACHE: OnceLock<Mutex<Option<(u64, CompiledTypstDoc)>>> = OnceLock::new();

    let mut hasher = DefaultHasher::new();
    file_path.hash(&mut hasher);
    source_text.hash(&mut hasher);
    page_bg.hash(&mut hasher);
    text_fg.hash(&mut hasher);
    let key = hasher.finish();

    let cache = CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock() {
        if let Some((cached_key, doc)) = guard.as_ref() {
            if *cached_key == key {
                return doc.clone();
            }
        }
    }

    let bg_hex = format!(
        "{:02x}{:02x}{:02x}",
        (page_bg >> 24) & 0xff,
        (page_bg >> 16) & 0xff,
        (page_bg >> 8) & 0xff
    );
    let fg_hex = format!(
        "{:02x}{:02x}{:02x}",
        (text_fg >> 24) & 0xff,
        (text_fg >> 16) & 0xff,
        (text_fg >> 8) & 0xff
    );
    let themed_source = format!(
        "#set page(fill: rgb(\"#{bg_hex}\"))\n#set text(fill: rgb(\"#{fg_hex}\"))\n{source_text}"
    );

    let root_dir = file_path.and_then(|p| Path::new(p).parent().map(Path::to_path_buf));
    let world = PeekletTypstWorld::new(themed_source, root_dir);
    let warned = typst::compile::<PagedDocument>(&world);
    typst::comemo::evict(0);

    let compiled = match warned.output {
        Ok(doc) => {
            let mut pages = Vec::with_capacity(doc.pages().len());
            for page in doc.pages() {
                let page_w_pt = page.frame.width().to_pt() as f32;
                let page_h_pt = page.frame.height().to_pt() as f32;
                let mut spans = Vec::new();
                collect_frame_spans(
                    &page.frame,
                    TypstPoint::zero(),
                    page_w_pt,
                    page_h_pt,
                    &mut spans,
                );
                let svg = typst_svg::svg(page, &SvgOptions::default());
                let (bytes, w, h) = prepare_typst_svg(&svg, 1.0);
                let image = Arc::new(gpui::Image::from_bytes(ImageFormat::Svg, bytes));
                pages.push(RenderedTypstPage {
                    image,
                    width: w,
                    height: h,
                    spans,
                });
            }
            CompiledTypstDoc {
                pages,
                errors: Vec::new(),
            }
        }
        Err(errs) => {
            const PREAMBLE_LINES: usize = 2;
            let messages = errs
                .iter()
                .map(|e| {
                    let mut main_line: Option<usize> = None;
                    let mut main_col: Option<usize> = None;
                    let loc = e.span.id().and_then(|id| {
                        let range = world.range(e.span)?;
                        if id == world.main_id {
                            let (line0, col0) =
                                world.main_source.lines().byte_to_line_column(range.start)?;
                            let adj_line0 = line0.saturating_sub(PREAMBLE_LINES);
                            main_line = Some(adj_line0);
                            main_col = Some(col0);
                            Some(format!("Line {}, Col {}", adj_line0 + 1, col0 + 1))
                        } else {
                            let src = world.source(id).ok()?;
                            let (line0, col0) = src.lines().byte_to_line_column(range.start)?;
                            let fname = id.vpath().get_without_slash();
                            Some(format!("{fname}:{}:{}", line0 + 1, col0 + 1))
                        }
                    });
                    let mut out = match loc {
                        Some(l) => format!("{l}: {}", e.message),
                        None => e.message.to_string(),
                    };
                    for hint in &e.hints {
                        out.push_str(&format!("\n  hint: {}", hint.v));
                    }
                    TypstError {
                        message: out,
                        line: main_line,
                        col: main_col,
                    }
                })
                .collect::<Vec<_>>();
            CompiledTypstDoc {
                pages: Vec::new(),
                errors: messages,
            }
        }
    };

    if let Ok(mut guard) = cache.lock() {
        *guard = Some((key, compiled.clone()));
    }
    compiled
}

/// Render the right-hand Split-View preview pane for a `.typ` document with
/// responsive width scaling, theme colors, and selectable/copyable text.
///
/// Takes an already-compiled `CompiledTypstDoc` (produced asynchronously off
/// the UI thread with typing debounce) so typing never blocks the UI thread.
pub fn render_typst_preview_pane(
    doc: Option<&CompiledTypstDoc>,
    pane_w: f32,
    selection: Option<TypstSelection>,
    error_copied: bool,
    page_bounds: Rc<RefCell<HashMap<usize, (f32, f32, f32, f32)>>>,
    root: WeakEntity<RootView>,
    t: &Theme,
) -> AnyElement {
    let Some(doc) = doc else {
        return div()
            .id("typst-preview-loading")
            .w_full()
            .h_full()
            .bg(rgba(t.bg_sunken))
            .into_any_element();
    };
    let target_w = (pane_w - 40.0).clamp(240.0, 1400.0);

    if !doc.errors.is_empty() && doc.pages.is_empty() {
        let all_errors = doc
            .errors
            .iter()
            .map(|e| e.message.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let root_copy = root.clone();
        let copy_icon = if error_copied { COPY_DONE_ICON } else { COPY_ICON };
        return div()
            .id("typst-preview-errors")
            .w_full()
            .h_full()
            .bg(rgba(t.bg_sunken))
            .p(px(20.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(WEIGHT_MEDIUM)
                            .text_color(rgba(t.error))
                            .child("Typst compilation error"),
                    )
                    .child(
                        div()
                            .id("typst-copy-error")
                            .size(rem(28.))
                            .rounded(rem(8.))
                            .bg(rgba(t.bg_canvas))
                            .border_1()
                            .border_color(rgba(t.border_subtle))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| {
                                s.bg(rgba(t.bg_hover))
                                    .border_color(rgba(t.border_color))
                                    .text_color(rgba(t.text_primary))
                            })
                            .text_color(rgba(if error_copied {
                                t.text_primary
                            } else {
                                t.text_secondary
                            }))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation();
                            })
                            .on_click(move |_, _, cx| {
                                let text = all_errors.clone();
                                let _ = root_copy.update(cx, |root, cx| {
                                    root.copy_typst_error(text, cx);
                                });
                            })
                            .child(
                                svg()
                                    .data(copy_icon)
                                    .size(rem(19.))
                                    .text_color(rgba(if error_copied {
                                        t.text_primary
                                    } else {
                                        t.text_secondary
                                    })),
                            ),
                    ),
            )
            .children(doc.errors.iter().enumerate().map(|(idx, err)| {
                let target_loc = err.line.map(|l| (l, err.col.unwrap_or(0)));
                let root_jump = root.clone();
                div()
                    .id(format!("typst-error-{idx}"))
                    .p(px(10.))
                    .rounded(rem(8.))
                    .bg(rgba(t.bg_canvas))
                    .border_1()
                    .border_color(rgba(t.border_subtle))
                    .font_family(FONT_MONO)
                    .text_xs()
                    .text_color(rgba(t.text_primary))
                    .when(target_loc.is_some(), |d| {
                        d.cursor_pointer()
                            .hover(|s| {
                                s.bg(rgba(t.bg_hover))
                                    .border_color(rgba(t.border_color))
                            })
                    })
                    .when_some(target_loc, |d, (line, col)| {
                        d.on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .on_click(move |_, window, cx| {
                            let _ = root_jump.update(cx, |root, cx| {
                                root.jump_to_typst_error(line, col, window, cx);
                            });
                        })
                    })
                    .child(err.message.clone())
            }))
            .into_any_element();
    }

    let sel_color = t.selection;
    div()
        .id("typst-preview-pane")
        .w_full()
        .h_full()
        .bg(rgba(t.bg_sunken))
        .overflow_y_scroll()
        .p(px(20.))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(16.))
        .children(doc.pages.iter().enumerate().map(|(i, page)| {
            let disp_w = target_w;
            let disp_h = (page.height * (disp_w / page.width.max(1.0))).max(1.0);
            let bounds_rec = page_bounds.clone();
            let bounds_down = page_bounds.clone();
            let bounds_move = page_bounds.clone();
            let root_down = root.clone();
            let root_move = root.clone();
            let root_up = root.clone();
            let page_image = page.image.clone();

            let sel_rects = selection
                .filter(|s| s.page == i)
                .map(|s| typst_selection_spans(&page.spans, s).1)
                .unwrap_or_default();

            div()
                .id(format!("typst-page-{i}"))
                .relative()
                .w(px(disp_w))
                .h(px(disp_h))
                .flex_shrink_0()
                .rounded(px(4.))
                .overflow_hidden()
                .bg(rgba(t.bg_canvas))
                .border_1()
                .border_color(rgba(t.border_subtle))
                .shadow(vec![t.shadow_sm()])
                .cursor_text()
                .child(
                    canvas(
                        |_, _, _| {},
                        move |bounds: Bounds<Pixels>, _, _, _| {
                            bounds_rec.borrow_mut().insert(
                                i,
                                (
                                    bounds.origin.x.as_f32(),
                                    bounds.origin.y.as_f32(),
                                    bounds.size.width.as_f32(),
                                    bounds.size.height.as_f32(),
                                ),
                            );
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
                .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, _, cx| {
                    if let Some(&(bx, by, bw, bh)) = bounds_down.borrow().get(&i) {
                        let nx = ((ev.position.x.as_f32() - bx) / bw.max(1.0)).clamp(0.0, 1.0);
                        let ny = ((ev.position.y.as_f32() - by) / bh.max(1.0)).clamp(0.0, 1.0);
                        let _ = root_down.update(cx, |root, cx| {
                            root.typst_selection = Some(TypstSelection {
                                page: i,
                                anchor: (nx, ny),
                                current: (nx, ny),
                                dragging: true,
                            });
                            cx.notify();
                        });
                    }
                    cx.stop_propagation();
                })
                .on_mouse_move(move |ev: &MouseMoveEvent, _, cx| {
                    if let Some(&(bx, by, bw, bh)) = bounds_move.borrow().get(&i) {
                        let nx = ((ev.position.x.as_f32() - bx) / bw.max(1.0)).clamp(0.0, 1.0);
                        let ny = ((ev.position.y.as_f32() - by) / bh.max(1.0)).clamp(0.0, 1.0);
                        let _ = root_move.update(cx, |root, cx| {
                            if let Some(sel) = root.typst_selection.as_mut() {
                                if sel.dragging && sel.page == i {
                                    sel.current = (nx, ny);
                                    cx.notify();
                                }
                            }
                        });
                    }
                })
                .on_mouse_up(MouseButton::Left, move |_, _, cx| {
                    let _ = root_up.update(cx, |root, cx| {
                        if let Some(sel) = root.typst_selection.as_mut() {
                            sel.dragging = false;
                            cx.notify();
                        }
                    });
                })
                .child(
                    img(ImageSource::Image(page_image))
                        .w(px(disp_w))
                        .h(px(disp_h))
                        .object_fit(ObjectFit::Contain),
                )
                .children(sel_rects.into_iter().map(|(x0, y0, x1, y1)| {
                    div()
                        .absolute()
                        .left(px(x0 * disp_w))
                        .top(px(y0 * disp_h))
                        .w(px(((x1 - x0) * disp_w).max(2.0)))
                        .h(px(((y1 - y0) * disp_h).max(4.0)))
                        .bg(rgba(sel_color))
                }))
        }))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiles_physics_katex_formulas_via_mitex_and_typst() {
        for formula in [
            r"U",
            r"K",
            r"PE = \frac{1}{2}kx^2",
            r"\therefore F=kx",
            r"F=\frac{-\mathrm{d}U}{\mathrm{d}{x}}",
            r"J = \Delta{p}=area=m\Delta{v}=F\Delta{t}",
            r"W=\int{F}dx",
        ] {
            let rendered = render_latex_math_svg(formula, 15.0, true, 0x1e1e1cff)
                .unwrap_or_else(|| panic!("failed to compile formula: {formula}"));
            assert!(rendered.width > 1.0);
            assert!(rendered.height > 1.0);
        }
    }

    #[test]
    fn compiles_typst_document_pages() {
        let doc = compile_typst_document("= Hello Typst\n$ E = m c^2 $", None, 0xf9f8f6ff, 0x1e1e1cff);
        assert!(doc.errors.is_empty(), "errors: {:?}", doc.errors);
        assert_eq!(doc.pages.len(), 1);
        assert!(!doc.pages[0].spans.is_empty());
    }
}
