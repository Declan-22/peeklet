//! Image and PDF preview rendering + ink annotation canvas layer.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, ClipboardItem, Context, CursorStyle, FontWeight, ImageSource, MouseButton,
    MouseDownEvent, MouseExitEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, ScrollWheelEvent,
    WeakEntity, Window, canvas, div, img, prelude::*, px, rgba, svg,
};

use super::chrome::{TOOLBAR_HEIGHT, TOP_BAR_HEIGHT};
use super::ink::{self, InkStroke};
use super::media_io::{
    InkRenderCache, MAX_CACHED_INK_VERTICES, PdfDocState, PdfTextSpan, build_ink_groups,
    copy_image_to_system_clipboard, crop_and_bake_image, file_name_of, fill_ink_groups,
    image_crop_bounds, load_image_asset, load_pdf_summary, render_pdf_page, render_pdf_thumbnail,
    save_image_copy_as, save_reordered_pdf_bytes,
};
use super::root::{PdfPageReorderDrag, RootView};

#[derive(Clone, Debug)]
pub(super) struct PdfSelection {
    pub path: String,
    pub page: usize,
    /// Anchor `(norm_x, norm_y)` in `[0..1]` page coordinates.
    pub anchor: (f32, f32),
    /// Active drag head `(norm_x, norm_y)` in `[0..1]` page coordinates.
    pub head: (f32, f32),
    pub dragging: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum CropHandle {
    TopLeft,
    Top,
    TopRight,
    Right,
    BottomRight,
    Bottom,
    BottomLeft,
    Left,
    Move,
}

const ICON_COPY_IMAGE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24">
	<path d="M0 0h24v24H0z" fill="none" />
	<g fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.9">
		<path d="M7.5 14.5c0-3.3 0-4.95 1.025-5.975S11.2 7.5 14.5 7.5s4.95 0 5.975 1.025S21.5 11.2 21.5 14.5s0 4.95-1.025 5.975S17.8 21.5 14.5 21.5s-4.95 0-5.975-1.025S7.5 17.8 7.5 14.5" />
		<path d="M7.5 16.5c-1.396 0-2.095 0-2.656-.196a3.5 3.5 0 0 1-2.148-2.148C2.5 13.595 2.5 12.896 2.5 11.5v-2c0-3.3 0-4.95 1.025-5.975S6.2 2.5 9.5 2.5h2c1.396 0 2.095 0 2.656.196a3.5 3.5 0 0 1 2.148 2.148c.196.561.196 1.26.196 2.656" />
	</g>
</svg>"#;

const ICON_SAVE_COPY: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24">
	<path d="M0 0h24v24H0z" fill="none" />
	<g fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.9">
		<path d="m3 16l4.47-4.47a1.81 1.81 0 0 1 2.56 0L14 15.5m1.5 1.5L14 15.5m7 .5l-2.47-2.47a1.81 1.81 0 0 0-2.56 0L14 15.5" />
		<path d="M21.5 12c0 4.23 0 6.345-1.198 7.747q-.256.3-.555.555C18.345 21.5 16.23 21.5 12 21.5s-6.345 0-7.747-1.198q-.256-.3-.555-.555C2.5 18.345 2.5 16.23 2.5 12s0-6.345 1.198-7.747q.256-.3.555-.555C5.655 2.5 7.77 2.5 12 2.5h1.5" />
		<path d="M21.5 6.5c-.59.607-2.16 3-3 3s-2.41-2.393-3-3m3 2.5V2.5" />
	</g>
</svg>"#;

/// Compute the selected `(highlight_x0, highlight_x1, selected_substring)` for a
/// single `PdfTextSpan` given normalized selection endpoints `(anchor, head)`.
fn pdf_span_selection_slice<'a>(
    span: &'a PdfTextSpan,
    anchor: (f32, f32),
    head: (f32, f32),
) -> Option<(f32, f32, &'a str)> {
    let span_mid_y = (span.y0 + span.y1) * 0.5;
    let span_h = (span.y1 - span.y0).max(0.006);
    let line_tol = span_h * 0.55;

    // Order selection endpoints in reading order (top-to-bottom, then left-to-right).
    let (start, end) = if (anchor.1 - head.1).abs() <= line_tol {
        if anchor.0 <= head.0 {
            (anchor, head)
        } else {
            (head, anchor)
        }
    } else if anchor.1 < head.1 {
        (anchor, head)
    } else {
        (head, anchor)
    };

    if span_mid_y < start.1 - line_tol || span_mid_y > end.1 + line_tol {
        return None;
    }

    let on_start_line = (span_mid_y - start.1).abs() <= line_tol;
    let on_end_line = (span_mid_y - end.1).abs() <= line_tol;

    let sel_x0 = if on_start_line {
        start.0.max(span.x0)
    } else {
        span.x0
    };
    let sel_x1 = if on_end_line {
        end.0.min(span.x1)
    } else {
        span.x1
    };

    if sel_x1 <= sel_x0 + 0.0005 {
        return None;
    }

    let span_w = (span.x1 - span.x0).max(0.0001);
    let chars: Vec<(usize, char)> = span.text.char_indices().collect();
    let n = chars.len();
    if n == 0 {
        return None;
    }
    let frac0 = ((sel_x0 - span.x0) / span_w).clamp(0.0, 1.0);
    let frac1 = ((sel_x1 - span.x0) / span_w).clamp(0.0, 1.0);
    let c0 = (frac0 * n as f32).floor() as usize;
    let c1 = (frac1 * n as f32).ceil() as usize;
    let c0 = c0.min(n);
    let c1 = c1.min(n);
    if c0 >= c1 {
        return None;
    }
    let b0 = chars[c0].0;
    let b1 = if c1 >= n { span.text.len() } else { chars[c1].0 };
    let hx0 = span.x0 + (c0 as f32 / n as f32) * span_w;
    let hx1 = span.x0 + (c1 as f32 / n as f32) * span_w;
    Some((hx0, hx1, &span.text[b0..b1]))
}

const PDF_TOP_PAD: f32 = 20.0;
const PDF_BOTTOM_PAD: f32 = 28.0;
const PDF_PAGE_GAP: f32 = 16.0;

/// Compute `(y_top, disp_w, disp_h)` for each PDF page and the total scrollable height.
pub(super) fn pdf_page_layout(page_sizes: &[(f32, f32)], avail_w: f32) -> (Vec<(f32, f32, f32)>, f32) {
    let mut out = Vec::with_capacity(page_sizes.len());
    let mut y = PDF_TOP_PAD;
    for &(pt_w, pt_h) in page_sizes {
        let aspect = pt_w.max(1.0) / pt_h.max(1.0);
        let disp_w = avail_w;
        let disp_h = disp_w / aspect;
        out.push((y, disp_w, disp_h));
        y += disp_h + PDF_PAGE_GAP;
    }
    let total_h = if page_sizes.is_empty() {
        0.0
    } else {
        y - PDF_PAGE_GAP + PDF_BOTTOM_PAD
    };
    (out, total_h)
}

pub(crate) const PDF_THUMB_GAP: f32 = 8.0;
const PDF_THUMB_TOP_PAD: f32 = 4.0;
const PDF_THUMB_BOTTOM_PAD: f32 = 12.0;

/// Deterministic `(thumb_w, thumb_h, card_h)` for a sidebar PDF thumbnail card.
pub(crate) fn pdf_thumb_card_dims(pt_w: f32, pt_h: f32) -> (f32, f32, f32) {
    let max_w = 168.0_f32;
    let max_h = 212.0_f32;
    let aspect = pt_w.max(1.0) / pt_h.max(1.0);
    let (thumb_w, thumb_h) = if max_w / aspect <= max_h {
        (max_w, max_w / aspect)
    } else {
        (max_h * aspect, max_h)
    };
    // 6px pt + 4px pb + 2px gap + 16px page label + 2px border
    let card_h = thumb_h + 30.0;
    (thumb_w, thumb_h, card_h)
}

pub(crate) struct PdfVisibleThumb {
    pub display_idx: usize,
    pub src_page: usize,
    pub y_top: f32,
    pub thumb_w: f32,
    pub thumb_h: f32,
    pub image: Option<std::sync::Arc<gpui::RenderImage>>,
}

fn ordered_pdf_sizes(doc: &PdfDocState) -> Vec<(f32, f32)> {
    doc.page_order
        .iter()
        .copied()
        .map(|src_idx| doc.page_sizes.get(src_idx).copied().unwrap_or((612.0, 792.0)))
        .collect()
}

fn parse_persisted_pdf_order(raw: &str, count: usize) -> Option<Vec<usize>> {
    let parsed: Vec<usize> = raw
        .split(',')
        .filter(|s| !s.is_empty())
        .map(|s| s.parse::<usize>().ok())
        .collect::<Option<Vec<_>>>()?;
    if parsed.len() != count {
        return None;
    }
    let mut seen = vec![false; count];
    for &idx in &parsed {
        if idx >= count || seen[idx] {
            return None;
        }
        seen[idx] = true;
    }
    Some(parsed)
}

impl RootView {
    pub(super) fn pdf_selected_text(&self) -> Option<String> {
        let sel = self.pdf_selection.as_ref()?;
        let doc = self.pdf_docs.get(&sel.path)?;
        let src_page = *doc.page_order.get(sel.page)?;
        let spans = doc.page_texts.get(src_page)?;
        let mut out = String::new();
        let mut last_y: Option<f32> = None;
        for span in spans {
            if let Some((_, _, text)) = pdf_span_selection_slice(span, sel.anchor, sel.head) {
                if !out.is_empty() {
                    let mid_y = (span.y0 + span.y1) * 0.5;
                    let line_h = (span.y1 - span.y0).max(0.008);
                    if last_y.is_some_and(|py| (mid_y - py).abs() > line_h * 0.7) {
                        out.push('\n');
                    } else if !out.ends_with(' ') && !text.starts_with(' ') {
                        out.push(' ');
                    }
                }
                out.push_str(text);
                last_y = Some((span.y0 + span.y1) * 0.5);
            }
        }
        (!out.is_empty()).then_some(out)
    }

    pub(super) fn pdf_select_all(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self
            .tabs
            .get(self.active_tab)
            .and_then(|t| t.path.clone())
        else {
            return;
        };
        let page = self
            .pdf_docs
            .get(&path)
            .map(|d| d.active_page)
            .unwrap_or(0);
        self.pdf_selection = Some(PdfSelection {
            path,
            page,
            anchor: (0.0, 0.0),
            head: (1.0, 1.0),
            dragging: false,
        });
        cx.notify();
    }

    /// Jump the virtualized PDF viewport directly to `page_idx` (0-based)
    /// without requiring a `&mut Context` (used internally by search updates).
    pub(super) fn scroll_pdf_to_page_quiet(&mut self, page_idx: usize, window: &mut Window) {
        let Some(path) = self
            .tabs
            .get(self.active_tab)
            .and_then(|t| t.path.clone())
        else {
            return;
        };
        let (left_occ, right_occ) = self.dock_occupancy();
        let view_w = window.viewport_size().width.as_f32().max(1.0);
        let view_h = Self::viewport_h(window).max(1.0);
        let avail_w = (view_w - left_occ - right_occ - 64.0).clamp(200.0, 920.0);
        if let Some(doc) = self.pdf_docs.get_mut(&path) {
            let ordered = ordered_pdf_sizes(doc);
            let (layout, total_h) = pdf_page_layout(&ordered, avail_w);
            if let Some(&(y_top, _, _)) = layout.get(page_idx) {
                let max_scroll = (total_h - view_h).max(0.0);
                doc.scroll_offset = (y_top - PDF_TOP_PAD).clamp(0.0, max_scroll);
                doc.active_page = page_idx;
            }
        }
    }

    /// Jump the virtualized PDF viewport directly to `page_idx` (0-based).
    pub(crate) fn jump_to_pdf_page(
        &mut self,
        page_idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.scroll_pdf_to_page_quiet(page_idx, window);
        cx.notify();
    }

    fn active_pdf_path(&self) -> Option<String> {
        let path = self.tabs.get(self.active_tab)?.path.as_deref()?;
        self.pdf_docs.contains_key(path).then(|| path.to_string())
    }

    pub(super) fn pdf_can_undo(&self) -> bool {
        self.active_pdf_path()
            .and_then(|p| self.pdf_docs.get(&p))
            .is_some_and(|d| !d.order_undo.is_empty())
    }

    pub(super) fn pdf_can_redo(&self) -> bool {
        self.active_pdf_path()
            .and_then(|p| self.pdf_docs.get(&p))
            .is_some_and(|d| !d.order_redo.is_empty())
    }

    fn sync_pdf_dirty(&mut self, path: &str) {
        let is_dirty = self
            .pdf_docs
            .get(path)
            .is_some_and(|d| d.page_order != d.saved_page_order);
        let tab_ids: Vec<usize> = self
            .tabs
            .iter()
            .filter(|t| t.path.as_deref() == Some(path))
            .map(|t| t.id)
            .collect();
        if is_dirty {
            for id in tab_ids {
                self.dirty_tabs.insert(id);
            }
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
            for id in tab_ids {
                self.dirty_tabs.remove(&id);
            }
            self.store.set(&format!("pdf_order:{}", path), "");
            self.store.set(&format!("dirty:{}", path), "0");
        }
    }

    pub(super) fn undo_pdf_order(&mut self) -> bool {
        let Some(path) = self.active_pdf_path() else {
            return false;
        };
        let Some(doc) = self.pdf_docs.get_mut(&path) else {
            return false;
        };
        let Some(prev) = doc.order_undo.pop() else {
            return false;
        };
        let cur = std::mem::replace(&mut doc.page_order, prev);
        doc.order_redo.push(cur);
        doc.active_page = doc.active_page.min(doc.page_order.len().saturating_sub(1));
        self.pdf_selection = None;
        self.sync_pdf_dirty(&path);
        true
    }

    pub(super) fn redo_pdf_order(&mut self) -> bool {
        let Some(path) = self.active_pdf_path() else {
            return false;
        };
        let Some(doc) = self.pdf_docs.get_mut(&path) else {
            return false;
        };
        let Some(next) = doc.order_redo.pop() else {
            return false;
        };
        let cur = std::mem::replace(&mut doc.page_order, next);
        doc.order_undo.push(cur);
        doc.active_page = doc.active_page.min(doc.page_order.len().saturating_sub(1));
        self.pdf_selection = None;
        self.sync_pdf_dirty(&path);
        true
    }

    pub(super) fn save_reordered_pdf(&mut self, path: &str, cx: &mut Context<Self>) {
        let Some((bytes, order)) = self
            .pdf_docs
            .get(path)
            .map(|d| (d.bytes.clone(), d.page_order.clone()))
        else {
            return;
        };
        if let Ok(reordered) = save_reordered_pdf_bytes(&bytes, &order) {
            if std::fs::write(path, &reordered).is_ok() {
                if let Some(doc) = self.pdf_docs.get_mut(path) {
                    doc.saved_page_order = order;
                }
                self.sync_pdf_dirty(path);
                cx.notify();
            }
        }
    }

    fn pdf_thumb_height_of(&self, path: &str, src_page: usize) -> f32 {
        let (pt_w, pt_h) = self
            .pdf_docs
            .get(path)
            .and_then(|d| d.page_sizes.get(src_page).copied())
            .unwrap_or((612.0, 792.0));
        pdf_thumb_card_dims(pt_w, pt_h).2
    }

    pub(crate) fn scroll_pdf_thumbs(&mut self, delta_y: f32, view_h: f32, cx: &mut Context<Self>) {
        let Some(path) = self.active_pdf_path() else {
            return;
        };
        if let Some(doc) = self.pdf_docs.get_mut(&path) {
            let total_h = Self::pdf_thumbs_total_height(doc);
            let max_scroll = (total_h - view_h).max(0.0);
            let next = (doc.thumb_scroll_offset - delta_y).clamp(0.0, max_scroll);
            if (next - doc.thumb_scroll_offset).abs() > 0.25 {
                doc.thumb_scroll_offset = next;
                cx.notify();
            }
        }
    }

    fn pdf_thumbs_total_height(doc: &PdfDocState) -> f32 {
        let mut y = PDF_THUMB_TOP_PAD;
        for &src_idx in &doc.page_order {
            let (w, h) = doc.page_sizes.get(src_idx).copied().unwrap_or((612.0, 792.0));
            let (_, _, card_h) = pdf_thumb_card_dims(w, h);
            y += card_h + PDF_THUMB_GAP;
        }
        if doc.page_order.is_empty() {
            0.0
        } else {
            y - PDF_THUMB_GAP + PDF_THUMB_BOTTOM_PAD
        }
    }

    /// Virtualized sidebar thumbnail slice: returns ONLY the thumbnails visible
    /// inside `view_h` (plus 1-page buffer above/below and the actively dragged
    /// page if any), avoiding mounting 60+ GPU textures on every frame.
    pub(crate) fn pdf_visible_thumbs(
        &self,
        view_h: f32,
    ) -> (Vec<PdfVisibleThumb>, usize, f32) {
        let Some(path) = self.active_pdf_path() else {
            return (Vec::new(), 0, 0.0);
        };
        let Some(doc) = self.pdf_docs.get(&path) else {
            return (Vec::new(), 0, 0.0);
        };
        let total_h = Self::pdf_thumbs_total_height(doc);
        let max_scroll = (total_h - view_h).max(0.0);
        let scroll = doc.thumb_scroll_offset.clamp(0.0, max_scroll);
        let vis_top = scroll - 260.0;
        let vis_bot = scroll + view_h + 260.0;
        let dragged_src = self
            .pdf_page_reorder
            .as_ref()
            .filter(|d| d.active && d.path == path)
            .map(|d| d.src_page);

        let mut out = Vec::with_capacity(8);
        let mut y = PDF_THUMB_TOP_PAD;
        for (display_idx, &src_page) in doc.page_order.iter().enumerate() {
            let (pt_w, pt_h) = doc
                .page_sizes
                .get(src_page)
                .copied()
                .unwrap_or((612.0, 792.0));
            let (thumb_w, thumb_h, card_h) = pdf_thumb_card_dims(pt_w, pt_h);
            let y_bot = y + card_h;
            if (y_bot >= vis_top && y <= vis_bot) || dragged_src == Some(src_page) {
                let image = doc
                    .thumbnails
                    .get(src_page)
                    .and_then(|p| p.as_ref().map(|r| r.image.clone()))
                    .or_else(|| doc.pages.get(&src_page).map(|r| r.image.clone()));
                out.push(PdfVisibleThumb {
                    display_idx,
                    src_page,
                    y_top: y,
                    thumb_w,
                    thumb_h,
                    image,
                });
            }
            y += card_h + PDF_THUMB_GAP;
        }
        (out, doc.active_page, scroll)
    }

    pub(crate) fn begin_pdf_page_reorder(
        &mut self,
        src_page: usize,
        y: f32,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self.active_pdf_path() else {
            return;
        };
        let Some(initial_order) = self.pdf_docs.get(&path).map(|d| d.page_order.clone()) else {
            return;
        };
        self.pdf_page_reorder = Some(PdfPageReorderDrag {
            path,
            src_page,
            origin_y: y,
            offset_y: 0.0,
            active: false,
            initial_order,
        });
        cx.notify();
    }

    pub(crate) fn update_pdf_page_reorder(&mut self, y: f32, cx: &mut Context<Self>) {
        let Some(mut drag) = self.pdf_page_reorder.clone() else {
            return;
        };
        let dy = y - drag.origin_y;
        if !drag.active {
            if dy.abs() < 6.0 {
                return;
            }
            drag.active = true;
        }
        drag.offset_y = dy;

        let dragged_h = self.pdf_thumb_height_of(&drag.path, drag.src_page) + PDF_THUMB_GAP;
        let mut swapped = false;
        let mut slide_deltas: Vec<(usize, f32)> = Vec::new();

        if let Some(doc) = self.pdf_docs.get_mut(&drag.path) {
            if let Some(mut idx) = doc.page_order.iter().position(|&p| p == drag.src_page) {
                while idx + 1 < doc.page_order.len() {
                    let neighbor_src = doc.page_order[idx + 1];
                    let (nw, nh) = doc
                        .page_sizes
                        .get(neighbor_src)
                        .copied()
                        .unwrap_or((612.0, 792.0));
                    let neighbor_h = pdf_thumb_card_dims(nw, nh).2 + PDF_THUMB_GAP;
                    if drag.offset_y <= neighbor_h * 0.5 {
                        break;
                    }
                    doc.page_order.swap(idx, idx + 1);
                    if doc.active_page == idx {
                        doc.active_page = idx + 1;
                    } else if doc.active_page == idx + 1 {
                        doc.active_page = idx;
                    }
                    slide_deltas.push((neighbor_src, dragged_h));
                    drag.origin_y += neighbor_h;
                    drag.offset_y -= neighbor_h;
                    idx += 1;
                    swapped = true;
                }
                while idx > 0 {
                    let neighbor_src = doc.page_order[idx - 1];
                    let (nw, nh) = doc
                        .page_sizes
                        .get(neighbor_src)
                        .copied()
                        .unwrap_or((612.0, 792.0));
                    let neighbor_h = pdf_thumb_card_dims(nw, nh).2 + PDF_THUMB_GAP;
                    if drag.offset_y >= -neighbor_h * 0.5 {
                        break;
                    }
                    doc.page_order.swap(idx, idx - 1);
                    if doc.active_page == idx {
                        doc.active_page = idx - 1;
                    } else if doc.active_page == idx - 1 {
                        doc.active_page = idx;
                    }
                    slide_deltas.push((neighbor_src, -dragged_h));
                    drag.origin_y -= neighbor_h;
                    drag.offset_y += neighbor_h;
                    idx -= 1;
                    swapped = true;
                }
            }
        }

        for (neighbor_src, delta) in slide_deltas {
            *self.pdf_thumb_slide_offsets.entry(neighbor_src).or_insert(0.0) += delta;
        }
        self.pdf_page_reorder = Some(drag);
        if swapped {
            self.pdf_selection = None;
            self.animate_pdf_thumb_slides(cx);
        }
        cx.notify();
    }

    pub(crate) fn end_pdf_page_reorder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.pdf_page_reorder.take() else {
            return;
        };
        if !drag.active {
            // Simple click without dragging: jump directly to that page.
            if let Some(slot) = self
                .pdf_docs
                .get(&drag.path)
                .and_then(|d| d.page_order.iter().position(|&p| p == drag.src_page))
            {
                self.jump_to_pdf_page(slot, window, cx);
            }
            return;
        }
        if drag.offset_y.abs() > 0.5 {
            *self.pdf_thumb_slide_offsets.entry(drag.src_page).or_insert(0.0) += drag.offset_y;
            self.animate_pdf_thumb_slides(cx);
        }
        let changed = self
            .pdf_docs
            .get(&drag.path)
            .is_some_and(|d| d.page_order != drag.initial_order);
        if changed {
            if let Some(doc) = self.pdf_docs.get_mut(&drag.path) {
                doc.order_undo.push(drag.initial_order);
                doc.order_redo.clear();
            }
            self.sync_pdf_dirty(&drag.path);
        }
        cx.notify();
    }

    fn animate_pdf_thumb_slides(&mut self, cx: &mut Context<Self>) {
        if self.pdf_thumb_slide_animating {
            return;
        }
        self.pdf_thumb_slide_animating = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(12))
                    .await;
                let mut done = false;
                let alive = this
                    .update(cx, |root, cx| {
                        root.pdf_thumb_slide_offsets.retain(|_, v| {
                            *v *= 0.70;
                            v.abs() > 0.4
                        });
                        if root.pdf_thumb_slide_offsets.is_empty() {
                            root.pdf_thumb_slide_animating = false;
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

    /// Fast initial PDF load (~20ms): parses metadata, page dimensions, and
    /// positioned text spans without eagerly rasterizing all pages into RAM.
    pub(super) fn start_pdf_load(&mut self, path: &str, cx: &mut Context<Self>) {
        if self.pdf_loading.contains(path) || self.pdf_docs.contains_key(path) {
            return;
        }
        let key = path.to_string();
        self.pdf_loading.insert(key.clone());
        cx.spawn(async move |this, cx| {
            let load_key = key.clone();
            let summary = cx
                .background_executor()
                .spawn(async move { load_pdf_summary(&load_key) })
                .await;
            let _ = this.update(cx, |root, cx| {
                root.pdf_loading.remove(&key);
                if let Some(summary) = summary {
                    let page_count = summary.page_sizes.len();
                    let identity: Vec<usize> = (0..page_count).collect();
                    let restored_order = if root.store.get(&format!("dirty:{}", key)).as_deref()
                        == Some("1")
                    {
                        root.store
                            .get(&format!("pdf_order:{}", key))
                            .and_then(|raw| parse_persisted_pdf_order(&raw, page_count))
                    } else {
                        None
                    };
                    let page_order = restored_order.unwrap_or_else(|| identity.clone());
                    let is_dirty = page_order != identity;
                    root.pdf_docs.insert(
                        key.clone(),
                        PdfDocState {
                            meta: summary.meta,
                            bytes: summary.bytes,
                            page_sizes: summary.page_sizes,
                            pages: std::collections::HashMap::new(),
                            pending_pages: std::collections::HashSet::new(),
                            thumbnails: vec![None; page_count],
                            thumbs_loading: false,
                            page_texts: summary.page_texts,
                            scroll_offset: 0.0,
                            thumb_scroll_offset: 0.0,
                            active_page: 0,
                            evicted_images: Vec::new(),
                            page_order,
                            saved_page_order: identity,
                            order_undo: Vec::new(),
                            order_redo: Vec::new(),
                            rendered_palette: root
                                .pdf_color_preset
                                .palette(crate::theme::mode(cx)),
                        },
                    );
                    if is_dirty {
                        for tab in &root.tabs {
                            if tab.path.as_deref() == Some(key.as_str()) {
                                root.dirty_tabs.insert(tab.id);
                            }
                        }
                    }
                } else {
                    root.pdf_load_errors.insert(key.clone());
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Evict cached GPU textures across all loaded PDFs when the color preset
    /// or light/dark theme changes.
    pub(super) fn invalidate_all_pdf_palettes(&mut self, cx: &App) {
        let desired = self.pdf_color_preset.palette(crate::theme::mode(cx));
        for doc in self.pdf_docs.values_mut() {
            if doc.rendered_palette != desired {
                for (_, page) in doc.pages.drain() {
                    doc.evicted_images.push(page.image);
                }
                for thumb in &mut doc.thumbnails {
                    if let Some(t) = thumb.take() {
                        doc.evicted_images.push(t.image);
                    }
                }
                doc.pending_pages.clear();
                doc.thumbs_loading = false;
                doc.rendered_palette = desired;
            }
        }
    }

    fn sync_pdf_palette(&mut self, path: &str, cx: &App) {
        let desired = self.pdf_color_preset.palette(crate::theme::mode(cx));
        if let Some(doc) = self.pdf_docs.get_mut(path) {
            if doc.rendered_palette != desired {
                for (_, page) in doc.pages.drain() {
                    doc.evicted_images.push(page.image);
                }
                for thumb in &mut doc.thumbnails {
                    if let Some(t) = thumb.take() {
                        doc.evicted_images.push(t.image);
                    }
                }
                doc.pending_pages.clear();
                doc.thumbs_loading = false;
                doc.rendered_palette = desired;
            }
        }
    }

    /// Virtualized page cache manager: keeps only a bounded window of full-res
    /// pages around `[vis_start..vis_end)` in memory, evicting off-screen pages
    /// and rasterizing missing visible/buffer pages on demand.
    fn ensure_pdf_window_rendered(
        &mut self,
        path: &str,
        vis_start: usize,
        vis_end: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(doc) = self.pdf_docs.get_mut(path) else {
            return;
        };
        let total = doc.page_order.len();
        if total == 0 {
            return;
        }
        let keep_start = vis_start.saturating_sub(2);
        let keep_end = (vis_end + 2).min(total);
        let keep_src: std::collections::HashSet<usize> = doc.page_order[keep_start..keep_end]
            .iter()
            .copied()
            .collect();

        // Evict full-res pages outside the active window to keep RAM/VRAM bounded.
        let to_evict: Vec<usize> = doc
            .pages
            .keys()
            .copied()
            .filter(|src_idx| !keep_src.contains(src_idx))
            .collect();
        for src_idx in to_evict {
            if let Some(removed) = doc.pages.remove(&src_idx) {
                doc.evicted_images.push(removed.image);
            }
        }

        // Queue visible pages first, then buffer pages (mapped to source page indices).
        let mut needed: Vec<usize> = Vec::new();
        for slot in vis_start..vis_end.min(total) {
            let src_idx = doc.page_order[slot];
            if !doc.pages.contains_key(&src_idx) && doc.pending_pages.insert(src_idx) {
                needed.push(src_idx);
            }
        }
        for slot in keep_start..keep_end {
            if slot < vis_start || slot >= vis_end {
                let src_idx = doc.page_order[slot];
                if !doc.pages.contains_key(&src_idx) && doc.pending_pages.insert(src_idx) {
                    needed.push(src_idx);
                }
            }
        }
        if needed.is_empty() {
            return;
        }

        let bytes = doc.bytes.clone();
        let palette = doc.rendered_palette;
        let key = path.to_string();
        cx.spawn(async move |this, cx| {
            // Parse the PDF once for the whole batch and reuse a single RenderCache
            // instead of re-parsing the entire file on every page.
            let results: Vec<(usize, Option<_>)> = cx
                .background_executor()
                .spawn(async move {
                    let Ok(pdf) = hayro::hayro_syntax::Pdf::new(bytes) else {
                        return needed.into_iter().map(|i| (i, None)).collect();
                    };
                    let cache = hayro::RenderCache::new();
                    needed
                        .into_iter()
                        .map(|page_idx| (page_idx, render_pdf_page(&pdf, &cache, page_idx, palette)))
                        .collect()
                })
                .await;
            let _ = this.update(cx, |root, cx| {
                if let Some(doc) = root.pdf_docs.get_mut(&key) {
                    let still_matches = doc.rendered_palette == palette;
                    for (page_idx, rendered) in results {
                        doc.pending_pages.remove(&page_idx);
                        if still_matches {
                            if let Some(page_img) = rendered {
                                doc.pages.insert(page_idx, page_img);
                            }
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Lazily stream lightweight (`<= 240px`) sidebar thumbnails in small batches
    /// (parsing `hayro::Pdf` once per batch instead of once per page).
    fn ensure_pdf_thumbnails_loading(&mut self, path: &str, cx: &mut Context<Self>) {
        let Some(doc) = self.pdf_docs.get_mut(path) else {
            return;
        };
        if doc.thumbs_loading || doc.thumbnails.iter().all(|t| t.is_some()) {
            return;
        }
        doc.thumbs_loading = true;
        let bytes = doc.bytes.clone();
        let palette = doc.rendered_palette;
        let missing_pages: Vec<usize> = doc
            .page_order
            .iter()
            .copied()
            .filter(|&idx| doc.thumbnails.get(idx).is_some_and(|t| t.is_none()))
            .collect();
        let key = path.to_string();
        cx.spawn(async move |this, cx| {
            for chunk in missing_pages.chunks(6) {
                let keep_going = this
                    .update(cx, |root, _| {
                        let open = root
                            .tabs
                            .iter()
                            .any(|t| t.path.as_deref() == Some(key.as_str()));
                        let same_palette = root
                            .pdf_docs
                            .get(&key)
                            .is_some_and(|d| d.rendered_palette == palette);
                        open && same_palette
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
                let b_clone = bytes.clone();
                let batch_indices: Vec<usize> = chunk.to_vec();
                let rendered_batch: Vec<(usize, Option<_>)> = cx
                    .background_executor()
                    .spawn(async move {
                        let Ok(pdf) = hayro::hayro_syntax::Pdf::new(b_clone) else {
                            return Vec::new();
                        };
                        let cache = hayro::RenderCache::new();
                        batch_indices
                            .into_iter()
                            .map(|idx| (idx, render_pdf_thumbnail(&pdf, &cache, idx, palette)))
                            .collect()
                    })
                    .await;
                let ok = this
                    .update(cx, |root, cx| {
                        if let Some(doc) = root.pdf_docs.get_mut(&key) {
                            if doc.rendered_palette == palette {
                                for (page_idx, thumb) in rendered_batch {
                                    if let Some(t_img) = thumb {
                                        if page_idx < doc.thumbnails.len() {
                                            doc.thumbnails[page_idx] = Some(t_img);
                                        }
                                    }
                                }
                            }
                        }
                        cx.notify();
                    })
                    .is_ok();
                if !ok {
                    break;
                }
            }
            let _ = this.update(cx, |root, _| {
                if let Some(doc) = root.pdf_docs.get_mut(&key) {
                    if doc.rendered_palette == palette {
                        doc.thumbs_loading = false;
                    }
                }
            });
        })
        .detach();
    }

    pub(super) fn render_pdf_preview(
        &mut self,
        path: &str,
        root: WeakEntity<RootView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *crate::theme::active(cx);
        let (left_occ, right_occ) = self.dock_occupancy();
        if !self.pdf_loading.contains(path)
            && !self.pdf_docs.contains_key(path)
            && !self.pdf_load_errors.contains(path)
        {
            self.start_pdf_load(path, cx);
        }
        if !self.pdf_docs.contains_key(path) {
            return div()
                .id("pdf-preview")
                .w_full()
                .flex_1()
                .min_h(px(0.))
                .pl(px(left_occ))
                .pr(px(right_occ))
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(t.bg_canvas))
                .child(div().text_sm().text_color(rgba(t.text_secondary)).child(
                    if self.pdf_load_errors.contains(path) {
                        "Unable to preview this PDF"
                    } else {
                        "Loading PDF…"
                    },
                ))
                .into_any_element();
        }

        // Sync PDF color palette (invalidating cached GPU textures if preset or theme changed).
        self.sync_pdf_palette(path, cx);

        // Release GPU textures for any pages evicted during virtualization or palette changes.
        if let Some(doc) = self.pdf_docs.get_mut(path) {
            for img in doc.evicted_images.drain(..) {
                let _ = window.drop_image(img);
            }
        }

        let view_w = window.viewport_size().width.as_f32().max(1.0);
        let view_h = Self::viewport_h(window).max(1.0);
        let content_w = (view_w - left_occ - right_occ).max(200.0);
        let avail_w = (content_w - 64.0).clamp(200.0, 920.0);

        // Compute page vertical layout, clamp scroll offset, find visible window & active page.
        let (layout, total_h, scroll_offset, vis_start, vis_end) = {
            let doc = self.pdf_docs.get_mut(path).unwrap();
            let ordered = ordered_pdf_sizes(doc);
            let (layout, total_h) = pdf_page_layout(&ordered, avail_w);
            let max_scroll = (total_h - view_h).max(0.0);
            doc.scroll_offset = doc.scroll_offset.clamp(0.0, max_scroll);
            let offset = doc.scroll_offset;
            let view_top = offset;
            let view_bot = offset + view_h;
            let view_mid = offset + view_h * 0.45;

            let mut vis_start = layout.len();
            let mut vis_end = 0usize;
            let mut best_page = doc.active_page.min(layout.len().saturating_sub(1));
            let mut best_dist = f32::MAX;
            for (i, &(y_top, _, disp_h)) in layout.iter().enumerate() {
                let y_bot = y_top + disp_h;
                if y_bot >= view_top - 40.0 && y_top <= view_bot + 40.0 {
                    vis_start = vis_start.min(i);
                    vis_end = vis_end.max(i + 1);
                }
                let page_mid = y_top + disp_h * 0.5;
                let dist = (page_mid - view_mid).abs();
                if dist < best_dist {
                    best_dist = dist;
                    best_page = i;
                }
            }
            if vis_start >= vis_end && !layout.is_empty() {
                vis_start = best_page;
                vis_end = (best_page + 1).min(layout.len());
            }
            doc.active_page = best_page;
            (layout, total_h, offset, vis_start, vis_end)
        };

        // Trigger on-demand rendering only for visible + buffer pages, evicting off-screen pages.
        self.ensure_pdf_window_rendered(path, vis_start, vis_end, cx);
        if self.panel_visible(super::panels::PanelKind::PdfPages) {
            self.ensure_pdf_thumbnails_loading(path, cx);
        }

        let doc = self.pdf_docs.get(path).unwrap();
        let page_bg_rgba = doc
            .rendered_palette
            .map(|p| p.bg_rgba())
            .unwrap_or(0xffffffff);
        let active_sel = self
            .pdf_selection
            .as_ref()
            .filter(|s| s.path == path)
            .cloned();
        let path_owned = path.to_string();
        let path_wheel = path_owned.clone();
        let bounds_map = self.pdf_page_bounds.clone();
        let max_scroll = (total_h - view_h).max(0.0);

        // Mount ONLY the visible pages (virtualized), positioned at exact `(y_top - scroll_offset)`.
        let mut visible_children: Vec<AnyElement> = Vec::with_capacity(vis_end.saturating_sub(vis_start));
        for index in vis_start..vis_end {
            let (y_top, disp_w, disp_h) = layout[index];
            let src_idx = doc.page_order.get(index).copied().unwrap_or(index);
            let rendered = doc.pages.get(&src_idx);
            let spans = doc.page_texts.get(src_idx);

            let mut sel_rects: Vec<AnyElement> = Vec::new();
            if let (Some(sel), Some(page_spans)) = (&active_sel, spans) {
                if sel.page == index {
                    for span in page_spans {
                        if let Some((hx0, hx1, _)) =
                            pdf_span_selection_slice(span, sel.anchor, sel.head)
                        {
                            sel_rects.push(
                                div()
                                    .absolute()
                                    .left(px(hx0 * disp_w))
                                    .top(px(span.y0 * disp_h))
                                    .w(px(((hx1 - hx0) * disp_w).max(2.0)))
                                    .h(px(((span.y1 - span.y0) * disp_h).max(10.0)))
                                    .rounded(px(2.))
                                    .bg(rgba(t.selection))
                                    .into_any_element(),
                            );
                        }
                    }
                }
            }
            // Highlight Ctrl+F search matches on this visible PDF page.
            if self.search_open && !self.search_pdf_matches.is_empty() {
                for (mi, m) in self.search_pdf_matches.iter().enumerate() {
                    if m.display_page == index {
                        let is_cur = mi == self.search_current;
                        let bg = if is_cur {
                            crate::theme::with_alpha(t.accent, 0.45)
                        } else {
                            crate::theme::with_alpha(t.warning, 0.30)
                        };
                        sel_rects.push(
                            div()
                                .absolute()
                                .left(px(m.x0 * disp_w))
                                .top(px(m.y0 * disp_h))
                                .w(px(((m.x1 - m.x0) * disp_w).max(4.0)))
                                .h(px(((m.y1 - m.y0) * disp_h).max(10.0)))
                                .rounded(px(2.))
                                .bg(rgba(bg))
                                .into_any_element(),
                        );
                    }
                }
            }

            let bounds_ref = bounds_map.clone();
            let bounds_down = bounds_map.clone();
            let bounds_move = bounds_map.clone();
            let root_down = root.clone();
            let root_move = root.clone();
            let path_down = path_owned.clone();
            let left_x = left_occ + ((content_w - disp_w) * 0.5).max(16.0);

            visible_children.push(
                div()
                    .id(format!("pdf-page-{index}"))
                    .absolute()
                    .left(px(left_x))
                    .top(px(y_top - scroll_offset))
                    .w(px(disp_w))
                    .h(px(disp_h))
                    .rounded(px(4.))
                    .overflow_hidden()
                    .border_1()
                    .border_color(rgba(t.border_color))
                    .bg(rgba(page_bg_rgba))
                    .cursor(CursorStyle::IBeam)
                    .child(
                        canvas(
                            |_, _, _| {},
                            move |bounds, _, _, _| {
                                bounds_ref.borrow_mut().insert(
                                    index,
                                    (
                                        bounds.origin.x.as_f32(),
                                        bounds.origin.y.as_f32(),
                                        bounds.size.width.as_f32().max(1.0),
                                        bounds.size.height.as_f32().max(1.0),
                                    ),
                                );
                            },
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .when_some(rendered, |d, page| {
                        d.child(
                            img(ImageSource::Render(page.image.clone()))
                                .size_full()
                                .rounded(px(3.))
                                .object_fit(ObjectFit::Fill),
                        )
                    })
                    .when(rendered.is_none(), |d| {
                        d.flex().items_center().justify_center().child(
                            div()
                                .text_xs()
                                .text_color(rgba(t.text_faint))
                                .child(format!("Rendering page {}…", index + 1)),
                        )
                    })
                    .children(sel_rects)
                    .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, window, cx| {
                        let pt = bounds_down.borrow().get(&index).copied();
                        let _ = root_down.update(cx, |root, cx| {
                            window.focus(&root.focus, cx);
                            if let Some((bx, by, bw, bh)) = pt {
                                let nx = ((ev.position.x.as_f32() - bx) / bw).clamp(0.0, 1.0);
                                let ny = ((ev.position.y.as_f32() - by) / bh).clamp(0.0, 1.0);
                                root.pdf_selection = Some(PdfSelection {
                                    path: path_down.clone(),
                                    page: index,
                                    anchor: (nx, ny),
                                    head: (nx, ny),
                                    dragging: true,
                                });
                                cx.notify();
                            }
                        });
                        cx.stop_propagation();
                    })
                    .on_mouse_move(move |ev: &MouseMoveEvent, _, cx| {
                        let pt = bounds_move.borrow().get(&index).copied();
                        let _ = root_move.update(cx, |root, cx| {
                            if let Some(sel) = &mut root.pdf_selection {
                                if sel.dragging && sel.page == index {
                                    if let Some((bx, by, bw, bh)) = pt {
                                        sel.head = (
                                            ((ev.position.x.as_f32() - bx) / bw).clamp(0.0, 1.0),
                                            ((ev.position.y.as_f32() - by) / bh).clamp(0.0, 1.0),
                                        );
                                        cx.notify();
                                    }
                                }
                            }
                        });
                    })
                    .into_any_element(),
            );
        }

        let root_wheel = root.clone();
        div()
            .id("pdf-preview")
            .relative()
            .w_full()
            .flex_1()
            .min_h(px(0.))
            .overflow_hidden()
            .bg(rgba(t.bg_canvas))
            .on_scroll_wheel(move |ev: &ScrollWheelEvent, _, cx| {
                let dy = match ev.delta {
                    gpui::ScrollDelta::Pixels(p) => p.y.as_f32(),
                    gpui::ScrollDelta::Lines(p) => p.y * 48.0,
                };
                if dy.abs() > 0.01 {
                    let _ = root_wheel.update(cx, |root, cx| {
                        if let Some(doc) = root.pdf_docs.get_mut(&path_wheel) {
                            let next = (doc.scroll_offset - dy).clamp(0.0, max_scroll);
                            if (next - doc.scroll_offset).abs() > 0.01 {
                                doc.scroll_offset = next;
                                cx.notify();
                            }
                        }
                    });
                }
                cx.stop_propagation();
            })
            .children(visible_children)
            .into_any_element()
    }

    pub(super) fn start_image_load(&mut self, path: &str, cx: &mut Context<Self>) {
        if self.image_loading.contains(path) || self.image_assets.contains_key(path) {
            return;
        }

        let key = path.to_string();
        self.image_loading.insert(key.clone());
        cx.spawn(async move |this, cx| {
            let load_key = key.clone();
            let loaded = cx
                .background_executor()
                .spawn(async move { load_image_asset(&load_key) })
                .await;
            let _ = this.update(cx, |root, cx| {
                root.image_loading.remove(&key);
                if let Some(loaded) = loaded {
                    root.image_assets
                        .insert(key.clone(), (loaded.image, loaded.width, loaded.height));
                    root.prune_image_cache(&key);
                } else {
                    root.image_load_errors.insert(key.clone());
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn prune_image_cache(&mut self, keep: &str) {
        const IMAGE_CACHE_BUDGET: usize = 256 * 1024 * 1024;
        let total_bytes: usize = self
            .image_assets
            .values()
            .map(|(image, _, _)| image.bytes.len())
            .sum();
        if total_bytes <= IMAGE_CACHE_BUDGET {
            return;
        }

        let current = self.image_assets.remove(keep);
        self.image_assets.clear();
        if let Some(current) = current {
            self.image_assets.insert(keep.to_string(), current);
        }
    }

    pub(super) fn render_image_preview(
        &mut self,
        path: &str,
        root: WeakEntity<RootView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = *crate::theme::active(cx);
        let image = self.image_assets.get(path).cloned();

        let Some((image, image_w, image_h)) = image else {
            if !self.image_loading.contains(path) && !self.image_load_errors.contains(path) {
                self.start_image_load(path, cx);
            }
            return div()
                .id("image-preview")
                .w_full()
                .flex_1()
                .min_h(px(0.))
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(t.bg_canvas))
                .child(
                    div()
                        .text_sm()
                        .text_color(rgba(t.text_secondary))
                        .child(if self.image_load_errors.contains(path) {
                            "Unable to preview this image"
                        } else {
                            "Loading image…"
                        }),
                )
                .into_any_element();
        };

        let viewport = window.viewport_size();
        let (left_occ, right_occ) = self.dock_occupancy();
        let view_w = (viewport.width.as_f32() - left_occ - right_occ).max(1.0);
        let view_h = Self::viewport_h(window).max(1.0);
        let image_w = image_w as f32;
        let image_h = image_h as f32;
        const CANVAS_MARGIN: f32 = 16.0;
        let fit_w = (view_w - CANVAS_MARGIN * 2.0).max(1.0);
        let fit_h = (view_h - CANVAS_MARGIN * 2.0).max(1.0);
        let fit = (fit_w / image_w).min(fit_h / image_h);
        let draw_w = image_w * fit * self.image_zoom;
        let draw_h = image_h * fit * self.image_zoom;
        let max_pan_x = if self.image_zoom <= 1.0 {
            0.0
        } else {
            (draw_w - view_w).abs() / 2.0
        };
        let max_pan_y = if self.image_zoom <= 1.0 {
            0.0
        } else {
            (draw_h - view_h).abs() / 2.0
        };
        let left = left_occ + (view_w - draw_w) / 2.0 + self.image_pan.0;
        let top = (view_h - draw_h) / 2.0 + self.image_pan.1;

        let scale_x = if image_w > 0.0 { draw_w / image_w } else { 1.0 };
        let scale_y = if image_h > 0.0 { draw_h / image_h } else { 1.0 };

        self.image_fit = fit;
        let pen_width = (self.ink_pen_size / fit).max(0.5);
        let hl_width = (self.ink_highlighter_size / fit).max(1.0);
        let eraser_radius = ink::ERASER_SCREEN_RADIUS / scale_x;

        let ink_origin: Rc<Cell<(f32, f32)>> = Rc::new(Cell::new((left, top)));

        let mut preview = div()
            .id("image-preview")
            .w_full()
            .flex_1()
            .min_h(px(0.))
            .relative()
            .overflow_hidden()
            .bg(rgba(t.bg_canvas))
            .on_mouse_down(MouseButton::Right, {
                let root = root.clone();
                move |event: &MouseDownEvent, _, cx| {
                    let _ = root.update(cx, |root, cx| {
                        let x = event.position.x.as_f32();
                        let y = event.position.y.as_f32();
                        root.image_context_menu = None;
                        root.image_right_down_pos = Some((x, y));
                        root.image_zoom_target = root.image_zoom;
                        root.image_pan_target = root.image_pan;
                        root.image_drag = Some((
                            MouseButton::Right,
                            x,
                            y,
                            root.image_pan.0,
                            root.image_pan.1,
                        ));
                        cx.notify();
                    });
                    cx.stop_propagation();
                }
            })
            .on_mouse_down(MouseButton::Middle, {
                let root = root.clone();
                move |event: &MouseDownEvent, _, cx| {
                    let _ = root.update(cx, |root, _| {
                        root.image_zoom_target = root.image_zoom;
                        root.image_pan_target = root.image_pan;
                        root.image_drag = Some((
                            MouseButton::Middle,
                            event.position.x.as_f32(),
                            event.position.y.as_f32(),
                            root.image_pan.0,
                            root.image_pan.1,
                        ));
                    });
                    cx.stop_propagation();
                }
            })
            .on_mouse_move({
                let root = root.clone();
                move |event: &gpui::MouseMoveEvent, _, cx| {
                    let _ = root.update(cx, |root, cx| {
                        if let Some((_, start_x, start_y, pan_x, pan_y)) = root.image_drag {
                            root.image_pan = (
                                (pan_x + event.position.x.as_f32() - start_x)
                                    .clamp(-max_pan_x, max_pan_x),
                                (pan_y + event.position.y.as_f32() - start_y)
                                    .clamp(-max_pan_y, max_pan_y),
                            );
                            root.image_pan_target = root.image_pan;
                            cx.notify();
                        }
                    });
                }
            })
            .on_mouse_exit({
                let root = root.clone();
                move |_event: &MouseExitEvent, _, cx| {
                    let _ = root.update(cx, |root, _| root.image_drag = None);
                }
            })
            .on_mouse_up(MouseButton::Right, {
                let root = root.clone();
                let path_up = path.to_string();
                move |event: &MouseUpEvent, _, cx| {
                    let _ = root.update(cx, |root, cx| {
                        root.image_drag = None;
                        if let Some((dx0, dy0)) = root.image_right_down_pos.take() {
                            let x = event.position.x.as_f32();
                            let y = event.position.y.as_f32();
                            let dist2 = (x - dx0).powi(2) + (y - dy0).powi(2);
                            if dist2 <= 16.0 {
                                root.open_image_context_menu(path_up.clone(), x, y, cx);
                            }
                        }
                    });
                }
            })
            .on_mouse_up(MouseButton::Middle, {
                let root = root.clone();
                move |_, _, cx| {
                    let _ = root.update(cx, |root, _| root.image_drag = None);
                }
            })
            .on_scroll_wheel({
                let root = root.clone();
                move |event: &ScrollWheelEvent, _, cx| {
                    let delta = event.delta.pixel_delta(px(20.)).y.as_f32();
                    if delta == 0.0 {
                        return;
                    }
                    let _ = root.update(cx, |root, cx| {
                        let old_zoom = root.image_zoom;
                        let step = (delta.abs() * 0.005).clamp(0.08, 0.5);
                        let factor = if delta >= 0.0 {
                            1.0 + step
                        } else {
                            1.0 / (1.0 + step)
                        };
                        let new_zoom = (root.image_zoom_target * factor).clamp(1.0, 16.0);
                        let cursor_x = event.position.x.as_f32() - left_occ - view_w / 2.0;
                        let cursor_y = event.position.y.as_f32()
                            - TOP_BAR_HEIGHT
                            - TOOLBAR_HEIGHT
                            - view_h / 2.0;
                        root.image_zoom_target = new_zoom;
                        if new_zoom <= 1.0 {
                            root.image_pan_target = (0.0, 0.0);
                        } else if new_zoom != old_zoom {
                            let scale = new_zoom / root.image_zoom;
                            root.image_pan_target.0 =
                                cursor_x - (cursor_x - root.image_pan.0) * scale;
                            root.image_pan_target.1 =
                                cursor_y - (cursor_y - root.image_pan.1) * scale;
                        }
                        root.start_image_zoom_animation(cx);
                        cx.notify();
                    });
                }
            })
            .child(
                div()
                    .id("image-preview-content")
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(px(draw_w))
                    .h(px(draw_h))
                    .child(
                        img(ImageSource::from(image))
                            .size_full()
                            .object_fit(ObjectFit::Fill),
                    ),
            );

        let tool = self.image_toolbar_tool as u8;
        if matches!(
            tool,
            ink::TOOL_PEN | ink::TOOL_HIGHLIGHTER | ink::TOOL_ERASER
        ) {
            let root_down = root.clone();
            let path_down = path.to_string();
            let origin_down = ink_origin.clone();
            preview = preview.on_mouse_down(
                MouseButton::Left,
                move |ev: &MouseDownEvent, _w, cx| {
                    let (ox, oy) = origin_down.get();
                    let ix = (ev.position.x.as_f32() - ox) / scale_x;
                    let iy = (ev.position.y.as_f32() - oy) / scale_y;
                    let _ = root_down.update(cx, |root, cx| {
                        root.begin_ink_stroke(
                            &path_down,
                            ix,
                            iy,
                            pen_width,
                            hl_width,
                            eraser_radius,
                        );
                        root.set_ink_popup(None, cx);
                        cx.notify();
                    });
                    cx.stop_propagation();
                },
            );

            let root_move = root.clone();
            let origin_move = ink_origin.clone();
            preview = preview.on_mouse_move(move |ev: &gpui::MouseMoveEvent, _w, cx| {
                let (ox, oy) = origin_move.get();
                let ix = (ev.position.x.as_f32() - ox) / scale_x;
                let iy = (ev.position.y.as_f32() - oy) / scale_y;
                let _ = root_move.update(cx, |root, cx| {
                    if root.extend_ink_stroke(ix, iy, eraser_radius)
                        && root.image_last_ink_notify.elapsed() >= Duration::from_millis(8)
                    {
                        root.image_last_ink_notify = Instant::now();
                        cx.notify();
                    }
                });
            });

            let root_up = root.clone();
            preview = preview.on_mouse_up(MouseButton::Left, move |_ev, _w, cx| {
                let _ = root_up.update(cx, |root, cx| {
                    root.end_ink_stroke();
                    cx.notify();
                });
            });
        }

        let mut preview = preview.child(self.render_image_ink_layer(
            path,
            left,
            top,
            window.viewport_size().width.as_f32(),
            view_h,
            scale_x,
            scale_y,
            ink_origin.clone(),
            cx,
        ));

        if self.image_toolbar_tool == 5 {
            if let Some(crop_overlay) = self.render_image_crop_overlay(
                path,
                image_w,
                image_h,
                left,
                top,
                view_w,
                view_h,
                scale_x,
                scale_y,
                root,
                cx,
            ) {
                preview = preview.child(crop_overlay);
            }
        }

        preview.into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_image_ink_layer(
        &self,
        path: &str,
        left: f32,
        top: f32,
        view_w: f32,
        view_h: f32,
        scale_x: f32,
        scale_y: f32,
        origin: Rc<Cell<(f32, f32)>>,
        _cx: &mut Context<Self>,
    ) -> AnyElement {
        let committed: Rc<Vec<InkStroke>> =
            self.image_strokes.get(path).cloned().unwrap_or_default();
        let current_stroke = self.image_current_stroke.clone();
        let cache = self.image_ink_cache.clone();
        let revision = self.image_ink_revision;
        let cache_path = path.to_string();

        let origin_prepaint = origin.clone();
        let canvas = gpui::canvas(
            move |bounds: gpui::Bounds<gpui::Pixels>, _window, _app| {
                origin_prepaint.set((
                    bounds.origin.x.as_f32() + left,
                    bounds.origin.y.as_f32() + top,
                ));
            },
            move |bounds: gpui::Bounds<gpui::Pixels>, _unit, window, _app| {
                let ox = bounds.origin.x.as_f32();
                let oy = bounds.origin.y.as_f32();
                let vw = bounds.size.width.as_f32();
                let vh = bounds.size.height.as_f32();
                let ix0 = ox + left;
                let iy0 = oy + top;

                let key = (
                    revision,
                    scale_x.to_bits(),
                    scale_y.to_bits(),
                    ix0.to_bits(),
                    iy0.to_bits(),
                    vw.to_bits(),
                    vh.to_bits(),
                );
                let cached = cache
                    .borrow()
                    .as_ref()
                    .filter(|c| c.path == cache_path && c.key == key)
                    .map(|c| (c.pen.clone(), c.highlighter.clone()));
                let (pen_paths, hl_paths) = if let Some(paths) = cached {
                    paths
                } else {
                    *cache.borrow_mut() = None;
                    let (pen_groups, hl_groups) =
                        build_ink_groups(&committed, ix0, iy0, ox, oy, vw, vh, scale_x, scale_y);
                    let pen = fill_ink_groups(pen_groups);
                    let highlighter = fill_ink_groups(hl_groups);
                    let vertices = pen
                        .iter()
                        .chain(highlighter.iter())
                        .map(|(_, path)| path.vertices.len())
                        .sum::<usize>();
                    if vertices <= MAX_CACHED_INK_VERTICES {
                        *cache.borrow_mut() = Some(InkRenderCache {
                            path: cache_path.clone(),
                            key,
                            pen: pen.clone(),
                            highlighter: highlighter.clone(),
                        });
                    }
                    (pen, highlighter)
                };

                for (color, path) in pen_paths {
                    window.paint_path(path, rgba((color << 8) | 0xff));
                }
                for (color, path) in hl_paths {
                    window.paint_path(path, rgba((color << 8) | 0x78));
                }
                if let Some(current) = &current_stroke {
                    let (pen_groups, hl_groups) = build_ink_groups(
                        std::slice::from_ref(current),
                        ix0,
                        iy0,
                        ox,
                        oy,
                        vw,
                        vh,
                        scale_x,
                        scale_y,
                    );
                    for (color, group) in pen_groups {
                        if let Some(p) = ink::fill(&group) {
                            window.paint_path(p, rgba((color << 8) | 0xff));
                        }
                    }
                    for (color, group) in hl_groups {
                        if let Some(p) = ink::fill(&group) {
                            window.paint_path(p, rgba((color << 8) | 0x78));
                        }
                    }
                }
            },
        )
        .absolute()
        .left(px(0.))
        .top(px(0.))
        .w(px(view_w))
        .h(px(view_h));

        canvas.into_any_element()
    }

    /// Copy the image (with any unbaked annotations auto-baked in) to the
    /// system clipboard.
    pub(super) fn copy_image_to_clipboard(&mut self, path: String, cx: &mut Context<Self>) {
        self.image_context_menu = None;
        let strokes: Vec<InkStroke> = self
            .image_strokes
            .get(&path)
            .map(|s| (**s).clone())
            .unwrap_or_default();
        self.set_status_message("Copying image…");
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { copy_image_to_system_clipboard(&path, &strokes) })
                .await;
            let _ = this.update(cx, |root, cx| {
                match result {
                    Ok(Some(image)) => {
                        cx.write_to_clipboard(ClipboardItem::new_image(&image));
                        root.set_status_message("Copied image to clipboard");
                    }
                    Ok(None) => {
                        root.set_status_message("Copied image to clipboard");
                    }
                    Err(err) => {
                        root.set_status_message(err);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Open a Save As dialog and write a copy of the image (with any unbaked
    /// annotations auto-baked in) to the chosen path without modifying the
    /// original file.
    pub(super) fn save_image_copy_as_dialog(&mut self, path: String, cx: &mut Context<Self>) {
        self.image_context_menu = None;
        let strokes: Vec<InkStroke> = self
            .image_strokes
            .get(&path)
            .map(|s| (**s).clone())
            .unwrap_or_default();
        let src_path = std::path::PathBuf::from(&path);
        let stem = src_path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "image".to_string());
        let ext = src_path
            .extension()
            .map(|e| e.to_string_lossy().into_owned())
            .unwrap_or_else(|| "png".to_string());
        let suggested = format!("{stem}-copy.{ext}");
        let start_dir = src_path.parent().map(|p| p.to_path_buf());
        let ext_lower = ext.to_ascii_lowercase();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let dest = cx
                .background_executor()
                .spawn(async move {
                    let mut dialog = rfd::FileDialog::new().set_file_name(&suggested);
                    if let Some(dir) = start_dir {
                        dialog = dialog.set_directory(dir);
                    }
                    // Put the source image's format first so it is the default
                    // filter, followed by other common image formats.
                    let formats: &[(&str, &[&str])] = &[
                        ("PNG Image", &["png"]),
                        ("JPEG Image", &["jpg", "jpeg"]),
                        ("WebP Image", &["webp"]),
                        ("BMP Image", &["bmp"]),
                        ("TIFF Image", &["tif", "tiff"]),
                        ("GIF Image", &["gif"]),
                    ];
                    if let Some(&(name, exts)) = formats
                        .iter()
                        .find(|(_, exts)| exts.iter().any(|e| *e == ext_lower))
                    {
                        dialog = dialog.add_filter(name, exts);
                    }
                    for &(name, exts) in formats {
                        if !exts.iter().any(|e| *e == ext_lower) {
                            dialog = dialog.add_filter(name, exts);
                        }
                    }
                    dialog.save_file()
                })
                .await;
            let Some(dest) = dest else {
                return;
            };
            let _ = this.update(cx, |root, cx| {
                root.set_status_message("Saving copy…");
                cx.notify();
            });
            let result = cx
                .background_executor()
                .spawn(async move { save_image_copy_as(&path, &dest, &strokes) })
                .await;
            let _ = this.update(cx, |root, cx| {
                match result {
                    Ok(()) => root.set_status_message("Saved image copy"),
                    Err(err) => root.set_status_message(err),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Open the image right-click context menu at `(x, y)` with a smooth
    /// ease-out pop-in animation.
    pub(super) fn open_image_context_menu(
        &mut self,
        path: String,
        x: f32,
        y: f32,
        cx: &mut Context<Self>,
    ) {
        self.image_context_menu = Some((path, x, y));
        self.image_context_menu_progress = 0.0;
        self.set_ink_popup(None, cx);
        cx.notify();
        let start = Instant::now();
        const DURATION_MS: f32 = 120.0;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(8))
                    .await;
                let t = (start.elapsed().as_secs_f32() * 1000.0 / DURATION_MS).clamp(0.0, 1.0);
                // Ease-out cubic pop-in.
                let eased = 1.0 - (1.0 - t).powi(3);
                let mut done = t >= 1.0;
                let alive = this
                    .update(cx, |root, cx| {
                        if root.image_context_menu.is_none() {
                            done = true;
                            return;
                        }
                        root.image_context_menu_progress = eased;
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

    /// Dropdown-styled right-click context menu for images (`Copy Image` and
    /// `Save Copy As...`), positioned at the cursor.
    pub(super) fn render_image_context_menu(
        &self,
        root: WeakEntity<RootView>,
        window: &mut Window,
        cx: &App,
    ) -> Option<AnyElement> {
        let (path, raw_x, raw_y) = self.image_context_menu.as_ref()?;
        let t = *crate::theme::active(cx);
        let progress = self.image_context_menu_progress.clamp(0.0, 1.0);

        const MENU_W: f32 = 176.0;
        const MENU_H: f32 = 62.0;
        let vp = window.viewport_size();
        let max_x = (vp.width.as_f32() - MENU_W - 8.0).max(8.0);
        let max_y = (vp.height.as_f32() - MENU_H - 8.0).max(8.0);
        let x = raw_x.clamp(8.0, max_x);
        let y = raw_y.clamp(8.0, max_y) + (1.0 - progress) * 4.0;

        let root_bg_left = root.clone();
        let root_bg_right = root.clone();
        let root_copy = root.clone();
        let root_save = root.clone();
        let path_copy = path.clone();
        let path_save = path.clone();

        let item = |id: &'static str,
                    icon: &'static [u8],
                    label: &'static str,
                    on_click: Box<dyn Fn(&mut Window, &mut App)>| {
            div()
                .id(id)
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.))
                .h(px(26.))
                .px(px(8.))
                .rounded(px(8.))
                .text_sm()
                .font_weight(FontWeight(450.0))
                .text_color(rgba(t.text_primary))
                .cursor_pointer()
                .hover(|s| s.bg(rgba(t.bg_hover)))
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    on_click(window, cx);
                    cx.stop_propagation();
                })
                .child(
                    svg()
                        .data(icon)
                        .w(px(15.))
                        .h(px(15.))
                        .flex_shrink_0()
                        .text_color(rgba(t.text_primary)),
                )
                .child(label)
        };

        let panel = div()
            .occlude()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(MENU_W))
            .flex()
            .flex_col()
            .px(px(4.))
            .py(px(4.))
            .gap(px(2.))
            .bg(rgba(t.bg_canvas))
            .border_1()
            .border_color(rgba(t.border_color))
            .rounded(px(12.))
            .shadow(vec![t.shadow_lg()])
            .opacity(progress)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(item(
                "image-ctx-copy",
                ICON_COPY_IMAGE,
                "Copy Image",
                Box::new(move |_, cx| {
                    let _ = root_copy.update(cx, |root, cx| {
                        root.copy_image_to_clipboard(path_copy.clone(), cx);
                    });
                }),
            ))
            .child(item(
                "image-ctx-save-copy",
                ICON_SAVE_COPY,
                "Save Copy As...",
                Box::new(move |_, cx| {
                    let _ = root_save.update(cx, |root, cx| {
                        root.save_image_copy_as_dialog(path_save.clone(), cx);
                    });
                }),
            ));

        Some(
            div()
                .absolute()
                .top(px(0.))
                .bottom(px(0.))
                .left(px(0.))
                .right(px(0.))
                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    let _ = root_bg_left.update(cx, |root, cx| {
                        root.image_context_menu = None;
                        cx.notify();
                    });
                })
                .on_mouse_down(MouseButton::Right, move |_, _, cx| {
                    let _ = root_bg_right.update(cx, |root, cx| {
                        root.image_context_menu = None;
                        cx.notify();
                    });
                })
                .child(panel)
                .into_any_element(),
        )
    }

    // ----- image crop -----

    /// Enter crop mode for the active image, initializing the crop rectangle
    /// to the maximum bounds covering the image and any unbaked annotations.
    pub fn begin_image_crop(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.active_image_path() else {
            return;
        };
        let Some(&(_, w, h)) = self.image_assets.get(&path) else {
            return;
        };
        let bounds = {
            let strokes = self
                .image_strokes
                .get(&path)
                .map(|s| s.as_slice())
                .unwrap_or(&[]);
            image_crop_bounds(w as f32, h as f32, strokes)
        };
        self.image_toolbar_tool = 5;
        self.set_ink_popup(None, cx);
        self.image_shapes_dropdown_open = false;
        self.image_context_menu = None;
        self.image_crop_drag = None;
        self.image_crop_rect = Some(bounds);
        cx.notify();
    }

    /// Cancel crop mode without modifying the image.
    pub fn cancel_image_crop(&mut self, cx: &mut Context<Self>) {
        self.image_crop_rect = None;
        self.image_crop_drag = None;
        if self.image_toolbar_tool == 5 {
            self.image_toolbar_tool = 0;
        }
        cx.notify();
    }

    /// Update the active crop rectangle while dragging one of its 8 handles
    /// (or moving the whole crop box).
    pub(super) fn drag_image_crop_to(&mut self, win_x: f32, win_y: f32, cx: &mut Context<Self>) {
        let Some((handle, start_x, start_y, r, b, scale_x, scale_y)) = self.image_crop_drag else {
            return;
        };
        const MIN_CROP: f32 = 8.0;
        let dx = (win_x - start_x) / scale_x.max(1e-4);
        let dy = (win_y - start_y) / scale_y.max(1e-4);
        let mut next = r;
        match handle {
            CropHandle::TopLeft => {
                next.0 = (r.0 + dx).clamp(b.0, (r.2 - MIN_CROP).max(b.0));
                next.1 = (r.1 + dy).clamp(b.1, (r.3 - MIN_CROP).max(b.1));
            }
            CropHandle::Top => {
                next.1 = (r.1 + dy).clamp(b.1, (r.3 - MIN_CROP).max(b.1));
            }
            CropHandle::TopRight => {
                next.2 = (r.2 + dx).clamp((r.0 + MIN_CROP).min(b.2), b.2);
                next.1 = (r.1 + dy).clamp(b.1, (r.3 - MIN_CROP).max(b.1));
            }
            CropHandle::Right => {
                next.2 = (r.2 + dx).clamp((r.0 + MIN_CROP).min(b.2), b.2);
            }
            CropHandle::BottomRight => {
                next.2 = (r.2 + dx).clamp((r.0 + MIN_CROP).min(b.2), b.2);
                next.3 = (r.3 + dy).clamp((r.1 + MIN_CROP).min(b.3), b.3);
            }
            CropHandle::Bottom => {
                next.3 = (r.3 + dy).clamp((r.1 + MIN_CROP).min(b.3), b.3);
            }
            CropHandle::BottomLeft => {
                next.0 = (r.0 + dx).clamp(b.0, (r.2 - MIN_CROP).max(b.0));
                next.3 = (r.3 + dy).clamp((r.1 + MIN_CROP).min(b.3), b.3);
            }
            CropHandle::Left => {
                next.0 = (r.0 + dx).clamp(b.0, (r.2 - MIN_CROP).max(b.0));
            }
            CropHandle::Move => {
                let clamped_dx = dx.clamp(b.0 - r.0, b.2 - r.2);
                let clamped_dy = dy.clamp(b.1 - r.1, b.3 - r.3);
                next = (
                    r.0 + clamped_dx,
                    r.1 + clamped_dy,
                    r.2 + clamped_dx,
                    r.3 + clamped_dy,
                );
            }
        }
        self.image_crop_rect = Some(next);
        cx.notify();
    }

    /// Apply the active crop rectangle to the image file on disk without
    /// baking unbaked annotations; any existing unbaked strokes are translated
    /// into the cropped image's coordinate space so they stay aligned and
    /// editable.
    pub fn save_image_crop(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.active_image_path() else {
            return;
        };
        let Some(crop_rect) = self.image_crop_rect else {
            return;
        };
        let name = file_name_of(&path);
        let shift_x = -crop_rect.0.floor();
        let shift_y = -crop_rect.1.floor();
        self.image_crop_rect = None;
        self.image_crop_drag = None;
        self.image_toolbar_tool = 0;
        self.set_status_message(format!("Cropping {name}…"));
        cx.notify();

        cx.spawn(async move |this, cx| {
            let job_path = path.clone();
            let result = cx
                .background_executor()
                .spawn(async move { crop_and_bake_image(&job_path, &[], crop_rect) })
                .await;
            let _ = this.update(cx, |root, cx| {
                match result {
                    Ok(loaded) => {
                        if let Some(strokes) = root.image_strokes.get_mut(&path) {
                            for stroke in Rc::make_mut(strokes) {
                                for p in &mut stroke.points {
                                    p.0 += shift_x;
                                    p.1 += shift_y;
                                }
                            }
                        }
                        if let Some(history) = root.image_history.get_mut(&path) {
                            history.translate(shift_x, shift_y);
                        }
                        root.invalidate_image_ink_cache();
                        root.image_zoom = 1.0;
                        root.image_zoom_target = 1.0;
                        root.image_pan = (0.0, 0.0);
                        root.image_pan_target = (0.0, 0.0);
                        root.image_load_errors.remove(&path);
                        if let Some(loaded) = loaded {
                            root.image_assets
                                .insert(path.clone(), (loaded.image, loaded.width, loaded.height));
                            root.prune_image_cache(&path);
                        } else {
                            root.image_assets.remove(&path);
                            root.start_image_load(&path, cx);
                        }
                        root.sync_image_dirty(&path);
                        root.set_status_message(format!("Cropped {name}"));
                    }
                    Err(err) => {
                        root.set_status_message(err);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    #[allow(clippy::too_many_arguments)]
    fn render_image_crop_overlay(
        &self,
        path: &str,
        image_w: f32,
        image_h: f32,
        left: f32,
        top: f32,
        view_w: f32,
        view_h: f32,
        scale_x: f32,
        scale_y: f32,
        root: WeakEntity<RootView>,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let strokes = self
            .image_strokes
            .get(path)
            .map(|s| s.as_slice())
            .unwrap_or(&[]);
        let max_bounds = image_crop_bounds(image_w, image_h, strokes);
        let rect = self.image_crop_rect.unwrap_or(max_bounds);
        let t = *crate::theme::active(cx);

        // Screen-space crop rectangle inside `image-preview`.
        let sx0 = left + rect.0 * scale_x;
        let sy0 = top + rect.1 * scale_y;
        let sx1 = left + rect.2 * scale_x;
        let sy1 = top + rect.3 * scale_y;
        let cw = (sx1 - sx0).max(1.0);
        let ch = (sy1 - sy0).max(1.0);
        let px_w = (rect.2 - rect.0).round().max(1.0) as u32;
        let px_h = (rect.3 - rect.1).round().max(1.0) as u32;

        const DARK: u32 = 0x00000088;
        const ARM: f32 = 12.0; // Corner L-handle arm length
        const SIDE: f32 = 20.0; // Mid-side handle bar length
        const THICK: f32 = 3.0; // Handle thickness
        const HIT: f32 = 16.0; // Generous invisible grab zone

        let start_drag = |handle: CropHandle| {
            let root = root.clone();
            move |ev: &MouseDownEvent, _: &mut Window, cx: &mut App| {
                let _ = root.update(cx, |root, _| {
                    root.image_crop_drag = Some((
                        handle,
                        ev.position.x.as_f32(),
                        ev.position.y.as_f32(),
                        rect,
                        max_bounds,
                        scale_x,
                        scale_y,
                    ));
                });
                cx.stop_propagation();
            }
        };

        let mid_y_top = sy0.max(0.0);
        let mid_h = (sy1 - mid_y_top).max(0.0);

        // Build each corner L-bracket inside a HIT×HIT grab target.
        let corner_handle = |id: &'static str,
                             handle: CropHandle,
                             cursor: CursorStyle,
                             hx: f32,
                             hy: f32,
                             h_left: f32,
                             h_top: f32,
                             v_left: f32,
                             v_top: f32| {
            div()
                .id(id)
                .absolute()
                .left(px(hx))
                .top(px(hy))
                .w(px(HIT))
                .h(px(HIT))
                .cursor(cursor)
                .on_mouse_down(MouseButton::Left, start_drag(handle))
                .child(
                    div()
                        .absolute()
                        .left(px(h_left))
                        .top(px(h_top))
                        .w(px(ARM))
                        .h(px(THICK))
                        .rounded(px(1.))
                        .bg(rgba(t.accent_fill)),
                )
                .child(
                    div()
                        .absolute()
                        .left(px(v_left))
                        .top(px(v_top))
                        .w(px(THICK))
                        .h(px(ARM))
                        .rounded(px(1.))
                        .bg(rgba(t.accent_fill)),
                )
        };

        let h_side_w = SIDE.min((cw - ARM * 2.0 - 4.0).max(8.0));
        let v_side_h = SIDE.min((ch - ARM * 2.0 - 4.0).max(8.0));

        Some(
            div()
                .id("image-crop-overlay")
                .absolute()
                .inset_0()
                // 4 surrounding darkened masks (everything outside the crop rect).
                .child(
                    div()
                        .absolute()
                        .left(px(0.))
                        .right(px(0.))
                        .top(px(0.))
                        .h(px(mid_y_top))
                        .bg(rgba(DARK)),
                )
                .child(
                    div()
                        .absolute()
                        .left(px(0.))
                        .right(px(0.))
                        .top(px(sy1))
                        .bottom(px(0.))
                        .bg(rgba(DARK)),
                )
                .child(
                    div()
                        .absolute()
                        .left(px(0.))
                        .top(px(mid_y_top))
                        .w(px(sx0.max(0.0)))
                        .h(px(mid_h))
                        .bg(rgba(DARK)),
                )
                .child(
                    div()
                        .absolute()
                        .left(px(sx1))
                        .right(px(0.))
                        .top(px(mid_y_top))
                        .h(px(mid_h))
                        .bg(rgba(DARK)),
                )
                // Crop container: 1px text_primary border + drag-to-move body.
                .child(
                    div()
                        .id("crop-move-body")
                        .absolute()
                        .left(px(sx0))
                        .top(px(sy0))
                        .w(px(cw))
                        .h(px(ch))
                        .border_1()
                        .border_color(rgba(t.text_primary))
                        .cursor(CursorStyle::OpenHand)
                        .on_mouse_down(MouseButton::Left, start_drag(CropHandle::Move)),
                )
                // 4 Corner L-brackets (accent_color, 3px thick, move on both axes).
                .child(corner_handle(
                    "crop-handle-tl",
                    CropHandle::TopLeft,
                    CursorStyle::ResizeUpLeftDownRight,
                    sx0 - 4.0,
                    sy0 - 4.0,
                    3.0,
                    3.0,
                    3.0,
                    3.0,
                ))
                .child(corner_handle(
                    "crop-handle-tr",
                    CropHandle::TopRight,
                    CursorStyle::ResizeUpRightDownLeft,
                    sx1 - HIT + 4.0,
                    sy0 - 4.0,
                    HIT - 3.0 - ARM,
                    3.0,
                    HIT - 3.0 - THICK,
                    3.0,
                ))
                .child(corner_handle(
                    "crop-handle-bl",
                    CropHandle::BottomLeft,
                    CursorStyle::ResizeUpRightDownLeft,
                    sx0 - 4.0,
                    sy1 - HIT + 4.0,
                    3.0,
                    HIT - 3.0 - THICK,
                    3.0,
                    HIT - 3.0 - ARM,
                ))
                .child(corner_handle(
                    "crop-handle-br",
                    CropHandle::BottomRight,
                    CursorStyle::ResizeUpLeftDownRight,
                    sx1 - HIT + 4.0,
                    sy1 - HIT + 4.0,
                    HIT - 3.0 - ARM,
                    HIT - 3.0 - THICK,
                    HIT - 3.0 - THICK,
                    HIT - 3.0 - ARM,
                ))
                // 4 Mid-side handles (accent_color, 3px thick, move on 1 axis).
                .child(
                    div()
                        .id("crop-handle-top")
                        .absolute()
                        .left(px(sx0 + (cw - h_side_w) * 0.5))
                        .top(px(sy0 - HIT * 0.5))
                        .w(px(h_side_w))
                        .h(px(HIT))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor(CursorStyle::ResizeUpDown)
                        .on_mouse_down(MouseButton::Left, start_drag(CropHandle::Top))
                        .child(
                            div()
                                .w_full()
                                .h(px(THICK))
                                .rounded(px(1.))
                                .bg(rgba(t.accent_fill)),
                        ),
                )
                .child(
                    div()
                        .id("crop-handle-bottom")
                        .absolute()
                        .left(px(sx0 + (cw - h_side_w) * 0.5))
                        .top(px(sy1 - HIT * 0.5))
                        .w(px(h_side_w))
                        .h(px(HIT))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor(CursorStyle::ResizeUpDown)
                        .on_mouse_down(MouseButton::Left, start_drag(CropHandle::Bottom))
                        .child(
                            div()
                                .w_full()
                                .h(px(THICK))
                                .rounded(px(1.))
                                .bg(rgba(t.accent_fill)),
                        ),
                )
                .child(
                    div()
                        .id("crop-handle-left")
                        .absolute()
                        .left(px(sx0 - HIT * 0.5))
                        .top(px(sy0 + (ch - v_side_h) * 0.5))
                        .w(px(HIT))
                        .h(px(v_side_h))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor(CursorStyle::ResizeLeftRight)
                        .on_mouse_down(MouseButton::Left, start_drag(CropHandle::Left))
                        .child(
                            div()
                                .w(px(THICK))
                                .h_full()
                                .rounded(px(1.))
                                .bg(rgba(t.accent_fill)),
                        ),
                )
                .child(
                    div()
                        .id("crop-handle-right")
                        .absolute()
                        .left(px(sx1 - HIT * 0.5))
                        .top(px(sy0 + (ch - v_side_h) * 0.5))
                        .w(px(HIT))
                        .h(px(v_side_h))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor(CursorStyle::ResizeLeftRight)
                        .on_mouse_down(MouseButton::Left, start_drag(CropHandle::Right))
                        .child(
                            div()
                                .w(px(THICK))
                                .h_full()
                                .rounded(px(1.))
                                .bg(rgba(t.accent_fill)),
                        ),
                )
                // Live pixel width pill tucked inside the bottom edge of the crop box.
                .child({
                    const PILL_H: f32 = 22.0;
                    let bottom_y = (sy1 - PILL_H - 8.0).max(sy0 + 6.0);
                    div()
                        .absolute()
                        .left(px(sx0))
                        .top(px(bottom_y))
                        .w(px(cw))
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .px(px(6.))
                                .py(px(2.))
                                .rounded(px(6.))
                                .bg(rgba(t.bg_canvas))
                                .border_1()
                                .border_color(rgba(t.border_color))
                                .shadow(vec![t.shadow_sm()])
                                .font_family(crate::theme::FONT_MONO)
                                .text_size(px(11.))
                                .text_color(rgba(t.text_primary))
                                .whitespace_nowrap()
                                .child(format!("{px_w}px")),
                        )
                })
                // Live pixel height pill tucked inside the right edge of the crop box.
                .child(
                    div()
                        .absolute()
                        .left(px(sx0))
                        .top(px(sy0))
                        .w(px((cw - 8.0).max(1.0)))
                        .h(px(ch))
                        .flex()
                        .items_center()
                        .justify_end()
                        .child(
                            div()
                                .px(px(6.))
                                .py(px(2.))
                                .rounded(px(6.))
                                .bg(rgba(t.bg_canvas))
                                .border_1()
                                .border_color(rgba(t.border_color))
                                .shadow(vec![t.shadow_sm()])
                                .font_family(crate::theme::FONT_MONO)
                                .text_size(px(11.))
                                .text_color(rgba(t.text_primary))
                                .whitespace_nowrap()
                                .child(format!("{px_h}px")),
                        ),
                )
                .into_any_element(),
        )
    }
}
