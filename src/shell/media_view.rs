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
    ImageAdjustments, InkRenderCache, MAX_CACHED_INK_VERTICES, PdfDocState, PdfTextSpan,
    RawSliderField, build_ink_groups, copy_image_to_system_clipboard, crop_and_bake_image,
    file_name_of, fill_ink_groups, image_crop_bounds, insert_pdf_pages_from_bytes,
    load_image_asset, load_image_proxy, load_pdf_summary, load_pdf_summary_from_bytes,
    pdf_page_diff_counts, render_adjusted_image_preview, render_pdf_page, render_pdf_thumbnail,
    save_image_copy_as, save_reordered_pdf_bytes,
};
use super::root::{PdfPageClipboard, PdfPageReorderDrag, RootView};

const ICON_PDF_MOVE_UP: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24"><path d="M0 0h24v24H0z" fill="none"/><g fill="none"><path fill="currentColor" d="M12.742 20a.75.75 0 0 1-1.5 0zm-1.5-15.5a.75.75 0 0 1 1.5 0zm.75 15.5h-.75V4.5h1.5V20z"/><path stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.5" d="M6.992 9c.983-1.011 3.6-5 5-5s4.017 3.989 5 5"/></g></svg>"#;

const ICON_PDF_MOVE_DOWN: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24"><path d="M0 0h24v24H0z" fill="none"/><g fill="none"><path fill="currentColor" d="M12.742 4a.75.75 0 0 0-1.5 0zm-1.5 15.5a.75.75 0 0 0 1.5 0zm.75-15.5h-.75v15.5h1.5V4z"/><path stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.5" d="M6.992 15c.983 1.011 3.6 5 5 5s4.017-3.989 5-5"/></g></svg>"#;

const ICON_PDF_COPY: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24"><path d="M0 0h24v24H0z" fill="none"/><g fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.5"><path d="M7.5 14.5c0-3.3 0-4.95 1.025-5.975S11.2 7.5 14.5 7.5s4.95 0 5.975 1.025S21.5 11.2 21.5 14.5s0 4.95-1.025 5.975S17.8 21.5 14.5 21.5s-4.95 0-5.975-1.025S7.5 17.8 7.5 14.5"/><path d="M7.5 16.5c-1.396 0-2.095 0-2.656-.196a3.5 3.5 0 0 1-2.148-2.148C2.5 13.595 2.5 12.896 2.5 11.5v-2c0-3.3 0-4.95 1.025-5.975S6.2 2.5 9.5 2.5h2c1.396 0 2.095 0 2.656.196a3.5 3.5 0 0 1 2.148 2.148c.196.561.196 1.26.196 2.656"/></g></svg>"#;

const ICON_PDF_DUPLICATE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24"><path d="M0 0h24v24H0z" fill="none"/><path fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.5" d="M15.75 17.25v3.375c0 .621-.504 1.125-1.125 1.125h-9.75a1.125 1.125 0 0 1-1.125-1.125V7.875c0-.621.504-1.125 1.125-1.125H6.75a9 9 0 0 1 1.5.124m7.5 10.376h3.375c.621 0 1.125-.504 1.125-1.125V11.25c0-4.46-3.243-8.161-7.5-8.876a9 9 0 0 0-1.5-.124H9.375c-.621 0-1.125.504-1.125 1.125v3.5m7.5 10.375H9.375a1.125 1.125 0 0 1-1.125-1.125v-9.25m12 6.625v-1.875a3.375 3.375 0 0 0-3.375-3.375h-1.5a1.125 1.125 0 0 1-1.125-1.125v-1.5a3.375 3.375 0 0 0-3.375-3.375H9.75"/></svg>"#;

const ICON_PDF_DELETE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24"><path d="M0 0h24v24H0z" fill="none"/><path fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.5" d="M4 11.995v2.545c0 3.247 0 4.87.886 5.97q.27.334.603.603C6.59 22 8.211 22 11.456 22c.705 0 1.058 0 1.381-.114q.1-.036.197-.082c.31-.148.559-.397 1.058-.896l4.736-4.74c.579-.578.867-.867 1.02-1.235c.152-.367.152-.776.152-1.594V9.994c0-3.773 0-5.66-1.172-6.832c-.93-.932-2.314-1.123-4.736-1.162M13 21.5V21c0-2.83 0-4.245.879-5.124c.878-.88 2.293-.88 5.121-.88h.5M11 9L4 2m7 0L4 9"/></svg>"#;

const ICON_PDF_PASTE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24"><path d="M0 0h24v24H0z" fill="none"/><g fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.5"><path d="M9 5H7a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V7a2 2 0 0 0-2-2h-2"/><rect width="6" height="4" x="9" y="3" rx="1"/></g></svg>"#;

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
    pub is_selected: bool,
    /// True ONLY for the single card (or bunched deck) currently being dragged.
    pub is_dragged: bool,
    /// When `> 1`, this card represents the bunched deck of cards being dragged.
    pub deck_count: usize,
    /// Up to 2 background thumbnail images shown fanned behind the deck card.
    pub deck_back_images: Vec<Option<std::sync::Arc<gpui::RenderImage>>>,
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
    if parsed.is_empty() || parsed.iter().any(|&idx| idx >= count) {
        return None;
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
            .is_some_and(|d| d.page_order != d.saved_page_order || d.saved_bytes_dirty);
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
        let max_slot = doc.page_order.len().saturating_sub(1);
        doc.active_page = doc.active_page.min(max_slot);
        doc.selected_pages.retain(|&s| s <= max_slot);
        if doc.selected_pages.is_empty() && !doc.page_order.is_empty() {
            doc.selected_pages.insert(doc.active_page);
        }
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
        let max_slot = doc.page_order.len().saturating_sub(1);
        doc.active_page = doc.active_page.min(max_slot);
        doc.selected_pages.retain(|&s| s <= max_slot);
        if doc.selected_pages.is_empty() && !doc.page_order.is_empty() {
            doc.selected_pages.insert(doc.active_page);
        }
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
            let prev_disk = std::fs::read(path).ok();
            // Capture pre-save on-disk PDF as "Original" baseline if no history exists yet.
            if !self.history.has_versions(path) {
                if let Some(ref orig_disk) = prev_disk {
                    if orig_disk != &reordered {
                        let now = chrono::Local::now().timestamp();
                        self.history.record_pdf_save_at(
                            path,
                            orig_disk,
                            Some("Original"),
                            0,
                            0,
                            0,
                            now - 1,
                        );
                    }
                }
            }
            if std::fs::write(path, &reordered).is_ok() {
                let (added, removed, moved) = prev_disk
                    .as_deref()
                    .map(|prev| pdf_page_diff_counts(prev, &reordered))
                    .unwrap_or((0, 0, 0));
                self.history
                    .record_pdf_save(path, &reordered, None, added, removed, moved);

                if let Some(doc) = self.pdf_docs.get_mut(path) {
                    doc.saved_page_order = order;
                    doc.saved_bytes_dirty = false;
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
    /// page or bunched deck of cards), avoiding mounting 60+ GPU textures on
    /// every frame.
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

        let active_drag = self
            .pdf_page_reorder
            .as_ref()
            .filter(|d| d.active && d.path == path);

        let thumb_image = |src_page: usize| {
            doc.thumbnails
                .get(src_page)
                .and_then(|p| p.as_ref().map(|r| r.image.clone()))
                .or_else(|| doc.pages.get(&src_page).map(|r| r.image.clone()))
        };

        let mut out = Vec::with_capacity(8);

        // Multi-page deck-of-cards drag layout (2+ pages selected).
        if let Some(drag) = active_drag.filter(|d| d.dragged_slots.len() > 1) {
            // While dragging (single or multi-select), lay out non-dragged pages
            // with the dragged card / bunched deck inserted at `drag.insert_idx`.
            let remaining: Vec<(usize, usize)> = doc
                .page_order
                .iter()
                .copied()
                .enumerate()
                .filter(|(slot, _)| !drag.dragged_slots.contains(slot))
                .collect();

            let (deck_pt_w, deck_pt_h) = doc
                .page_sizes
                .get(drag.src_page)
                .copied()
                .unwrap_or((612.0, 792.0));
            let (deck_w, deck_h, deck_card_h) = pdf_thumb_card_dims(deck_pt_w, deck_pt_h);
            let deck_back_images: Vec<Option<std::sync::Arc<gpui::RenderImage>>> = drag
                .dragged_srcs
                .iter()
                .copied()
                .filter(|&s| s != drag.src_page)
                .take(2)
                .map(thumb_image)
                .collect();

            let mut y = PDF_THUMB_TOP_PAD;
            let mut visual_slot = 0usize;
            for rem_i in 0..=remaining.len() {
                if rem_i == drag.insert_idx {
                    out.push(PdfVisibleThumb {
                        display_idx: drag.grab_slot,
                        src_page: drag.src_page,
                        y_top: y,
                        thumb_w: deck_w,
                        thumb_h: deck_h,
                        image: thumb_image(drag.src_page),
                        is_selected: true,
                        is_dragged: true,
                        deck_count: drag.dragged_slots.len(),
                        deck_back_images: deck_back_images.clone(),
                    });
                    y += deck_card_h + PDF_THUMB_GAP;
                    visual_slot += drag.dragged_slots.len();
                }
                if let Some(&(orig_slot, src_page)) = remaining.get(rem_i) {
                    let (pt_w, pt_h) = doc
                        .page_sizes
                        .get(src_page)
                        .copied()
                        .unwrap_or((612.0, 792.0));
                    let (thumb_w, thumb_h, card_h) = pdf_thumb_card_dims(pt_w, pt_h);
                    let y_bot = y + card_h;
                    if y_bot >= vis_top && y <= vis_bot {
                        out.push(PdfVisibleThumb {
                            display_idx: visual_slot,
                            src_page,
                            y_top: y,
                            thumb_w,
                            thumb_h,
                            image: thumb_image(src_page),
                            is_selected: doc.selected_pages.contains(&orig_slot),
                            is_dragged: false,
                            deck_count: 1,
                            deck_back_images: Vec::new(),
                        });
                    }
                    y += card_h + PDF_THUMB_GAP;
                    visual_slot += 1;
                }
            }
            return (out, doc.active_page, scroll);
        }

        let single_drag_slot = active_drag
            .filter(|d| d.dragged_slots.len() == 1)
            .map(|d| d.grab_slot);

        let mut y = PDF_THUMB_TOP_PAD;
        for (display_idx, &src_page) in doc.page_order.iter().enumerate() {
            let (pt_w, pt_h) = doc
                .page_sizes
                .get(src_page)
                .copied()
                .unwrap_or((612.0, 792.0));
            let (thumb_w, thumb_h, card_h) = pdf_thumb_card_dims(pt_w, pt_h);
            let y_bot = y + card_h;
            let is_dragged = single_drag_slot == Some(display_idx);
            if (y_bot >= vis_top && y <= vis_bot) || is_dragged {
                out.push(PdfVisibleThumb {
                    display_idx,
                    src_page,
                    y_top: y,
                    thumb_w,
                    thumb_h,
                    image: thumb_image(src_page),
                    is_selected: doc.selected_pages.contains(&display_idx),
                    is_dragged,
                    deck_count: 1,
                    deck_back_images: Vec::new(),
                });
            }
            y += card_h + PDF_THUMB_GAP;
        }
        (out, doc.active_page, scroll)
    }

    pub(crate) fn begin_pdf_page_reorder(
        &mut self,
        display_slot: usize,
        src_page: usize,
        y: f32,
        shift: bool,
        ctrl: bool,
        cx: &mut Context<Self>,
    ) {
        self.pdf_page_context_menu = None;
        let Some(path) = self.active_pdf_path() else {
            return;
        };
        let Some(doc) = self.pdf_docs.get_mut(&path) else {
            return;
        };
        if display_slot >= doc.page_order.len() {
            return;
        }
        // Apply immediate selection updates for Shift/Ctrl or clicking an unselected card.
        if shift {
            let anchor = doc.selection_anchor.unwrap_or(doc.active_page);
            let lo = anchor.min(display_slot);
            let hi = anchor.max(display_slot);
            doc.selected_pages.clear();
            for s in lo..=hi {
                doc.selected_pages.insert(s);
            }
        } else if ctrl {
            if doc.selected_pages.contains(&display_slot) {
                if doc.selected_pages.len() > 1 {
                    doc.selected_pages.remove(&display_slot);
                }
            } else {
                doc.selected_pages.insert(display_slot);
            }
            doc.selection_anchor = Some(display_slot);
        } else if !doc.selected_pages.contains(&display_slot) {
            doc.selected_pages.clear();
            doc.selected_pages.insert(display_slot);
            doc.selection_anchor = Some(display_slot);
        }

        let dragged_slots: Vec<usize> = if doc.selected_pages.contains(&display_slot) {
            doc.selected_pages.iter().copied().collect()
        } else {
            vec![display_slot]
        };
        let dragged_srcs: Vec<usize> = dragged_slots
            .iter()
            .filter_map(|&s| doc.page_order.get(s).copied())
            .collect();
        let insert_idx = (0..display_slot)
            .filter(|s| !dragged_slots.contains(s))
            .count();
        let initial_order = doc.page_order.clone();

        self.pdf_page_reorder = Some(PdfPageReorderDrag {
            path,
            grab_slot: display_slot,
            src_page,
            dragged_slots,
            dragged_srcs,
            origin_y: y,
            offset_y: 0.0,
            insert_idx,
            active: false,
            shift,
            ctrl,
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

        if drag.dragged_slots.len() == 1 {
            // Single-page drag: swap directly in `doc.page_order` live so only
            // the grabbed page moves and each crossed neighbor slides cleanly.
            let mut idx = drag.grab_slot;
            if let Some(doc) = self.pdf_docs.get_mut(&drag.path) {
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
                    slide_deltas.push((idx, dragged_h));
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
                    slide_deltas.push((idx, -dragged_h));
                    drag.origin_y -= neighbor_h;
                    drag.offset_y += neighbor_h;
                    idx -= 1;
                    swapped = true;
                }
                if swapped {
                    drag.grab_slot = idx;
                    drag.dragged_slots = vec![idx];
                    doc.selected_pages.clear();
                    doc.selected_pages.insert(idx);
                    doc.selection_anchor = Some(idx);
                }
            }
        } else if let Some(doc) = self.pdf_docs.get(&drag.path) {
            let remaining: Vec<usize> = doc
                .page_order
                .iter()
                .copied()
                .enumerate()
                .filter(|(slot, _)| !drag.dragged_slots.contains(slot))
                .map(|(_, src)| src)
                .collect();

            while drag.insert_idx < remaining.len() {
                let neighbor_src = remaining[drag.insert_idx];
                let (nw, nh) = doc
                    .page_sizes
                    .get(neighbor_src)
                    .copied()
                    .unwrap_or((612.0, 792.0));
                let neighbor_h = pdf_thumb_card_dims(nw, nh).2 + PDF_THUMB_GAP;
                if drag.offset_y <= neighbor_h * 0.5 {
                    break;
                }
                slide_deltas.push((drag.insert_idx, dragged_h));
                drag.origin_y += neighbor_h;
                drag.offset_y -= neighbor_h;
                drag.insert_idx += 1;
                swapped = true;
            }
            while drag.insert_idx > 0 {
                let neighbor_src = remaining[drag.insert_idx - 1];
                let (nw, nh) = doc
                    .page_sizes
                    .get(neighbor_src)
                    .copied()
                    .unwrap_or((612.0, 792.0));
                let neighbor_h = pdf_thumb_card_dims(nw, nh).2 + PDF_THUMB_GAP;
                if drag.offset_y >= -neighbor_h * 0.5 {
                    break;
                }
                slide_deltas.push((drag.insert_idx - 1 + drag.dragged_slots.len(), -dragged_h));
                drag.origin_y -= neighbor_h;
                drag.offset_y += neighbor_h;
                drag.insert_idx -= 1;
                swapped = true;
            }
        }

        for (neighbor_slot, delta) in slide_deltas {
            *self
                .pdf_thumb_slide_offsets
                .entry(neighbor_slot)
                .or_insert(0.0) += delta;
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
            // Simple click without dragging: if no Shift/Ctrl, collapse selection
            // to just this page and jump to it.
            if !drag.shift && !drag.ctrl {
                if let Some(doc) = self.pdf_docs.get_mut(&drag.path) {
                    doc.selected_pages.clear();
                    doc.selected_pages.insert(drag.grab_slot);
                    doc.selection_anchor = Some(drag.grab_slot);
                }
            }
            if !drag.ctrl {
                self.jump_to_pdf_page(drag.grab_slot, window, cx);
            } else {
                cx.notify();
            }
            return;
        }

        let mut changed = false;
        let settle_slot = if drag.dragged_slots.len() == 1 {
            // Single-page drag already updated `doc.page_order` live.
            if let Some(doc) = self.pdf_docs.get_mut(&drag.path) {
                if doc.page_order != drag.initial_order {
                    doc.order_undo.push(drag.initial_order);
                    doc.order_redo.clear();
                    changed = true;
                }
            }
            drag.grab_slot
        } else {
            // Multi-page drag: splice `dragged_srcs` (in original relative order)
            // at `drag.insert_idx` within the remaining non-dragged pages.
            let mut pos = drag.insert_idx;
            if let Some(doc) = self.pdf_docs.get_mut(&drag.path) {
                let mut remaining: Vec<usize> = doc
                    .page_order
                    .iter()
                    .copied()
                    .enumerate()
                    .filter(|(slot, _)| !drag.dragged_slots.contains(slot))
                    .map(|(_, src)| src)
                    .collect();
                pos = drag.insert_idx.min(remaining.len());
                remaining.splice(pos..pos, drag.dragged_srcs.iter().copied());
                if remaining != drag.initial_order {
                    doc.page_order = remaining;
                    doc.order_undo.push(drag.initial_order);
                    doc.order_redo.clear();
                    doc.selected_pages = (pos..pos + drag.dragged_srcs.len()).collect();
                    doc.selection_anchor = Some(pos);
                    doc.active_page = pos;
                    changed = true;
                }
            }
            pos
        };
        if drag.offset_y.abs() > 0.5 {
            *self
                .pdf_thumb_slide_offsets
                .entry(settle_slot)
                .or_insert(0.0) += drag.offset_y;
            self.animate_pdf_thumb_slides(cx);
        }
        if changed {
            self.pdf_selection = None;
            self.sync_pdf_dirty(&drag.path);
        }
        cx.notify();
    }

    /// Move all currently selected PDF pages up (`dir < 0`) or down (`dir > 0`)
    /// by one slot, preserving their relative order.
    pub(crate) fn move_selected_pdf_pages(&mut self, dir: i32, cx: &mut Context<Self>) {
        self.pdf_page_context_menu = None;
        let Some(path) = self.active_pdf_path() else {
            return;
        };
        let mut changed = false;
        if let Some(doc) = self.pdf_docs.get_mut(&path) {
            let len = doc.page_order.len();
            if len < 2 {
                return;
            }
            let selected: Vec<usize> = if doc.selected_pages.is_empty() {
                vec![doc.active_page.min(len - 1)]
            } else {
                doc.selected_pages.iter().copied().filter(|&s| s < len).collect()
            };
            if selected.is_empty() {
                return;
            }
            let initial = doc.page_order.clone();
            let mut new_selected = std::collections::BTreeSet::new();
            if dir < 0 {
                if *selected.first().unwrap() == 0 {
                    return;
                }
                for &slot in &selected {
                    doc.page_order.swap(slot - 1, slot);
                    new_selected.insert(slot - 1);
                }
                doc.active_page = *new_selected.iter().next().unwrap_or(&0);
            } else {
                if *selected.last().unwrap() + 1 >= len {
                    return;
                }
                for &slot in selected.iter().rev() {
                    doc.page_order.swap(slot, slot + 1);
                    new_selected.insert(slot + 1);
                }
                doc.active_page = *new_selected.iter().next().unwrap_or(&0);
            }
            doc.selected_pages = new_selected;
            doc.selection_anchor = Some(doc.active_page);
            doc.order_undo.push(initial);
            doc.order_redo.clear();
            changed = true;
        }
        if changed {
            self.pdf_selection = None;
            self.sync_pdf_dirty(&path);
            cx.notify();
        }
    }

    /// Duplicate all currently selected PDF pages immediately after the last
    /// selected page.
    pub(crate) fn duplicate_selected_pdf_pages(&mut self, cx: &mut Context<Self>) {
        self.pdf_page_context_menu = None;
        let Some(path) = self.active_pdf_path() else {
            return;
        };
        let mut changed = false;
        if let Some(doc) = self.pdf_docs.get_mut(&path) {
            let len = doc.page_order.len();
            if len == 0 {
                return;
            }
            let selected: Vec<usize> = if doc.selected_pages.is_empty() {
                vec![doc.active_page.min(len - 1)]
            } else {
                doc.selected_pages.iter().copied().filter(|&s| s < len).collect()
            };
            if selected.is_empty() {
                return;
            }
            let initial = doc.page_order.clone();
            let dup_srcs: Vec<usize> = selected.iter().map(|&s| doc.page_order[s]).collect();
            let insert_pos = (*selected.last().unwrap() + 1).min(len);
            doc.page_order
                .splice(insert_pos..insert_pos, dup_srcs.iter().copied());
            doc.selected_pages = (insert_pos..insert_pos + dup_srcs.len()).collect();
            doc.active_page = insert_pos;
            doc.selection_anchor = Some(insert_pos);
            doc.order_undo.push(initial);
            doc.order_redo.clear();
            changed = true;
        }
        if changed {
            self.pdf_selection = None;
            self.sync_pdf_dirty(&path);
            cx.notify();
        }
    }

    /// Delete all currently selected PDF pages (refuses to delete the last
    /// remaining page).
    pub(crate) fn delete_selected_pdf_pages(&mut self, cx: &mut Context<Self>) {
        self.pdf_page_context_menu = None;
        let Some(path) = self.active_pdf_path() else {
            return;
        };
        let mut changed = false;
        if let Some(doc) = self.pdf_docs.get_mut(&path) {
            let len = doc.page_order.len();
            let selected: std::collections::BTreeSet<usize> = if doc.selected_pages.is_empty() {
                std::collections::BTreeSet::from([doc.active_page.min(len.saturating_sub(1))])
            } else {
                doc.selected_pages.iter().copied().filter(|&s| s < len).collect()
            };
            if selected.is_empty() || selected.len() >= len {
                return;
            }
            let initial = doc.page_order.clone();
            let first_deleted = *selected.iter().next().unwrap_or(&0);
            let mut idx = 0usize;
            doc.page_order.retain(|_| {
                let keep = !selected.contains(&idx);
                idx += 1;
                keep
            });
            let next_active = first_deleted.min(doc.page_order.len().saturating_sub(1));
            doc.active_page = next_active;
            doc.selected_pages.clear();
            doc.selected_pages.insert(next_active);
            doc.selection_anchor = Some(next_active);
            doc.order_undo.push(initial);
            doc.order_redo.clear();
            changed = true;
        }
        if changed {
            self.pdf_selection = None;
            self.sync_pdf_dirty(&path);
            cx.notify();
        }
    }

    /// Copy the currently selected PDF page(s) into the in-app cross-PDF page
    /// clipboard.
    pub(crate) fn copy_selected_pdf_pages(&mut self, cx: &mut Context<Self>) {
        self.pdf_page_context_menu = None;
        let Some(path) = self.active_pdf_path() else {
            return;
        };
        let Some(doc) = self.pdf_docs.get(&path) else {
            return;
        };
        let len = doc.page_order.len();
        if len == 0 {
            return;
        }
        let selected: Vec<usize> = if doc.selected_pages.is_empty() {
            vec![doc.active_page.min(len - 1)]
        } else {
            doc.selected_pages.iter().copied().filter(|&s| s < len).collect()
        };
        let src_pages: Vec<usize> = selected.iter().map(|&s| doc.page_order[s]).collect();
        if src_pages.is_empty() {
            return;
        }
        self.pdf_page_clipboard = Some(PdfPageClipboard {
            source_bytes: doc.bytes.clone(),
            src_pages,
        });
        cx.notify();
    }

    /// Paste copied PDF page(s) immediately below the active page. Works both
    /// within the same PDF (instant reorder splice) and across different open
    /// PDF files (deep-copying page objects via `lopdf`).
    pub(crate) fn paste_pdf_pages(&mut self, cx: &mut Context<Self>) {
        self.pdf_page_context_menu = None;
        let Some(clip) = self.pdf_page_clipboard.clone() else {
            return;
        };
        if clip.src_pages.is_empty() {
            return;
        }
        let Some(path) = self.active_pdf_path() else {
            return;
        };

        // Fast path: pasting into the same PDF document (shared `Arc<Vec<u8>>`).
        let is_same_doc = self
            .pdf_docs
            .get(&path)
            .is_some_and(|d| std::sync::Arc::ptr_eq(&d.bytes, &clip.source_bytes));
        if is_same_doc {
            if let Some(doc) = self.pdf_docs.get_mut(&path) {
                let initial = doc.page_order.clone();
                let insert_pos = (doc.active_page + 1).min(doc.page_order.len());
                doc.page_order
                    .splice(insert_pos..insert_pos, clip.src_pages.iter().copied());
                doc.selected_pages = (insert_pos..insert_pos + clip.src_pages.len()).collect();
                doc.active_page = insert_pos;
                doc.selection_anchor = Some(insert_pos);
                doc.order_undo.push(initial);
                doc.order_redo.clear();
            }
            self.pdf_selection = None;
            self.sync_pdf_dirty(&path);
            cx.notify();
            return;
        }

        // Cross-PDF paste: merge source page(s) into target PDF bytes off-thread,
        // then hot-reload the target `PdfDocState` in memory and mark dirty.
        let Some((target_bytes, target_order, insert_after)) = self
            .pdf_docs
            .get(&path)
            .map(|d| (d.bytes.clone(), d.page_order.clone(), d.active_page))
        else {
            return;
        };
        let paste_count = clip.src_pages.len();
        let target_path = path.clone();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let merged = insert_pdf_pages_from_bytes(
                        &target_bytes,
                        &target_order,
                        insert_after,
                        &clip.source_bytes,
                        &clip.src_pages,
                    )
                    .ok()?;
                    load_pdf_summary_from_bytes(std::sync::Arc::new(merged))
                })
                .await;

            let Some(summary) = result else {
                return;
            };
            let _ = this.update(cx, |root, cx| {
                let page_count = summary.page_sizes.len();
                let new_order: Vec<usize> = (0..page_count).collect();
                let insert_pos = (insert_after + 1).min(page_count.saturating_sub(1));
                let sel_end = (insert_pos + paste_count).min(page_count);
                if let Some(doc) = root.pdf_docs.get_mut(&target_path) {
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
                    doc.page_order = new_order;
                    doc.order_undo.clear();
                    doc.order_redo.clear();
                    doc.active_page = insert_pos;
                    doc.selected_pages = (insert_pos..sel_end).collect();
                    doc.selection_anchor = Some(insert_pos);
                    doc.saved_bytes_dirty = true;
                }
                root.pdf_selection = None;
                root.sync_pdf_dirty(&target_path);
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn select_all_pdf_pages(&mut self, cx: &mut Context<Self>) {
        self.pdf_page_context_menu = None;
        let Some(path) = self.active_pdf_path() else {
            return;
        };
        if let Some(doc) = self.pdf_docs.get_mut(&path) {
            let len = doc.page_order.len();
            doc.selected_pages = (0..len).collect();
            if len > 0 {
                doc.selection_anchor = Some(0);
            }
            cx.notify();
        }
    }

    pub(crate) fn open_pdf_page_context_menu(
        &mut self,
        path: String,
        display_slot: Option<usize>,
        x: f32,
        y: f32,
        cx: &mut Context<Self>,
    ) {
        // Right-clicking an unselected page selects just that page;
        // right-clicking a page already in a multi-selection keeps the group.
        if let Some(slot) = display_slot {
            if let Some(doc) = self.pdf_docs.get_mut(&path) {
                if !doc.selected_pages.contains(&slot) {
                    doc.selected_pages.clear();
                    doc.selected_pages.insert(slot);
                    doc.selection_anchor = Some(slot);
                    doc.active_page = slot;
                }
            }
        }
        self.pdf_page_context_menu = Some((path, display_slot, x, y));
        self.pdf_page_context_menu_progress = 0.0;
        cx.notify();

        let start = Instant::now();
        let dur = Duration::from_millis(120);
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(12))
                    .await;
                let t = (start.elapsed().as_secs_f32() / dur.as_secs_f32()).clamp(0.0, 1.0);
                let eased = 1.0 - (1.0 - t).powi(3);
                let mut done = false;
                let alive = this
                    .update(cx, |root, cx| {
                        if root.pdf_page_context_menu.is_none() {
                            done = true;
                            return;
                        }
                        root.pdf_page_context_menu_progress = eased;
                        if t >= 1.0 {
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
                            selected_pages: if page_count > 0 {
                                std::collections::BTreeSet::from([0])
                            } else {
                                std::collections::BTreeSet::new()
                            },
                            selection_anchor: if page_count > 0 { Some(0) } else { None },
                            saved_bytes_dirty: false,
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
                    // Repair any legacy `pdf_blob` history rows created before
                    // `pages_moved` was tracked separately (which stored moved
                    // page counts in `lines_added`).
                    let versions = root.history.list_versions(&key);
                    for i in 0..versions.len().saturating_sub(1) {
                        let cur_v = &versions[i];
                        let prev_v = &versions[i + 1];
                        if cur_v.payload_kind == "pdf_blob"
                            && cur_v.pages_moved == 0
                            && cur_v.lines_added > 0
                            && cur_v.lines_removed == 0
                        {
                            if let (Some(prev_b), Some(cur_b)) = (
                                root.history.load_pdf_version(prev_v.id),
                                root.history.load_pdf_version(cur_v.id),
                            ) {
                                let (a, r, m) = pdf_page_diff_counts(&prev_b, &cur_b);
                                if (a as usize, r as usize, m as usize)
                                    != (cur_v.lines_added, cur_v.lines_removed, cur_v.pages_moved)
                                {
                                    root.history.update_version_stats(cur_v.id, a, r, m);
                                }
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
        for old in self.image_evicted_previews.drain(..) {
            let _ = window.drop_image(old);
        }
        let image = self.image_assets.get(path).cloned();
        let adjusted_preview = self.image_adjusted_previews.get(path).cloned();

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
                        img(if let Some(adj_img) = adjusted_preview {
                            ImageSource::Render(adj_img)
                        } else {
                            ImageSource::from(image)
                        })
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
        } else if self.image_toolbar_tool == 6 {
            // Eyedropper tool: live hover color preview + click to pick & copy HEX.
            let root_move = root.clone();
            let path_move = path.to_string();
            let origin_move = ink_origin.clone();
            let img_w_f = (image_w as f32).max(1.0);
            let img_h_f = (image_h as f32).max(1.0);
            preview = preview
                .cursor(CursorStyle::Crosshair)
                .on_mouse_move(move |ev: &gpui::MouseMoveEvent, _w, cx| {
                    let (ox, oy) = origin_move.get();
                    let u = (ev.position.x.as_f32() - ox) / (img_w_f * scale_x);
                    let v = (ev.position.y.as_f32() - oy) / (img_h_f * scale_y);
                    let pos = ev.position;
                    let _ = root_move.update(cx, |root, cx| {
                        let next = root.sample_image_pixel(&path_move, u, v).map(|rgb| (rgb, pos));
                        if root.eyedropper_hover != next {
                            root.eyedropper_hover = next;
                            cx.notify();
                        }
                    });
                });

            let root_down = root.clone();
            let path_down = path.to_string();
            let origin_down = ink_origin.clone();
            preview = preview.on_mouse_down(
                MouseButton::Left,
                move |ev: &MouseDownEvent, _w, cx| {
                    let (ox, oy) = origin_down.get();
                    let u = (ev.position.x.as_f32() - ox) / (img_w_f * scale_x);
                    let v = (ev.position.y.as_f32() - oy) / (img_h_f * scale_y);
                    let _ = root_down.update(cx, |root, cx| {
                        if let Some(rgb) = root.sample_image_pixel(&path_down, u, v) {
                            root.pick_eyedropper_color(rgb, cx);
                        }
                    });
                    cx.stop_propagation();
                },
            );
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
        let y = raw_y.clamp(8.0, max_y);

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
            .rounded(px(crate::theme::RADIUS_LG))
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

    /// Dropdown-styled right-click context menu for PDF sidebar pages,
    /// matching `render_image_context_menu` identically.
    pub(super) fn render_pdf_page_context_menu(
        &self,
        root: WeakEntity<RootView>,
        window: &mut Window,
        cx: &App,
    ) -> Option<AnyElement> {
        let (path, target_slot, raw_x, raw_y) = self.pdf_page_context_menu.as_ref()?;
        let doc = self.pdf_docs.get(path)?;
        let t = *crate::theme::active(cx);
        let is_dark = crate::theme::mode(cx) == crate::theme::ThemeMode::Dark;
        let delete_red = if is_dark { 0xff5555ff_u32 } else { 0xc81e1eff_u32 };
        let progress = self.pdf_page_context_menu_progress.clamp(0.0, 1.0);

        let on_page = target_slot.is_some();
        let len = doc.page_order.len();
        let selected_count = doc.selected_pages.len().max(1);
        let plural = selected_count > 1;
        let min_sel = doc.selected_pages.iter().next().copied().unwrap_or(doc.active_page);
        let max_sel = doc
            .selected_pages
            .iter()
            .next_back()
            .copied()
            .unwrap_or(doc.active_page);
        let can_move_up = len > 1 && min_sel > 0;
        let can_move_down = len > 1 && max_sel + 1 < len;
        let can_delete = len > selected_count;
        let clip_count = self
            .pdf_page_clipboard
            .as_ref()
            .map(|c| c.src_pages.len())
            .unwrap_or(0);
        let has_clipboard = clip_count > 0;

        const MENU_W: f32 = 192.0;
        let row_count = if on_page {
            if has_clipboard { 6 } else { 5 }
        } else {
            2
        };
        let menu_h = row_count as f32 * 28.0 + 18.0;
        let vp = window.viewport_size();
        let max_x = (vp.width.as_f32() - MENU_W - 8.0).max(8.0);
        let max_y = (vp.height.as_f32() - menu_h - 8.0).max(8.0);
        let x = raw_x.clamp(8.0, max_x);
        let y = raw_y.clamp(8.0, max_y);

        let root_bg_left = root.clone();
        let root_bg_right = root.clone();
        let root_up = root.clone();
        let root_down = root.clone();
        let root_copy = root.clone();
        let root_paste = root.clone();
        let root_dup = root.clone();
        let root_del = root.clone();
        let root_sel_all = root.clone();

        let item = |id: &'static str,
                    icon: &'static [u8],
                    label: &'static str,
                    enabled: bool,
                    destructive: bool,
                    on_click: Box<dyn Fn(&mut Window, &mut App)>| {
            let fg = if enabled { t.text_primary } else { t.text_muted };
            div()
                .id(id)
                .group(id)
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.))
                .h(px(26.))
                .px(px(8.))
                .rounded(px(8.))
                .text_sm()
                .font_weight(FontWeight(450.0))
                .text_color(rgba(fg))
                .when(enabled, |d| {
                    d.cursor_pointer()
                        .hover(move |s| {
                            let s = s.bg(rgba(t.bg_hover));
                            if destructive {
                                s.text_color(rgba(delete_red))
                            } else {
                                s
                            }
                        })
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            on_click(window, cx);
                            cx.stop_propagation();
                        })
                })
                .when(!enabled, |d| d.opacity(0.45))
                .child(
                    svg()
                        .data(icon)
                        .w(px(15.))
                        .h(px(15.))
                        .flex_shrink_0()
                        .text_color(rgba(fg))
                        .when(enabled && destructive, |s| {
                            s.group_hover(id, move |st| st.text_color(rgba(delete_red)))
                        }),
                )
                .child(label)
        };

        let divider = || {
            div()
                .h(px(1.))
                .mx(px(6.))
                .my(px(2.))
                .bg(rgba(t.border_subtle))
        };

        let mut panel = div()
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
            .rounded(px(crate::theme::RADIUS_LG))
            .shadow(vec![t.shadow_lg()])
            .opacity(progress)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation());

        if on_page {
            panel = panel
                .child(item(
                    "pdf-ctx-move-up",
                    ICON_PDF_MOVE_UP,
                    if plural { "Move Pages Up" } else { "Move Page Up" },
                    can_move_up,
                    false,
                    Box::new(move |_, cx| {
                        let _ = root_up.update(cx, |root, cx| root.move_selected_pdf_pages(-1, cx));
                    }),
                ))
                .child(item(
                    "pdf-ctx-move-down",
                    ICON_PDF_MOVE_DOWN,
                    if plural { "Move Pages Down" } else { "Move Page Down" },
                    can_move_down,
                    false,
                    Box::new(move |_, cx| {
                        let _ = root_down.update(cx, |root, cx| root.move_selected_pdf_pages(1, cx));
                    }),
                ))
                .child(divider())
                .child(item(
                    "pdf-ctx-copy",
                    ICON_PDF_COPY,
                    if plural { "Copy Pages" } else { "Copy Page" },
                    true,
                    false,
                    Box::new(move |_, cx| {
                        let _ = root_copy.update(cx, |root, cx| root.copy_selected_pdf_pages(cx));
                    }),
                ));

            if has_clipboard {
                panel = panel.child(item(
                    "pdf-ctx-paste",
                    ICON_PDF_PASTE,
                    if clip_count > 1 { "Paste Pages" } else { "Paste Page" },
                    true,
                    false,
                    Box::new(move |_, cx| {
                        let _ = root_paste.update(cx, |root, cx| root.paste_pdf_pages(cx));
                    }),
                ));
            }

            panel = panel
                .child(item(
                    "pdf-ctx-duplicate",
                    ICON_PDF_DUPLICATE,
                    if plural { "Duplicate Pages" } else { "Duplicate Page" },
                    true,
                    false,
                    Box::new(move |_, cx| {
                        let _ = root_dup.update(cx, |root, cx| root.duplicate_selected_pdf_pages(cx));
                    }),
                ))
                .child(divider())
                .child(item(
                    "pdf-ctx-delete",
                    ICON_PDF_DELETE,
                    if plural { "Delete Pages" } else { "Delete Page" },
                    can_delete,
                    true,
                    Box::new(move |_, cx| {
                        let _ = root_del.update(cx, |root, cx| root.delete_selected_pdf_pages(cx));
                    }),
                ));
        } else {
            panel = panel
                .child(item(
                    "pdf-ctx-paste-bg",
                    ICON_PDF_PASTE,
                    if clip_count > 1 { "Paste Pages" } else { "Paste Page" },
                    has_clipboard,
                    false,
                    Box::new(move |_, cx| {
                        let _ = root_paste.update(cx, |root, cx| root.paste_pdf_pages(cx));
                    }),
                ))
                .child(item(
                    "pdf-ctx-select-all",
                    ICON_PDF_DUPLICATE,
                    "Select All Pages",
                    len > 0,
                    false,
                    Box::new(move |_, cx| {
                        let _ = root_sel_all.update(cx, |root, cx| root.select_all_pdf_pages(cx));
                    }),
                ));
        }

        Some(
            div()
                .absolute()
                .top(px(0.))
                .bottom(px(0.))
                .left(px(0.))
                .right(px(0.))
                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    let _ = root_bg_left.update(cx, |root, cx| {
                        root.pdf_page_context_menu = None;
                        cx.notify();
                    });
                })
                .on_mouse_down(MouseButton::Right, move |_, _, cx| {
                    let _ = root_bg_right.update(cx, |root, cx| {
                        root.pdf_page_context_menu = None;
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
                        .bg(rgba(t.accent)),
                )
                .child(
                    div()
                        .absolute()
                        .left(px(v_left))
                        .top(px(v_top))
                        .w(px(THICK))
                        .h(px(ARM))
                        .rounded(px(1.))
                        .bg(rgba(t.accent)),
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
                                .bg(rgba(t.accent)),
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
                                .bg(rgba(t.accent)),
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
                                .bg(rgba(t.accent)),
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
                                .bg(rgba(t.accent)),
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
                                .border_color(rgba(t.border_strong))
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
                                .border_color(rgba(t.border_strong))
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

    // ----- Camera Raw live adjustments -----

    pub(super) fn ensure_image_proxy(&mut self, path: &str, cx: &mut Context<Self>) {
        if self.image_proxies.contains_key(path) || self.image_proxy_loading.contains(path) {
            return;
        }
        self.image_proxy_loading.insert(path.to_string());
        let key = path.to_string();
        cx.spawn(async move |this, cx| {
            let load_path = key.clone();
            let proxy = cx
                .background_executor()
                .spawn(async move { load_image_proxy(&load_path) })
                .await;
            let _ = this.update(cx, |root, cx| {
                root.image_proxy_loading.remove(&key);
                if let Some(proxy) = proxy {
                    root.image_proxies.insert(key.clone(), proxy);
                    root.schedule_adjusted_image_preview(&key, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Schedule an off-thread Camera Raw proxy render, coalescing rapid slider
    /// drags so at most one background render is in flight per image and the UI
    /// thread stays 100% responsive.
    fn schedule_adjusted_image_preview(&mut self, path: &str, cx: &mut Context<Self>) {
        let adj = self
            .image_adjustments
            .get(path)
            .copied()
            .unwrap_or_default();
        if adj.is_identity() {
            self.image_raw_render_dirty.remove(path);
            if let Some(old) = self.image_adjusted_previews.remove(path) {
                self.image_evicted_previews.push(old);
            }
            return;
        }
        let Some(proxy) = self.image_proxies.get(path).cloned() else {
            return;
        };
        if self.image_raw_render_in_flight.contains(path) {
            self.image_raw_render_dirty.insert(path.to_string());
            return;
        }
        self.image_raw_render_in_flight.insert(path.to_string());
        self.image_raw_render_dirty.remove(path);
        let key = path.to_string();
        cx.spawn(async move |this, cx| {
            let rendered = cx
                .background_executor()
                .spawn(async move { render_adjusted_image_preview(&proxy, &adj) })
                .await;
            let _ = this.update(cx, |root, cx| {
                root.image_raw_render_in_flight.remove(&key);
                let still_non_identity = root
                    .image_adjustments
                    .get(&key)
                    .is_some_and(|a| !a.is_identity());
                if still_non_identity {
                    if let Some(img) = rendered {
                        if let Some(old) = root.image_adjusted_previews.insert(key.clone(), img) {
                            root.image_evicted_previews.push(old);
                        }
                    }
                }
                if root.image_raw_render_dirty.remove(&key) && still_non_identity {
                    root.schedule_adjusted_image_preview(&key, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn sync_image_raw_dirty(&mut self, path: &str) {
        let has_raw = self
            .image_adjustments
            .get(path)
            .is_some_and(|a| !a.is_identity());
        let has_strokes = self
            .image_strokes
            .get(path)
            .is_some_and(|s| !s.is_empty());
        let is_dirty = has_raw || has_strokes;
        let tab_ids: Vec<usize> = self
            .tabs
            .iter()
            .filter(|t| t.path.as_deref() == Some(path))
            .map(|t| t.id)
            .collect();
        for id in tab_ids {
            if is_dirty {
                self.dirty_tabs.insert(id);
            } else {
                self.dirty_tabs.remove(&id);
            }
        }
    }

    pub(crate) fn set_raw_slider_value(
        &mut self,
        path: &str,
        field: RawSliderField,
        value: f32,
        cx: &mut Context<Self>,
    ) {
        let entry = self
            .image_adjustments
            .entry(path.to_string())
            .or_insert_with(ImageAdjustments::default);
        let snapped = if value.abs() < 0.015 { 0.0 } else { value.clamp(-1.0, 1.0) };
        if (entry.get(field) - snapped).abs() < 0.0005 {
            return;
        }
        entry.set(field, snapped);
        self.ensure_image_proxy(path, cx);
        self.schedule_adjusted_image_preview(path, cx);
        self.sync_image_raw_dirty(path);
        cx.notify();
    }

    pub(crate) fn begin_raw_slider_drag(
        &mut self,
        path: String,
        field: RawSliderField,
        pointer_x: f32,
        cx: &mut Context<Self>,
    ) {
        if self.raw_slider_editing.is_some() {
            self.commit_raw_slider_edit(cx);
        }
        const TRACK_INSET: f32 = 2.5;
        const MIN_FILL_W: f32 = 10.0;
        let (box_left, box_w) = self
            .raw_slider_bounds
            .borrow()
            .get(&field)
            .copied()
            .unwrap_or((12.0, 180.0));
        let inner_w = (box_w - TRACK_INSET * 2.0).max(MIN_FILL_W + 1.0);
        let left_x = box_left + TRACK_INSET + MIN_FILL_W * 0.5;
        let travel = (inner_w - MIN_FILL_W).max(1.0);
        let norm = (((pointer_x - left_x) / travel).clamp(0.0, 1.0)) * 2.0 - 1.0;
        self.raw_slider_drag = Some((path.clone(), field, left_x, travel));
        self.set_raw_slider_value(&path, field, norm, cx);
    }

    pub(crate) fn update_raw_slider_drag(
        &mut self,
        pointer_x: f32,
        left_pressed: bool,
        cx: &mut Context<Self>,
    ) {
        if !left_pressed {
            self.raw_slider_drag = None;
            return;
        }
        let Some((path, field, left_x, travel)) = self.raw_slider_drag.clone() else {
            return;
        };
        let norm = (((pointer_x - left_x) / travel.max(1.0)).clamp(0.0, 1.0)) * 2.0 - 1.0;
        self.set_raw_slider_value(&path, field, norm, cx);
    }

    pub(crate) fn end_raw_slider_drag(&mut self) {
        self.raw_slider_drag = None;
    }

    pub(crate) fn reset_image_adjustments(&mut self, path: &str, cx: &mut Context<Self>) {
        self.raw_slider_editing = None;
        self.image_adjustments.remove(path);
        if let Some(old) = self.image_adjusted_previews.remove(path) {
            self.image_evicted_previews.push(old);
        }
        self.sync_image_raw_dirty(path);
        cx.notify();
    }

    pub(crate) fn begin_raw_slider_edit(
        &mut self,
        path: String,
        field: RawSliderField,
        cx: &mut Context<Self>,
    ) {
        if let Some((ref cur_path, cur_field, _, _)) = self.raw_slider_editing {
            if cur_path == &path && cur_field == field {
                return;
            }
            self.commit_raw_slider_edit(cx);
        }
        self.raw_slider_drag = None;
        let val = self
            .image_adjustments
            .get(&path)
            .map(|a| a.get(field))
            .unwrap_or(0.0);
        let initial = field.format_value(val);
        self.raw_slider_editing = Some((path, field, initial, true));
        cx.notify();
    }

    pub(crate) fn commit_raw_slider_edit(&mut self, cx: &mut Context<Self>) {
        let Some((path, field, draft, _)) = self.raw_slider_editing.take() else {
            return;
        };
        let trimmed = draft.trim();
        if let Ok(parsed) = trimmed.parse::<f32>() {
            let norm = if matches!(field, RawSliderField::Exposure) {
                (parsed / 2.0).clamp(-1.0, 1.0)
            } else {
                (parsed / 100.0).clamp(-1.0, 1.0)
            };
            self.set_raw_slider_value(&path, field, norm, cx);
        } else {
            cx.notify();
        }
    }

    pub(crate) fn cancel_raw_slider_edit(&mut self, cx: &mut Context<Self>) {
        self.raw_slider_editing = None;
        cx.notify();
    }

    pub(crate) fn step_raw_slider_edit(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some((path, cur_field, _, _)) = self.raw_slider_editing.clone() else {
            return;
        };
        self.commit_raw_slider_edit(cx);
        const ALL: [RawSliderField; 10] = [
            RawSliderField::Brightness,
            RawSliderField::Exposure,
            RawSliderField::Contrast,
            RawSliderField::Highlights,
            RawSliderField::Shadows,
            RawSliderField::Vignette,
            RawSliderField::Saturation,
            RawSliderField::Vibrance,
            RawSliderField::Temperature,
            RawSliderField::Tint,
        ];
        if let Some(pos) = ALL.iter().position(|&f| f == cur_field) {
            let next = (pos as isize + delta).rem_euclid(ALL.len() as isize) as usize;
            self.begin_raw_slider_edit(path, ALL[next], cx);
        }
    }
}
