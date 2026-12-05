//! Left/right docks: free-docking panel containers with drag resizing.
//! Content never reflows when a dock shrinks — it simply crops, like Zed.
//! The resize handle is an invisible overlay straddling the dock's inner
//! edge, so the tab bar meets the dock with no gap.

use gpui::{
    AnyElement, App, Bounds, CursorStyle, ImageSource, MouseButton, MouseDownEvent, ObjectFit,
    PathBuilder, WeakEntity, canvas, div, img, point, prelude::*, px, rgba, svg,
};

use super::actions::OpenFolder;
use super::media_io::{ImageAdjustments, RawSliderField};
use super::panels::{
    DockSide, ICON_BOOKMARKS, ICON_BOOKMARKS_EMPTY, ICON_CAMERA_RAW, ICON_COLOR_PALETTE,
    ICON_FILES, ICON_HISTORY, ICON_HISTORY_EMPTY, ICON_UNBOOKMARK, PanelKind,
};
use super::root::{ProjectEntry, RootView};
use super::syntax::is_code_path;
use super::tooltip::render_anchored_tooltip;
use crate::theme::{FONT_PLAYFUL, ThemeMode, WEIGHT_MEDIUM, lerp_rgb, rem, with_alpha};

pub const DOCK_DEFAULT_WIDTH: f32 = 240.0;
pub const DOCK_HANDLE_WIDTH: f32 = 10.0;

const TREE_ROW_H: f32 = 26.0;
const TREE_BASE_X: f32 = 10.0;
const TREE_STEP_X: f32 = 16.0;

const ICON_HISTORY_ADD: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24">
	<path d="M0 0h24v24H0z" fill="none" />
	<path fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.5" d="M12.001 4.001v16m8-8h-16" />
</svg>"#;

const ICON_HISTORY_RENAME: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24">
	<path d="M0 0h24v24H0z" fill="none" />
	<path fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.5" d="M9.5 8.5h-2A2.5 2.5 0 0 0 5 11v2a2.5 2.5 0 0 0 2.5 2.5h2m7-7A2.5 2.5 0 0 1 19 11v2a2.5 2.5 0 0 1-2.5 2.5M11 5h.5A1.5 1.5 0 0 1 13 6.5A1.5 1.5 0 0 1 14.5 5h.5m-4 14h.5a1.5 1.5 0 0 0 1.5-1.5a1.5 1.5 0 0 0 1.5 1.5h.5M13 6.5v11" />
</svg>"#;

const ICON_CHEVRON_RIGHT: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24">
	<path d="M0 0h24v24H0z" fill="none" />
	<path fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.5" d="M9 18s6-4.419 6-6s-6-6-6-6" />
</svg>"#;

// Exact 90° clockwise rotation of ICON_CHEVRON_RIGHT around (12, 12).
const ICON_CHEVRON_DOWN: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24">
	<path d="M0 0h24v24H0z" fill="none" />
	<path fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.5" d="M6 9s4.419 6 6 6s6-6 6-6" />
</svg>"#;

const ICON_FOLDER: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24">
	<path d="M0 0h24v24H0z" fill="none" />
	<path fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.5" d="M13.666 6.494H16c2.828 0 4.243 0 5.121.88c.879.878.879 2.292.879 5.12V14.5c0 2.828 0 4.243-.879 5.121c-.878.879-2.293.879-5.121.879H8c-2.828 0-4.243 0-5.121-.879C2 18.743 2 17.328 2 14.5V8.992c0-2.338 0-3.507.616-4.313a3 3 0 0 1 .563-.563C3.985 3.5 5.154 3.5 7.492 3.5c.674 0 1.012 0 1.322.104q.125.043.245.101c.293.145.533.382 1.012.857l.777.772c.577.573.866.859 1.232 1.01c.366.15.772.15 1.586.15" />
</svg>"#;

const ICON_FILE_CODE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24">
	<path d="M0 0h24v24H0z" fill="none" />
	<g fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.5">
		<path d="M20 15.006V10.66c0-.818 0-1.227-.152-1.595s-.441-.657-1.02-1.235l-4.736-4.739c-.499-.499-.748-.748-1.058-.896a2 2 0 0 0-.197-.082C12.514 2 12.161 2 11.456 2c-3.245 0-4.868 0-5.967.886a4 4 0 0 0-.603.604C4 4.59 4 6.213 4 9.46v4.545c0 3.773 0 5.66 1.172 6.832C6.115 21.78 7.52 21.964 10 22m3-19.5V3c0 2.83 0 4.245.879 5.124c.878.879 2.293.879 5.121.879h.5" />
		<path d="m14.327 22l-1.211-1.086c-.744-.667-1.116-1-1.116-1.414s.372-.747 1.116-1.414L14.326 17m3.347 5l1.212-1.086c.743-.667 1.115-1 1.115-1.414s-.372-.747-1.116-1.414L17.675 17" />
	</g>
</svg>"#;

const ICON_FILE_TEXT: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24">
	<path d="M0 0h24v24H0z" fill="none" />
	<path fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.5" d="M8 18h8m-8-4h8m-8-4h2m3-7.5V3c0 2.828 0 4.243.879 5.121C14.757 9 16.172 9 19 9h.5m.5 1.657V14c0 3.771 0 5.657-1.172 6.828S15.771 22 12 22s-5.657 0-6.828-1.172S4 17.771 4 14V9.456c0-3.245 0-4.868.886-5.967a4 4 0 0 1 .603-.603C6.59 2 8.211 2 11.456 2c.705 0 1.058 0 1.381.114q.1.036.197.082c.31.148.559.397 1.058.896l4.736 4.736c.579.578.867.868 1.02 1.235c.152.368.152.776.152 1.594" />
</svg>"#;

const ICON_FILE_IMAGE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24">
	<path d="M0 0h24v24H0z" fill="none" />
	<g fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.5">
		<circle cx="9.5" cy="12.5" r="1.5" />
		<path d="m7.5 21.5l6.793-6.793a2.414 2.414 0 0 1 3.414 0l2.107 2.107" />
		<path d="M13 2.5V3c0 2.828 0 4.243.879 5.121C14.757 9 16.172 9 19 9h.5m.5 1.657V14c0 3.771 0 5.657-1.172 6.828S15.771 22 12 22s-5.657 0-6.828-1.172S4 17.771 4 14V9.456c0-3.245 0-4.868.886-5.967a4 4 0 0 1 .603-.603C6.59 2 8.211 2 11.456 2c.705 0 1.058 0 1.381.114q.1.036.197.082c.31.148.559.397 1.058.896l4.736 4.736c.579.578.867.868 1.02 1.235c.152.368.152.776.152 1.594" />
	</g>
</svg>"#;

const ICON_FILE_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24">
	<path d="M0 0h24v24H0z" fill="none" />
	<path fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.5" d="M20 13v-2.343c0-.818 0-1.226-.152-1.594c-.152-.367-.441-.657-1.02-1.235l-4.736-4.736c-.499-.499-.748-.748-1.058-.896a2 2 0 0 0-.197-.082C12.514 2 12.161 2 11.456 2c-3.245 0-4.868 0-5.967.886a4 4 0 0 0-.603.603C4 4.59 4 6.211 4 9.456V13m9-10.5V3c0 2.828 0 4.243.879 5.121C14.757 9 16.172 9 19 9h.5M7 16H5a1 1 0 0 0-1 1v1a1 1 0 0 0 1 1h1a1 1 0 0 1 1 1v1a1 1 0 0 1-1 1H4m10-6l-1.92 5.763a.347.347 0 0 1-.66 0L9.5 16M20 17a1 1 0 0 0-1-1h-1.5a1 1 0 0 0-1 1v4a1 1 0 0 0 1 1H19a1 1 0 0 0 1-1v-1.5h-1" />
</svg>"#;

const ICON_FILE_VIDEO: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24">
	<path d="M0 0h24v24H0z" fill="none" />
	<g fill="none" stroke="currentColor" stroke-linejoin="round" stroke-width="1.5">
		<path stroke-linecap="round" d="M19 14.005v-3.344c0-.818 0-1.227-.152-1.595s-.441-.657-1.02-1.235l-4.736-4.739c-.499-.499-.748-.748-1.058-.896a2 2 0 0 0-.197-.082C11.514 2 11.161 2 10.456 2c-3.245 0-4.868 0-5.967.886a4 4 0 0 0-.603.604C3 4.59 3 6.213 3 9.46v4.545c0 3.773 0 5.66 1.172 6.832C5.115 21.78 6.52 21.964 9 22m3-19.5V3c0 2.83 0 4.245.879 5.124c.878.879 2.293.879 5.121.879h.5" />
		<path d="m18 19.5l1.445.963c.685.457 1.027.685 1.29.544c.265-.142.265-.553.265-1.376V18.37c0-.823 0-1.234-.264-1.376c-.264-.14-.606.087-1.29.544L18 18.5m0 1v-1m0 1c0 .935 0 1.402-.201 1.75a1.5 1.5 0 0 1-.549.549c-.348.201-.815.201-1.75.201H15c-1.414 0-2.121 0-2.56-.44C12 21.122 12 20.415 12 19s0-2.121.44-2.56C12.878 16 13.585 16 15 16h.5c.935 0 1.402 0 1.75.201a1.5 1.5 0 0 1 .549.549c.201.348.201.815.201 1.75" />
	</g>
</svg>"#;

const ICON_FILE_PDF: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24">
	<path d="M0 0h24v24H0z" fill="none" />
	<path fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.5" d="M20 13v-2.343c0-.818 0-1.226-.152-1.594c-.152-.367-.441-.657-1.02-1.235l-4.736-4.736c-.499-.499-.748-.748-1.058-.896a2 2 0 0 0-.197-.082C12.514 2 12.161 2 11.456 2c-3.245 0-4.868 0-5.967.886a4 4 0 0 0-.603.603C4 4.59 4 6.211 4 9.456V13m9-10.5V3c0 2.828 0 4.243.879 5.121C14.757 9 16.172 9 19 9h.5m.25 7h-2.5a1 1 0 0 0-1 1v2m0 0v3m0-3h3m-15 3v-2.5m0 0V16H6a1.75 1.75 0 1 1 0 3.5zm6-3.5h1.5a2 2 0 0 1 2 2v2a2 2 0 0 1-2 2h-1.5z" />
</svg>"#;

const ICON_FILE_AUDIO: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24">
	<path d="M0 0h24v24H0z" fill="none" />
	<g fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.5">
		<path d="M20 11s0-1.57-.152-1.937s-.441-.657-1.02-1.235l-4.736-4.736c-.499-.499-.748-.748-1.058-.896a2 2 0 0 0-.197-.082C12.514 2 12.161 2 11.456 2c-3.245 0-4.868 0-5.967.886a4 4 0 0 0-.603.603C4 4.59 4 6.211 4 9.456V14c0 3.771 0 5.657 1.172 6.828S8.229 22 12 22m1-19.5V3c0 2.828 0 4.243.879 5.121C14.757 9 16.172 9 19 9h.5" />
		<path d="M20 19.407v-2.814c0-1.572 0-2.359-.54-2.554c-.54-.196-1.175.36-2.446 1.472L16.5 16h-1.496c-.943 0-1.414 0-1.707.293s-.293.764-.293 1.707s0 1.414.293 1.707s.764.293 1.707.293H16.5l.514.489c1.27 1.112 1.906 1.668 2.446 1.472s.54-.982.54-2.554" />
	</g>
</svg>"#;

/// Paper syntax palette (blue, purple, green, gold) matching `syntax.rs`
/// for color-coded folder hierarchy guide lines.
fn hierarchy_level_color(level: usize, is_dark: bool) -> u32 {
    const LIGHT_LEVELS: [u32; 4] = [
        0x5477b8ff, // blue
        0x845cadff, // purple
        0x718d67ff, // green
        0xb98922ff, // gold
    ];
    const DARK_LEVELS: [u32; 4] = [
        0x7897caff, // blue
        0xa487bdff, // purple
        0x819b76ff, // green
        0xc5a35aff, // gold
    ];
    if is_dark {
        DARK_LEVELS[level % DARK_LEVELS.len()]
    } else {
        LIGHT_LEVELS[level % LIGHT_LEVELS.len()]
    }
}

fn file_icon_for_path(path: &std::path::Path) -> &'static [u8] {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match ext.as_str() {
        "svg" => ICON_FILE_SVG,
        "pdf" => ICON_FILE_PDF,
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "tiff" | "tif" | "avif" => {
            ICON_FILE_IMAGE
        }
        "mp4" | "mov" | "mkv" | "webm" | "avi" | "m4v" | "wmv" => ICON_FILE_VIDEO,
        "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" | "opus" | "wma" => ICON_FILE_AUDIO,
        _ if is_code_path(&path.to_string_lossy()) => ICON_FILE_CODE,
        _ => ICON_FILE_TEXT,
    }
}

#[derive(IntoElement)]
pub struct DockView {
    pub root: WeakEntity<RootView>,
    pub side: DockSide,
    pub visible: PanelKind,
    pub width: f32,
    pub header: Option<AnyElement>,
    pub footer: Option<AnyElement>,
}

impl DockView {
    fn divider_id(&self) -> &'static str {
        match self.side {
            DockSide::Left => "dock-divider-left",
            DockSide::Right => "dock-divider-right",
        }
    }

    fn render_body(&self, window: &gpui::Window, cx: &mut App) -> AnyElement {
        match self.visible {
            PanelKind::Files => self.render_project(cx),
            PanelKind::Bookmarks => self.render_bookmarks(cx),
            PanelKind::History => self.render_history(cx),
            PanelKind::Info => self.render_info(cx),
            PanelKind::PdfPages => self.render_pdf_pages(window, cx),
            PanelKind::CameraRaw => self.render_camera_raw(cx),
            PanelKind::ColorPalette => self.render_color_palette(cx),
        }
    }

    fn render_color_palette(&self, cx: &mut App) -> AnyElement {
        let Some(entity) = self.root.upgrade() else {
            return div().into_any_element();
        };
        let t = *crate::theme::active(cx);
        let (
            active_path,
            active_is_image,
            eyedropper_active,
            saved_palettes,
            picked,
            copied_badge,
            renaming,
            delete_hover,
            tooltip_display,
            tooltip_progress,
        ) = {
            let s = entity.read(cx);
            let active_path = s.tabs.get(s.active_tab).and_then(|tab| tab.path.clone());
            (
                active_path,
                s.active_is_image(),
                s.image_toolbar_tool == 6,
                s.color_palettes.clone(),
                s.eyedropper_picked,
                s.palette_copied_badge.clone(),
                s.palette_renaming.clone(),
                s.palette_delete_hover.clone(),
                s.toolbar_tooltip_display,
                s.toolbar_tooltip_progress,
            )
        };
        let is_dark = crate::theme::mode(cx) == ThemeMode::Dark;
        let active_picked = if eyedropper_active { picked } else { None };

        // Build display order: active file's palette pinned to the top (even if
        // empty when viewing an image, so empty slots are ready to be stamped),
        // followed by all other saved file palettes.
        struct DisplayPalette {
            path: String,
            display_name: String,
            swatches: Vec<Option<[u8; 3]>>,
            is_active: bool,
        }
        let mut display: Vec<DisplayPalette> = Vec::new();
        if let Some(ref ap) = active_path {
            if let Some(existing) = saved_palettes.iter().find(|p| &p.path == ap) {
                display.push(DisplayPalette {
                    path: existing.path.clone(),
                    display_name: existing.display_name().to_string(),
                    swatches: existing.swatches.clone(),
                    is_active: true,
                });
            } else if active_is_image {
                let file_name = std::path::Path::new(ap)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| ap.clone());
                display.push(DisplayPalette {
                    path: ap.clone(),
                    display_name: file_name,
                    swatches: Vec::new(),
                    is_active: true,
                });
            }
        }
        for pal in &saved_palettes {
            if active_path.as_deref() == Some(pal.path.as_str()) {
                continue;
            }
            if pal.has_any_filled() {
                display.push(DisplayPalette {
                    path: pal.path.clone(),
                    display_name: pal.display_name().to_string(),
                    swatches: pal.swatches.clone(),
                    is_active: false,
                });
            }
        }

        const ICON_SWATCH_DELETE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24">
	<path d="M0 0h24v24H0z" fill="none" />
	<path fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M18 6 6 18M6 6l12 12" />
</svg>"#;

        let header = div()
            .w_full()
            .h(rem(26.))
            .flex_shrink_0()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .px(rem(10.))
            .pb(rem(4.))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(rem(5.))
                    .child(
                        svg()
                            .data(ICON_COLOR_PALETTE)
                            .w(rem(13.))
                            .h(rem(13.))
                            .flex_shrink_0()
                            .text_color(rgba(t.text_faint)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(rgba(t.text_faint))
                            .child("Color Palette"),
                    ),
            )
            .when_some(active_picked, |h, rgb| {
                let hex = super::color_names::format_hex(rgb);
                let swatch_rgba = super::color_names::rgb_to_rgba_u32(rgb);
                h.child(
                    div()
                        .h(rem(20.))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(rem(5.))
                        .pl(px(2.))
                        .pr(rem(6.))
                        .rounded(rem(6.))
                        .bg(rgba(t.bg_canvas))
                        .border_1()
                        .border_color(rgba(t.border_subtle))
                        .child(
                            div()
                                .w(rem(14.))
                                .h(rem(14.))
                                .rounded(rem(4.))
                                .flex_shrink_0()
                                .bg(rgba(swatch_rgba)),
                        )
                        .child(
                            div()
                                .pt(px(1.))
                                .font_family(crate::theme::FONT_MONO)
                                .text_size(rem(10.5))
                                .line_height(rem(12.))
                                .text_color(rgba(t.text_secondary))
                                .child(hex),
                        ),
                )
            });

        // Full-bleed edge-to-edge exact column widths: guarantees every row and
        // column aligns pixel-perfectly regardless of empty vs filled or text length.
        let sidebar_w = (self.width - 1.0).max(120.0);
        let cols = ((sidebar_w / 220.0).ceil() as usize).max(1);
        let col_w = sidebar_w / cols as f32;
        let left_col_w = (col_w * 0.8).round();
        const SWATCH_H: f32 = 72.0;

        // Shared color-name font size across all swatches so if one shrinks, all shrink together.
        // Generous line-height prevents Bagel Fat One descenders (y, g, p, q, j) from cropping.
        let inner_text_w = (col_w - 20.0).max(40.0);
        let max_char_units = display
            .iter()
            .flat_map(|pal| pal.swatches.iter().flatten())
            .map(|&rgb| {
                super::color_names::nearest_color_name(rgb)
                    .chars()
                    .map(|c| if c == ' ' { 0.35 } else { 0.63 })
                    .sum::<f32>()
            })
            .fold(1.0_f32, f32::max);
        let name_font_size = (inner_text_w / max_char_units).clamp(11.5, 17.0);
        let name_line_h = (name_font_size * 1.35).max(16.0);

        let (overlay_bg, overlay_fg, overlay_div, overlay_hov, delete_hov_bg) = if is_dark {
            (
                0x000000cc_u32,
                0xfafaf8f0_u32,
                0xffffff1a_u32,
                0xffffff1c_u32,
                0xef444440_u32,
            )
        } else {
            (
                0xffffffdc_u32,
                0x181816f2_u32,
                0x00000018_u32,
                0x00000012_u32,
                0xef44442c_u32,
            )
        };

        let mut list = div()
            .w_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap(rem(14.));

        if display.is_empty() {
            list = list.child(
                div()
                    .w_full()
                    .py(rem(28.))
                    .px(rem(12.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(rem(6.))
                    .child(
                        svg()
                            .data(ICON_COLOR_PALETTE)
                            .w(rem(30.))
                            .h(rem(30.))
                            .text_color(rgba(t.text_faint)),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(rgba(t.text_primary))
                            .text_center()
                            .child("No palettes yet"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgba(t.text_muted))
                            .text_center()
                            .child("Use the Eyedropper on an image, then click a swatch slot."),
                    ),
            );
        }

        for (pal_idx, pal) in display.into_iter().enumerate() {
            // Active image palette always shows at least 6 containers regardless of layout.
            // Inactive palettes only show their filled swatches.
            let (slots, total_slots): (Vec<Option<[u8; 3]>>, usize) =
                if pal.is_active && active_is_image {
                    let count = pal.swatches.len().max(6);
                    let mut s = pal.swatches.clone();
                    if s.len() < count {
                        s.resize(count, None);
                    }
                    (s, count)
                } else {
                    let filled: Vec<Option<[u8; 3]>> = pal
                        .swatches
                        .iter()
                        .copied()
                        .filter(|c| c.is_some())
                        .collect();
                    let count = filled.len();
                    (filled, count)
                };
            if total_slots == 0 {
                continue;
            }
            let num_rows = (total_slots + cols - 1) / cols;
            let can_delete_empty = pal.is_active && active_is_image && total_slots > 6;

            let mut grid = div().w_full().flex().flex_col().gap(px(0.));
            for row_i in 0..num_rows {
                let mut row_el = div().w_full().flex().flex_row().gap(px(0.));
                for col_i in 0..cols {
                    let slot_idx = row_i * cols + col_i;
                    if slot_idx >= total_slots {
                        row_el = row_el.child(
                            div()
                                .w(px(col_w))
                                .flex_shrink_0()
                                .h(rem(SWATCH_H)),
                        );
                        continue;
                    }

                    if let Some(rgb) = slots[slot_idx] {
                        // Filled swatch: NO border, solid color fill, playful font name + hex
                        // in the bottom-left, full-swatch fade overlay on hover.
                        let name = super::color_names::nearest_color_name(rgb);
                        let hex = super::color_names::format_hex(rgb);
                        let swatch_rgba = super::color_names::rgb_to_rgba_u32(rgb);
                        let (title_fg, hex_fg, _, _) =
                            super::color_names::swatch_text_colors(rgb);

                        let can_restamp =
                            pal.is_active && active_is_image && active_picked.is_some();
                        let show_copy_overlay = active_picked.is_none();
                        let fade_key = format!("swatch-hov-{}-{}", pal.path, slot_idx);
                        let restamp_fade_key =
                            format!("swatch-restamp-{}-{}", pal.path, slot_idx);
                        let hov_k = if show_copy_overlay {
                            entity.read(cx).fade(&fade_key)
                        } else {
                            0.0
                        };
                        let restamp_hov_k = if can_restamp {
                            entity.read(cx).fade(&restamp_fade_key)
                        } else {
                            0.0
                        };
                        let del_hovered = show_copy_overlay
                            && delete_hover
                                .as_ref()
                                .is_some_and(|(p, i)| p == &pal.path && *i == slot_idx);

                        let root_hov = self.root.clone();
                        let path_hov = pal.path.clone();
                        let fade_key_hov = fade_key.clone();

                        let copy_row = |fmt: &'static str, label: &'static str, has_bottom_border: bool| {
                            let root_cp = self.root.clone();
                            let path_cp = pal.path.clone();
                            let is_copied = copied_badge.as_ref().is_some_and(|(p, i, f)| {
                                p == &pal.path && *i == slot_idx && *f == fmt
                            });
                            div()
                                .id(format!("swatch-copy-{pal_idx}-{slot_idx}-{fmt}"))
                                .w_full()
                                .flex_1()
                                .flex()
                                .items_center()
                                .px(rem(10.))
                                .cursor_pointer()
                                .text_size(rem(11.))
                                .line_height(rem(13.))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(rgba(overlay_fg))
                                .when(has_bottom_border, |d| {
                                    d.border_b_1().border_color(rgba(overlay_div))
                                })
                                .hover(move |s| s.bg(rgba(overlay_hov)))
                                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                    let _ = root_cp.update(cx, |root, cx| {
                                        root.copy_palette_swatch(&path_cp, slot_idx, rgb, fmt, cx);
                                    });
                                    cx.stop_propagation();
                                })
                                .child(if is_copied { "Copied!" } else { label })
                        };

                        let root_rm = self.root.clone();
                        let path_rm = pal.path.clone();
                        let root_del_hov = self.root.clone();
                        let path_del_hov = pal.path.clone();
                        let show_del_tip = del_hovered
                            && tooltip_display == Some("palette-swatch-clear")
                            && tooltip_progress > 0.005;
                        let delete_col = div()
                            .id(format!("swatch-rm-{pal_idx}-{slot_idx}"))
                            .relative()
                            .flex_1()
                            .h_full()
                            .border_l_1()
                            .border_color(rgba(overlay_div))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(rgba(delete_hov_bg)))
                            .on_hover(move |hov, _, cx| {
                                let _ = root_del_hov.update(cx, |root, cx| {
                                    if *hov {
                                        root.palette_delete_hover =
                                            Some((path_del_hov.clone(), slot_idx));
                                        root.set_toolbar_tooltip_hover(
                                            Some("palette-swatch-clear"),
                                            cx,
                                        );
                                    } else if root.palette_delete_hover.as_ref()
                                        == Some(&(path_del_hov.clone(), slot_idx))
                                    {
                                        root.palette_delete_hover = None;
                                        root.clear_toolbar_tooltip_hover(
                                            "palette-swatch-clear",
                                            cx,
                                        );
                                    }
                                    cx.notify();
                                });
                            })
                            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                let _ = root_rm.update(cx, |root, cx| {
                                    root.palette_delete_hover = None;
                                    root.dismiss_toolbar_tooltip("palette-swatch-clear", cx);
                                    root.remove_palette_swatch(&path_rm, slot_idx, cx);
                                });
                                cx.stop_propagation();
                            })
                            .child(
                                svg()
                                    .data(ICON_SWATCH_DELETE)
                                    .w(rem(13.))
                                    .h(rem(13.))
                                    .text_color(rgba(overlay_fg)),
                            )
                            .when(show_del_tip, |d| {
                                d.child(render_anchored_tooltip(
                                    "Clear Swatch",
                                    None,
                                    tooltip_progress,
                                    &t,
                                ))
                            });

                        let root_stamp = self.root.clone();
                        let path_stamp = pal.path.clone();
                        let root_restamp_hov = self.root.clone();
                        let restamp_fade_key_hov = restamp_fade_key.clone();
                        let cell = div()
                            .id(format!("palette-swatch-{pal_idx}-{slot_idx}"))
                            .relative()
                            .w(px(col_w))
                            .flex_shrink_0()
                            .h(rem(SWATCH_H))
                            .bg(rgba(swatch_rgba))
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .justify_end()
                            .items_start()
                            .px(rem(10.))
                            .py(rem(7.))
                            .when(can_restamp, |d| {
                                d.cursor_pointer()
                                    .on_hover(move |hov, _, cx| {
                                        let _ = root_restamp_hov.update(cx, |root, cx| {
                                            root.animate_fade(
                                                &restamp_fade_key_hov,
                                                if *hov { 1.0 } else { 0.0 },
                                                cx,
                                            );
                                        });
                                    })
                                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                        let _ = root_stamp.update(cx, |root, cx| {
                                            root.stamp_palette_swatch(&path_stamp, slot_idx, cx);
                                        });
                                        cx.stop_propagation();
                                    })
                            })
                            .when(show_copy_overlay, |d| {
                                d.on_hover(move |hov, _, cx| {
                                    let _ = root_hov.update(cx, |root, cx| {
                                        root.animate_fade(
                                            &fade_key_hov,
                                            if *hov { 1.0 } else { 0.0 },
                                            cx,
                                        );
                                        if *hov {
                                            root.palette_hovered_swatch =
                                                Some((path_hov.clone(), slot_idx));
                                        } else {
                                            if root.palette_hovered_swatch.as_ref()
                                                == Some(&(path_hov.clone(), slot_idx))
                                            {
                                                root.palette_hovered_swatch = None;
                                            }
                                            if root.palette_delete_hover.as_ref()
                                                == Some(&(path_hov.clone(), slot_idx))
                                            {
                                                root.palette_delete_hover = None;
                                                root.clear_toolbar_tooltip_hover(
                                                    "palette-swatch-clear",
                                                    cx,
                                                );
                                            }
                                        }
                                        cx.notify();
                                    });
                                })
                            })
                            .child(
                                div()
                                    .w_full()
                                    .min_w(px(0.))
                                    .overflow_x_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .font_family(FONT_PLAYFUL)
                                    .text_size(rem(name_font_size))
                                    .line_height(rem(name_line_h))
                                    .text_color(rgba(title_fg))
                                    .child(name),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .min_w(px(0.))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .font_family(crate::theme::FONT_MONO)
                                    .text_size(rem(11.))
                                    .line_height(rem(14.))
                                    .text_color(rgba(hex_fg))
                                    .child(hex),
                            )
                            .when(restamp_hov_k > 0.01, |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .bg(rgba(0x00000024))
                                        .opacity(restamp_hov_k),
                                )
                            })
                            .when(hov_k > 0.01, |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .bg(rgba(overlay_bg))
                                        .opacity(hov_k)
                                        .flex()
                                        .flex_row()
                                        .child(
                                            div()
                                                .w(px(left_col_w))
                                                .flex_shrink_0()
                                                .h_full()
                                                .flex()
                                                .flex_col()
                                                .child(copy_row("HEX", "Copy Hex", true))
                                                .child(copy_row("OKLCH", "Copy OKLCH", true))
                                                .child(copy_row("RGB", "Copy RGB", false)),
                                        )
                                        .child(delete_col),
                                )
                            });

                        row_el = row_el.child(cell);
                    } else {
                        // Empty swatch container: bg_sunken, with 2px bg_canvas border ONLY
                        // on edges shared with another empty container (never against filled).
                        let above_is_empty = row_i > 0
                            && slots
                                .get((row_i - 1) * cols + col_i)
                                .copied()
                                .flatten()
                                .is_none();
                        let left_is_empty = col_i > 0
                            && slots
                                .get(row_i * cols + (col_i - 1))
                                .copied()
                                .flatten()
                                .is_none();
                        let can_stamp = pal.is_active && active_is_image && active_picked.is_some();
                        let show_empty_delete = can_delete_empty && !can_stamp;
                        let empty_fade_key = format!("swatch-empty-del-{}-{}", pal.path, slot_idx);
                        let empty_hov_k = if show_empty_delete {
                            entity.read(cx).fade(&empty_fade_key)
                        } else {
                            0.0
                        };
                        let empty_del_hovered = show_empty_delete
                            && delete_hover
                                .as_ref()
                                .is_some_and(|(p, i)| p == &pal.path && *i == slot_idx);
                        let show_empty_del_tip = empty_del_hovered
                            && tooltip_display == Some("palette-swatch-remove")
                            && tooltip_progress > 0.005;

                        let root_stamp = self.root.clone();
                        let path_stamp = pal.path.clone();

                        let mut cell = div()
                            .id(format!("palette-empty-{pal_idx}-{slot_idx}"))
                            .relative()
                            .w(px(col_w))
                            .flex_shrink_0()
                            .h(rem(SWATCH_H))
                            .bg(rgba(t.bg_sunken))
                            .border_color(rgba(t.bg_canvas))
                            .when(above_is_empty, |d| d.border_t_2())
                            .when(left_is_empty, |d| d.border_l_2());

                        if can_stamp {
                            cell = cell
                                .cursor_pointer()
                                .hover(|s| s.bg(rgba(t.bg_hover)))
                                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                    let _ = root_stamp.update(cx, |root, cx| {
                                        root.stamp_palette_swatch(&path_stamp, slot_idx, cx);
                                    });
                                    cx.stop_propagation();
                                });
                        } else if show_empty_delete {
                            let root_hov = self.root.clone();
                            let path_hov = pal.path.clone();
                            let fade_key_hov = empty_fade_key.clone();
                            let root_rm = self.root.clone();
                            let path_rm = pal.path.clone();
                            cell = cell
                                .cursor_pointer()
                                .on_hover(move |hov, _, cx| {
                                    let _ = root_hov.update(cx, |root, cx| {
                                        root.animate_fade(
                                            &fade_key_hov,
                                            if *hov { 1.0 } else { 0.0 },
                                            cx,
                                        );
                                        if *hov {
                                            root.palette_delete_hover =
                                                Some((path_hov.clone(), slot_idx));
                                            root.set_toolbar_tooltip_hover(
                                                Some("palette-swatch-remove"),
                                                cx,
                                            );
                                        } else if root.palette_delete_hover.as_ref()
                                            == Some(&(path_hov.clone(), slot_idx))
                                        {
                                            root.palette_delete_hover = None;
                                            root.clear_toolbar_tooltip_hover(
                                                "palette-swatch-remove",
                                                cx,
                                            );
                                        }
                                        cx.notify();
                                    });
                                })
                                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                    let _ = root_rm.update(cx, |root, cx| {
                                        root.palette_delete_hover = None;
                                        root.dismiss_toolbar_tooltip("palette-swatch-remove", cx);
                                        root.remove_palette_swatch(&path_rm, slot_idx, cx);
                                    });
                                    cx.stop_propagation();
                                })
                                .when(empty_hov_k > 0.01, |d| {
                                    d.child(
                                        div()
                                            .absolute()
                                            .inset_0()
                                            .bg(rgba(delete_hov_bg))
                                            .opacity(empty_hov_k)
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(
                                                svg()
                                                    .data(ICON_SWATCH_DELETE)
                                                    .w(rem(16.))
                                                    .h(rem(16.))
                                                    .text_color(rgba(overlay_fg)),
                                            ),
                                    )
                                })
                                .when(show_empty_del_tip, |d| {
                                    d.child(render_anchored_tooltip(
                                        "Remove Swatch",
                                        None,
                                        tooltip_progress,
                                        &t,
                                    ))
                                });
                        }

                        row_el = row_el.child(cell);
                    }
                }
                grid = grid.child(row_el);
            }

            let is_renaming_this = renaming
                .as_ref()
                .is_some_and(|(p, _)| p == &pal.path);
            let rename_draft = renaming
                .as_ref()
                .filter(|(p, _)| p == &pal.path)
                .map(|(_, d)| d.clone())
                .unwrap_or_default();

            let root_rename_btn = self.root.clone();
            let path_rename_btn = pal.path.clone();
            let cur_name_for_btn = pal.display_name.clone();

            let palette_header_row = div()
                .w_full()
                .px(rem(10.))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(rem(6.))
                .child(if is_renaming_this {
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .h(rem(24.))
                        .px(rem(6.))
                        .rounded(rem(5.))
                        .bg(rgba(t.bg_sunken))
                        .border_1()
                        .border_color(rgba(t.border_strong))
                        .flex()
                        .items_center()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_size(rem(14.))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(rgba(t.text_primary))
                        .child(format!("{rename_draft}|"))
                        .into_any_element()
                } else {
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .text_size(rem(15.))
                        .line_height(rem(20.))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(rgba(t.text_primary))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(pal.display_name)
                        .into_any_element()
                })
                .child(
                    div()
                        .id(format!("palette-rename-{pal_idx}"))
                        .w(rem(24.))
                        .h(rem(24.))
                        .flex_shrink_0()
                        .rounded(rem(6.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|s| s.bg(rgba(t.bg_hover)))
                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                            let _ = root_rename_btn.update(cx, |root, cx| {
                                if root
                                    .palette_renaming
                                    .as_ref()
                                    .is_some_and(|(p, _)| p == &path_rename_btn)
                                {
                                    root.commit_palette_rename(cx);
                                } else {
                                    root.start_palette_rename(
                                        path_rename_btn.clone(),
                                        cur_name_for_btn.clone(),
                                        cx,
                                    );
                                }
                            });
                            cx.stop_propagation();
                        })
                        .child(
                            svg()
                                .data(ICON_HISTORY_RENAME)
                                .w(rem(18.))
                                .h(rem(18.))
                                .text_color(rgba(if is_renaming_this {
                                    t.text_primary
                                } else {
                                    t.text_secondary
                                })),
                        ),
                );

            let add_slot_btn = if pal.is_active && active_is_image {
                const ICON_PALETTE_PLUS: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24">
	<path d="M0 0h24v24H0z" fill="none" />
	<path fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.5" d="M12.001 4.001v16m8-8h-16" />
</svg>"#;
                let root_add = self.root.clone();
                let root_add_hov = self.root.clone();
                let path_add = pal.path.clone();
                let show_add_tip = tooltip_display == Some("palette-add-slot")
                    && tooltip_progress > 0.005;
                Some(
                    div()
                        .w_full()
                        .px(px(4.))
                        .pt(rem(4.))
                        .child(
                            div()
                                .id(format!("palette-add-slot-{pal_idx}"))
                                .relative()
                                .w_full()
                                .h(rem(26.))
                                .rounded(rem(6.))
                                .bg(rgba(t.bg_canvas))
                                .border_1()
                                .border_color(rgba(t.border_subtle))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(|s| {
                                    s.bg(rgba(t.bg_sunken))
                                        .border_color(rgba(t.border_color))
                                })
                                .on_hover(move |hov, _, cx| {
                                    let _ = root_add_hov.update(cx, |root, cx| {
                                        if *hov {
                                            root.set_toolbar_tooltip_hover(
                                                Some("palette-add-slot"),
                                                cx,
                                            );
                                        } else {
                                            root.clear_toolbar_tooltip_hover(
                                                "palette-add-slot",
                                                cx,
                                            );
                                        }
                                    });
                                })
                                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                    let _ = root_add.update(cx, |root, cx| {
                                        root.dismiss_toolbar_tooltip("palette-add-slot", cx);
                                        root.add_palette_slot(&path_add, cx);
                                    });
                                    cx.stop_propagation();
                                })
                                .child(
                                    svg()
                                        .data(ICON_PALETTE_PLUS)
                                        .w(rem(15.))
                                        .h(rem(15.))
                                        .text_color(rgba(t.text_secondary)),
                                )
                                .when(show_add_tip, |d| {
                                    d.child(render_anchored_tooltip(
                                        "Add Swatch",
                                        None,
                                        tooltip_progress,
                                        &t,
                                    ))
                                }),
                        ),
                )
            } else {
                None
            };

            list = list.child(
                div()
                    .w_full()
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .gap(rem(4.))
                    .child(palette_header_row)
                    .child(grid)
                    .when_some(add_slot_btn, |d, btn| d.child(btn)),
            );
        }

        div()
            .w_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .child(header)
            .child(list)
            .into_any_element()
    }

    fn render_history(&self, cx: &mut App) -> AnyElement {
        let Some(entity) = self.root.upgrade() else {
            return div().into_any_element();
        };
        let t = *crate::theme::active(cx);
        let (
            active_path,
            supports_history,
            versions,
            cur_fp,
            cached_stats,
            preview_id,
            renaming,
            tooltip_display,
            tooltip_progress,
        ) = {
            let view = entity.read(cx);
            let path = view.active_tab_path().map(str::to_string);
            let versions = view.active_history_versions();
            let cur_fp = view.active_history_fingerprint();
            let stats: std::collections::HashMap<i64, (usize, usize, usize)> = path
                .as_deref()
                .map(|p| {
                    versions
                        .iter()
                        .skip(1)
                        .filter_map(|v| {
                            view.cached_history_card_stats(p, cur_fp, v.id)
                                .map(|s| (v.id, s))
                        })
                        .collect()
                })
                .unwrap_or_default();
            (
                path,
                view.active_supports_history(),
                versions,
                cur_fp,
                stats,
                view.history_preview.as_ref().map(|p| p.version_id),
                view.history_renaming.clone(),
                view.toolbar_tooltip_display,
                view.toolbar_tooltip_progress,
            )
        };
        let _ = cur_fp;
        // Kick off background/cached diff stat computation for any uncached
        // non-current versions so every card matches the toolbar diff 1-to-1.
        let missing_ids: Vec<i64> = versions
            .iter()
            .skip(1)
            .filter(|v| !cached_stats.contains_key(&v.id))
            .map(|v| v.id)
            .collect();
        if !missing_ids.is_empty() {
            let _ = entity.update(cx, |root, cx| {
                root.ensure_history_card_stats(missing_ids, cx);
            });
        }

        if active_path.is_none() || !supports_history {
            let (headline, body) = if active_path.is_none() {
                (
                    "No file open.",
                    "Open and save a text, Markdown, Typst, or code file to track versions.",
                )
            } else {
                (
                    "Binary history coming soon.",
                    "Version history currently tracks text, Markdown, Typst, SVG, and code files on Ctrl+S.",
                )
            };
            return div()
                .flex_1()
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .px(rem(18.))
                .gap(rem(6.))
                .child(
                    svg()
                        .data(ICON_HISTORY_EMPTY)
                        .w(rem(32.))
                        .h(rem(32.))
                        .mb(rem(4.))
                        .text_color(rgba(t.text_faint)),
                )
                .child(
                    div()
                        .text_size(rem(15.))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(rgba(t.text_primary))
                        .text_center()
                        .child(headline),
                )
                .child(
                    div()
                        .text_size(rem(13.))
                        .line_height(rem(17.))
                        .text_color(rgba(t.text_muted))
                        .text_center()
                        .child(body),
                )
                .into_any_element();
        }

        let weak = self.root.clone();
        let now = chrono::Local::now();
        let _ = (tooltip_display, tooltip_progress);

        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .px(rem(4.))
            .pb(rem(4.))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(rem(5.))
                    .child(
                        svg()
                            .data(ICON_HISTORY)
                            .w(rem(13.))
                            .h(rem(13.))
                            .flex_shrink_0()
                            .text_color(rgba(t.text_faint)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(rgba(t.text_faint))
                            .child("Version History"),
                    ),
            );

        if versions.is_empty() {
            return div()
                .w_full()
                .flex_1()
                .flex()
                .flex_col()
                .px(rem(6.))
                .child(header)
                .child(
                    div()
                        .flex_1()
                        .w_full()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .px(rem(16.))
                        .gap(rem(6.))
                        .child(
                            svg()
                                .data(ICON_HISTORY_EMPTY)
                                .w(rem(34.))
                                .h(rem(34.))
                                .mb(rem(4.))
                                .text_color(rgba(t.text_faint)),
                        )
                        .child(
                            div()
                                .text_size(rem(16.))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(rgba(t.text_primary))
                                .text_center()
                                .child("No saved versions yet."),
                        )
                        .child(
                            div()
                                .text_size(rem(14.))
                                .line_height(rem(18.))
                                .text_color(rgba(t.text_muted))
                                .text_center()
                                .child("Press Ctrl+S to save your first version."),
                        ),
                )
                .into_any_element();
        }

        let is_dark = crate::theme::mode(cx) == ThemeMode::Dark;
        let green_fg = if is_dark { 0x86efacff_u32 } else { 0x15803dff_u32 };
        let yellow_fg = if is_dark { 0xfbbf24ff_u32 } else { 0xb45309ff_u32 };
        const ICON_PDF_PAGES_MOVED: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24"><path d="M0 0h24v24H0z" fill="none"/><path fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M6 3v18M6 3l4 4M6 3L2 7m16 14V3m0 18l4-4m-4 4l-4-4"/></svg>"#;
        let red_fg = if is_dark { 0xfca5a5ff_u32 } else { 0xb91c1cff_u32 };

        let mut list = div()
            .id("history-version-list")
            .w_full()
            .flex()
            .flex_col()
            .gap(rem(4.))
            .px(rem(6.))
            .pb(rem(12.))
            .child(header);

        let mut last_group = String::new();
        for (idx, v) in versions.into_iter().enumerate() {
            let group = v.date_group(now);
            if group != last_group {
                list = list.child(
                    div()
                        .px(rem(4.))
                        .pt(rem(if last_group.is_empty() { 2. } else { 8. }))
                        .pb(rem(2.))
                        .text_size(rem(11.))
                        .font_weight(WEIGHT_MEDIUM)
                        .text_color(rgba(t.text_faint))
                        .child(group.clone()),
                );
                last_group = group;
            }

            let is_current = idx == 0;
            // Current version is active whenever no historical diff preview is open.
            let is_selected = if is_current {
                preview_id.is_none()
            } else {
                preview_id == Some(v.id)
            };
            let is_renaming = renaming.as_ref().is_some_and(|(id, _)| *id == v.id);
            let vid = v.id;
            let dt_str = v.full_date_time();
            let current_lbl = v.label.clone();
            let weak_sel = weak.clone();
            let weak_ren = weak.clone();

            // Match Bookmarked Tabs card styling: same rounding, border, active, and hover.
            let mut card = div()
                .id(format!("history-ver-{vid}"))
                .w_full()
                .pl(rem(10.))
                .pr(rem(6.))
                .py(rem(7.))
                .rounded(rem(8.))
                .cursor_pointer()
                .border_1()
                .border_color(rgba(if is_selected {
                    t.border_strong
                } else {
                    t.border_subtle
                }))
                .bg(rgba(if is_selected { t.bg_hover } else { t.bg_canvas }))
                .when(!is_selected, |d| {
                    d.hover(|s| {
                        s.bg(rgba(t.bg_sunken))
                            .border_color(rgba(t.border_color))
                    })
                })
                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    let _ = weak_sel.update(cx, |root, cx| {
                        if is_current {
                            if root.history_preview.is_some() {
                                root.close_history_preview(cx);
                            }
                        } else {
                            root.select_history_version(vid, cx);
                        }
                    });
                    cx.stop_propagation();
                })
                .flex()
                .flex_col()
                .gap(rem(3.));

            if is_renaming {
                let draft = renaming
                    .as_ref()
                    .map(|(_, s)| s.clone())
                    .unwrap_or_default();
                let weak_ok = weak.clone();
                let weak_cancel = weak.clone();
                card = card
                    .child(
                        div()
                            .w_full()
                            .px(rem(6.))
                            .py(rem(4.))
                            .rounded(rem(6.))
                            .bg(rgba(t.bg_sunken))
                            .border_1()
                            .border_color(rgba(t.border_strong))
                            .text_size(rem(12.))
                            .text_color(rgba(if draft.is_empty() {
                                t.text_faint
                            } else {
                                t.text_primary
                            }))
                            .child(if draft.is_empty() {
                                "Version name...".to_string()
                            } else {
                                format!("{draft}|")
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_end()
                            .gap(rem(4.))
                            .pt(rem(2.))
                            .child(
                                div()
                                    .id(format!("history-ren-cancel-{vid}"))
                                    .px(rem(6.))
                                    .py(rem(2.))
                                    .rounded(rem(6.))
                                    .text_size(rem(11.))
                                    .text_color(rgba(t.text_muted))
                                    .hover(|s| s.bg(rgba(t.bg_sunken)))
                                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                        let _ = weak_cancel.update(cx, |root, cx| {
                                            root.cancel_history_rename(cx);
                                        });
                                        cx.stop_propagation();
                                    })
                                    .child("Cancel"),
                            )
                            .child(
                                div()
                                    .id(format!("history-ren-save-{vid}"))
                                    .px(rem(6.))
                                    .py(rem(2.))
                                    .rounded(rem(6.))
                                    .bg(rgba(t.bg_sunken))
                                    .border_1()
                                    .border_color(rgba(t.border_subtle))
                                    .text_size(rem(11.))
                                    .font_weight(WEIGHT_MEDIUM)
                                    .text_color(rgba(t.text_primary))
                                    .hover(|s| s.border_color(rgba(t.border_color)))
                                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                        let _ = weak_ok.update(cx, |root, cx| {
                                            root.commit_history_rename(cx);
                                        });
                                        cx.stop_propagation();
                                    })
                                    .child("Save"),
                            ),
                    );
            } else {
                let title_text = v.label.clone().unwrap_or_else(|| dt_str.clone());
                let subtitle = if is_current {
                    Some("Current version".to_string())
                } else if v.label.is_some() {
                    Some(dt_str.clone())
                } else {
                    None
                };

                card = card
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(rem(4.))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .text_size(rem(12.5))
                                    .font_weight(WEIGHT_MEDIUM)
                                    .text_color(rgba(if is_selected {
                                        t.text_primary
                                    } else {
                                        t.text_secondary
                                    }))
                                    .child(title_text),
                            )
                            .child(
                                div()
                                    .id(format!("history-name-btn-{vid}"))
                                    .size(rem(22.))
                                    .flex_shrink_0()
                                    .rounded(rem(6.))
                                    .bg(rgba(t.bg_canvas))
                                    .border_1()
                                    .border_color(rgba(t.border_subtle))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .hover(|s| {
                                        s.bg(rgba(t.bg_hover))
                                            .border_color(rgba(t.border_color))
                                    })
                                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                        let lbl = current_lbl.clone();
                                        let _ = weak_ren.update(cx, |root, cx| {
                                            root.begin_history_rename(vid, lbl, cx);
                                        });
                                        cx.stop_propagation();
                                    })
                                    .child(
                                        svg()
                                            .data(ICON_HISTORY_RENAME)
                                            .w(rem(15.))
                                            .h(rem(15.))
                                            .text_color(rgba(t.text_secondary)),
                                    ),
                            ),
                    )
                    .when_some(subtitle, |c, sub| {
                        c.child(
                            div()
                                .text_size(rem(11.5))
                                .text_color(rgba(t.text_muted))
                                .child(sub),
                        )
                    })
                    .when(!is_current, |c| {
                        let (stat_added, stat_removed, stat_moved) = cached_stats
                            .get(&v.id)
                            .copied()
                            .unwrap_or((v.lines_added, v.lines_removed, v.pages_moved));
                        c.child(
                            div()
                                .w_full()
                                .flex()
                                .flex_row()
                                .items_center()
                                .when(stat_added > 0 || stat_removed > 0 || stat_moved > 0, |row| {
                                    row.child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(rem(6.))
                                            .font_family(crate::theme::FONT_MONO)
                                            .text_size(rem(11.))
                                            .font_weight(WEIGHT_MEDIUM)
                                            .when(stat_added > 0, |d| {
                                                d.child(
                                                    div()
                                                        .text_color(rgba(green_fg))
                                                        .child(format!("+{stat_added}")),
                                                )
                                            })
                                            .when(stat_removed > 0, |d| {
                                                d.child(
                                                    div()
                                                        .text_color(rgba(red_fg))
                                                        .child(format!("-{stat_removed}")),
                                                )
                                            })
                                            .when(stat_moved > 0, |d| {
                                                d.child(
                                                    div()
                                                        .flex()
                                                        .flex_row()
                                                        .items_center()
                                                        .gap(rem(3.))
                                                        .text_color(rgba(yellow_fg))
                                                        .child(
                                                            svg()
                                                                .data(ICON_PDF_PAGES_MOVED)
                                                                .w(rem(11.))
                                                                .h(rem(11.))
                                                                .text_color(rgba(yellow_fg)),
                                                        )
                                                        .child(format!("{stat_moved}")),
                                                )
                                            }),
                                    )
                                })
                                .when(stat_added == 0 && stat_removed == 0 && stat_moved == 0, |row| {
                                    row.child(
                                        div()
                                            .text_size(rem(11.))
                                            .text_color(rgba(t.text_faint))
                                            .child("No changes"),
                                    )
                                }),
                        )
                    });
            }

            list = list.child(card);
        }

        list.into_any_element()
    }

    fn render_bookmarks(&self, cx: &mut App) -> AnyElement {
        let Some(entity) = self.root.upgrade() else {
            return div().into_any_element();
        };
        let t = *crate::theme::active(cx);
        let (bookmarks, active_path, hovered_row, hovered_btn, tooltip_display, tooltip_progress) = {
            let view = entity.read(cx);
            (
                view.bookmarked_paths(),
                view.active_tab_path().map(str::to_string),
                view.hovered_bookmark_row,
                view.hovered_bookmark_btn,
                view.toolbar_tooltip_display,
                view.toolbar_tooltip_progress,
            )
        };

        if bookmarks.is_empty() {
            return div()
                .flex_1()
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .px(rem(18.))
                .gap(rem(6.))
                .child(
                    svg()
                        .data(ICON_BOOKMARKS_EMPTY)
                        .w(rem(34.))
                        .h(rem(34.))
                        .mb(rem(4.))
                        .text_color(rgba(t.text_faint)),
                )
                .child(
                    div()
                        .text_size(rem(16.))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(rgba(t.text_primary))
                        .text_center()
                        .child("No bookmarked tabs yet."),
                )
                .child(
                    div()
                        .text_size(rem(14.))
                        .line_height(rem(18.))
                        .text_color(rgba(t.text_muted))
                        .text_center()
                        .child("Your bookmarked tabs will appear here once you bookmark your first tab."),
                )
                .into_any_element();
        }

        let weak = self.root.clone();
        let root_list_leave = self.root.clone();
        div()
            .id("bookmarks-list")
            .w_full()
            .flex()
            .flex_col()
            .gap(rem(4.))
            .px(rem(6.))
            .on_hover(move |hovered, _, cx| {
                if !*hovered {
                    let _ = root_list_leave.update(cx, |root, cx| {
                        root.clear_bookmark_hover();
                        cx.notify();
                    });
                }
            })
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(rem(5.))
                    .px(rem(4.))
                    .pb(rem(3.))
                    .child(
                        svg()
                            .data(ICON_BOOKMARKS)
                            .w(rem(12.))
                            .h(rem(12.))
                            .flex_shrink_0()
                            .text_color(rgba(t.text_faint)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(rgba(t.text_faint))
                            .child("Bookmarked Tabs"),
                    ),
            )
            .children(bookmarks.into_iter().enumerate().map(|(i, path)| {
                let title = std::path::Path::new(&path)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.clone());
                let is_active = active_path.as_deref().is_some_and(|p| {
                    if cfg!(target_os = "windows") {
                        p.eq_ignore_ascii_case(&path)
                    } else {
                        p == path
                    }
                });
                let is_row_hovered = hovered_row == Some(i);
                let row_fade_key = format!("bookmark-row-{i}");
                let btn_fade_key = format!("bookmark-unbtn-{i}");
                let (row_fade, btn_fade) = {
                    let view = entity.read(cx);
                    (view.fade(&row_fade_key), view.fade(&btn_fade_key))
                };
                let (row_bg, row_border) = if is_active {
                    (t.bg_hover, t.border_strong)
                } else {
                    (
                        lerp_rgb(t.bg_canvas, t.bg_sunken, row_fade),
                        lerp_rgb(t.border_subtle, t.border_color, row_fade),
                    )
                };
                let btn_hover_bg = t.bg_hover;

                let root_open = weak.clone();
                let root_row_hover = weak.clone();
                let root_unbm_hover = weak.clone();
                let root_unbm_click = weak.clone();
                let path_open = path.clone();
                let path_remove = path;

                div()
                    .id(format!("bookmark-tab-{i}"))
                    .w_full()
                    .h(rem(30.))
                    .pl(rem(10.))
                    .pr(rem(6.))
                    .rounded(rem(8.))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(rem(6.))
                    .cursor_pointer()
                    .border_1()
                    .border_color(rgba(row_border))
                    .bg(rgba(row_bg))
                    .on_hover(move |hovered, _, cx| {
                        let _ = root_row_hover.update(cx, |root, cx| {
                            root.animate_fade(&row_fade_key, if *hovered { 1.0 } else { 0.0 }, cx);
                            if *hovered {
                                root.hovered_bookmark_row = Some(i);
                            } else if root.hovered_bookmark_row == Some(i) {
                                root.hovered_bookmark_row = None;
                            }
                            cx.notify();
                        });
                    })
                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                        let _ = root_open.update(cx, |root, cx| {
                            root.open_file_path(path_open.clone(), cx);
                        });
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_sm()
                            .font_weight(WEIGHT_MEDIUM)
                            .text_color(rgba(if is_active || is_row_hovered {
                                t.text_primary
                            } else {
                                t.text_secondary
                            }))
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(title),
                    )
                    .child({
                        let is_btn_hovered = hovered_btn == Some(i);
                        let btn = div()
                            .id(format!("bookmark-remove-{i}"))
                            .w(rem(16.))
                            .min_w(rem(16.))
                            .h(rem(16.))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(rem(4.))
                            .cursor_pointer()
                            .opacity(if is_row_hovered { 1.0 } else { 0.0 })
                            .bg(rgba(with_alpha(btn_hover_bg, btn_fade)))
                            .on_hover(move |hovered, _, cx| {
                                let _ = root_unbm_hover.update(cx, |root, cx| {
                                    root.animate_fade(
                                        &btn_fade_key,
                                        if *hovered { 1.0 } else { 0.0 },
                                        cx,
                                    );
                                    if *hovered {
                                        root.hovered_bookmark_btn = Some(i);
                                        root.set_toolbar_tooltip_hover(
                                            Some("bookmark-unbookmark"),
                                            cx,
                                        );
                                    } else {
                                        if root.hovered_bookmark_btn == Some(i) {
                                            root.hovered_bookmark_btn = None;
                                        }
                                        root.clear_toolbar_tooltip_hover(
                                            "bookmark-unbookmark",
                                            cx,
                                        );
                                    }
                                });
                            })
                            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                let _ = root_unbm_click.update(cx, |root, cx| {
                                    root.dismiss_toolbar_tooltip("bookmark-unbookmark", cx);
                                    root.remove_bookmark_path(&path_remove, cx);
                                });
                                cx.stop_propagation();
                            })
                            .child(
                                svg()
                                    .data(ICON_UNBOOKMARK)
                                    .w(rem(13.))
                                    .h(rem(13.))
                                    .text_color(rgba(lerp_rgb(
                                        t.text_faint,
                                        t.text_secondary,
                                        btn_fade,
                                    ))),
                            );
                        let mut btn_wrap = div().relative().flex_shrink_0().child(btn);
                        if is_btn_hovered
                            && tooltip_display == Some("bookmark-unbookmark")
                            && tooltip_progress > 0.005
                        {
                            btn_wrap = btn_wrap.child(render_anchored_tooltip(
                                "Unbookmark",
                                None,
                                tooltip_progress,
                                &t,
                            ));
                        }
                        btn_wrap
                    })
                    .into_any_element()
            }))
            .into_any_element()
    }

    fn render_pdf_pages(&self, window: &gpui::Window, cx: &mut App) -> AnyElement {
        let Some(entity) = self.root.upgrade() else {
            return div().into_any_element();
        };
        let t = *crate::theme::active(cx);
        let view_h = (window.viewport_size().height.as_f32()
            - super::chrome::TOP_BAR_HEIGHT
            - super::chrome::BOTTOM_BAR_HEIGHT
            - 16.0)
            .max(120.0);
        let ((visible_thumbs, active_page, thumb_scroll), reorder, slide_offsets, thumb_bg, active_path) = {
            let view = entity.read(cx);
            let bg = view
                .pdf_color_preset
                .palette(crate::theme::mode(cx))
                .map(|p| p.bg_rgba())
                .unwrap_or(0xffffffff);
            let path = view
                .tabs
                .get(view.active_tab)
                .and_then(|tab| tab.path.clone())
                .unwrap_or_default();
            (
                view.pdf_visible_thumbs(view_h),
                view.pdf_page_reorder.clone(),
                view.pdf_thumb_slide_offsets.clone(),
                bg,
                path,
            )
        };
        let any_dragging = reorder.as_ref().is_some_and(|d| d.active);
        let root_weak = self.root.clone();
        let root_wheel = self.root.clone();

        // Build non-dragged visible thumbnails first, then append the dragged
        // thumbnail / bunched deck last so it floats cleanly above sliding siblings.
        let mut normal_cards: Vec<AnyElement> = Vec::with_capacity(visible_thumbs.len());
        let mut dragged_card: Option<AnyElement> = None;

        for item in visible_thumbs {
            let display_idx = item.display_idx;
            let src_page = item.src_page;
            let is_active = display_idx == active_page;
            let is_selected = item.is_selected;
            let is_deck = item.deck_count > 1;
            let is_dragging = item.is_dragged;
            let is_pressed = !any_dragging
                && reorder
                    .as_ref()
                    .is_some_and(|d| d.grab_slot == display_idx || d.dragged_slots.contains(&display_idx));
            let visual_dy = if is_dragging {
                reorder.as_ref().map(|d| d.offset_y).unwrap_or(0.0)
            } else {
                slide_offsets.get(&display_idx).copied().unwrap_or(0.0)
            };
            let top_y = item.y_top - thumb_scroll + visual_dy;
            let root_down = root_weak.clone();
            let root_rclick = root_weak.clone();
            let rclick_path = active_path.clone();

            let mut thumb_stack = div()
                .relative()
                .w(px(item.thumb_w))
                .h(px(item.thumb_h));

            // Fanned background cards when dragging a multi-page deck.
            if is_deck {
                for (layer_idx, back_img) in item.deck_back_images.iter().enumerate().rev() {
                    let shift_x = (layer_idx as f32 + 1.0) * 5.0;
                    let shift_y = (layer_idx as f32 + 1.0) * 4.0;
                    thumb_stack = thumb_stack.child(
                        div()
                            .absolute()
                            .left(px(shift_x))
                            .top(px(shift_y))
                            .w(px(item.thumb_w))
                            .h(px(item.thumb_h))
                            .rounded(rem(8.))
                            .overflow_hidden()
                            .border_1()
                            .border_color(rgba(t.border_color))
                            .bg(rgba(thumb_bg))
                            .opacity(if layer_idx == 0 { 0.9 } else { 0.72 })
                            .shadow(vec![t.shadow_sm()])
                            .when_some(back_img.clone(), |d, img_handle| {
                                d.child(
                                    img(ImageSource::Render(img_handle))
                                        .size_full()
                                        .rounded(rem(7.))
                                        .object_fit(ObjectFit::Fill),
                                )
                            }),
                    );
                }
            }

            // Primary front thumbnail card.
            thumb_stack = thumb_stack.child(
                div()
                    .relative()
                    .w(px(item.thumb_w))
                    .h(px(item.thumb_h))
                    .rounded(rem(8.))
                    .overflow_hidden()
                    .border_1()
                    .border_color(rgba(t.border_color))
                    .bg(rgba(thumb_bg))
                    .when_some(item.image, |d, img_handle| {
                        d.child(
                            img(ImageSource::Render(img_handle))
                                .size_full()
                                .rounded(rem(7.))
                                .object_fit(ObjectFit::Fill),
                        )
                    }),
            );

            // Count badge pill on the top-right corner of a dragged deck of cards.
            if is_deck {
                thumb_stack = thumb_stack.child(
                    div()
                        .absolute()
                        .top(px(-6.))
                        .right(px(-6.))
                        .min_w(px(22.))
                        .h(px(20.))
                        .px(px(6.))
                        .rounded(px(999.))
                        .bg(rgba(t.accent))
                        .text_xs()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(rgba(0x1c1c19ff))
                        .shadow(vec![t.shadow_sm()])
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(format!("{}", item.deck_count)),
                );
            }

            let label_text = if is_deck {
                format!("{} pages", item.deck_count)
            } else {
                format!("{}", display_idx + 1)
            };

            let card = div()
                .absolute()
                .top(px(top_y))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .id(format!("pdf-page-thumb-{display_idx}-{src_page}"))
                        .flex_shrink_0()
                        .px(rem(6.))
                        .pt(rem(6.))
                        .pb(rem(4.))
                        .rounded(rem(10.))
                        .cursor_pointer()
                        .when(is_active || is_selected || is_pressed, |d| {
                            d.bg(rgba(t.bg_active))
                        })
                        .when(!is_active && !is_selected && !is_pressed && !any_dragging, |d| {
                            d.hover(|s| s.bg(rgba(t.bg_hover)))
                        })
                        .when(is_dragging, |d| d.shadow(vec![t.shadow_md()]))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(rem(2.))
                        .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, _, cx| {
                            let shift = ev.modifiers.shift;
                            let ctrl = ev.modifiers.control || ev.modifiers.platform;
                            let _ = root_down.update(cx, |root, cx| {
                                root.begin_pdf_page_reorder(
                                    display_idx,
                                    src_page,
                                    ev.position.y.as_f32(),
                                    shift,
                                    ctrl,
                                    cx,
                                );
                            });
                            cx.stop_propagation();
                        })
                        .on_mouse_down(MouseButton::Right, move |ev: &MouseDownEvent, _, cx| {
                            let x = ev.position.x.as_f32();
                            let y = ev.position.y.as_f32();
                            let path_clone = rclick_path.clone();
                            let _ = root_rclick.update(cx, |root, cx| {
                                root.open_pdf_page_context_menu(path_clone, Some(display_idx), x, y, cx);
                            });
                            cx.stop_propagation();
                        })
                        .child(thumb_stack)
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgba(if is_active || is_selected || is_dragging {
                                    t.text_primary
                                } else {
                                    t.text_muted
                                }))
                                .child(label_text),
                        ),
                )
                .into_any_element();

            if is_dragging {
                dragged_card = Some(card);
            } else {
                normal_cards.push(card);
            }
        }
        if let Some(card) = dragged_card {
            normal_cards.push(card);
        }

        let root_bg_rclick = root_weak.clone();
        let bg_rclick_path = active_path.clone();

        div()
            .id("pdf-pages-viewport")
            .relative()
            .flex_1()
            .w_full()
            .min_h(px(0.))
            .overflow_hidden()
            .on_mouse_down(MouseButton::Right, move |ev: &MouseDownEvent, _, cx| {
                if !bg_rclick_path.is_empty() {
                    let x = ev.position.x.as_f32();
                    let y = ev.position.y.as_f32();
                    let p = bg_rclick_path.clone();
                    let _ = root_bg_rclick.update(cx, |root, cx| {
                        root.open_pdf_page_context_menu(p, None, x, y, cx);
                    });
                    cx.stop_propagation();
                }
            })
            .on_scroll_wheel(move |ev: &gpui::ScrollWheelEvent, _, cx| {
                let delta_y = match ev.delta {
                    gpui::ScrollDelta::Lines(l) => l.y * 44.0,
                    gpui::ScrollDelta::Pixels(p) => p.y.as_f32(),
                };
                let _ = root_wheel.update(cx, |root, cx| {
                    root.scroll_pdf_thumbs(delta_y, view_h, cx);
                });
                cx.stop_propagation();
            })
            .children(normal_cards)
            .into_any_element()
    }

    fn render_camera_raw(&self, cx: &mut App) -> AnyElement {
        let Some(entity) = self.root.upgrade() else {
            return div().into_any_element();
        };
        let t = *crate::theme::active(cx);
        let (active_path, adj, slider_bounds, raw_editing) = {
            let view = entity.read(cx);
            let path = view.active_tab_path().map(str::to_string);
            let adj = path
                .as_deref()
                .and_then(|p| view.image_adjustments.get(p).copied())
                .unwrap_or_else(ImageAdjustments::default);
            (
                path,
                adj,
                view.raw_slider_bounds.clone(),
                view.raw_slider_editing.clone(),
            )
        };
        let Some(path) = active_path else {
            return div().into_any_element();
        };
        let can_reset = !adj.is_identity();
        let root_reset = self.root.clone();
        let path_reset = path.clone();

        let header = div()
            .w_full()
            .flex_shrink_0()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .px(rem(10.))
            .pb(rem(8.))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(rem(5.))
                    .child(
                        svg()
                            .data(ICON_CAMERA_RAW)
                            .w(rem(13.))
                            .h(rem(13.))
                            .flex_shrink_0()
                            .text_color(rgba(t.text_faint)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(rgba(t.text_faint))
                            .child("Camera Raw"),
                    ),
            )
            .child(
                div()
                    .id("camera-raw-reset")
                    .h(rem(20.))
                    .px(rem(7.))
                    .pb(px(1.))
                    .rounded(rem(6.))
                    .bg(rgba(t.bg_elevated))
                    .border_1()
                    .border_color(rgba(t.border_subtle))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(rem(11.))
                    .line_height(gpui::relative(1.0))
                    .font_weight(WEIGHT_MEDIUM)
                    .text_color(rgba(if can_reset {
                        t.text_primary
                    } else {
                        t.text_faint
                    }))
                    .when(can_reset, |d| {
                        d.cursor_pointer()
                            .hover(|s| {
                                s.bg(rgba(t.bg_hover))
                                    .border_color(rgba(t.border_color))
                            })
                            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                let p = path_reset.clone();
                                let _ = root_reset.update(cx, |root, cx| {
                                    root.reset_image_adjustments(&p, cx);
                                });
                                cx.stop_propagation();
                            })
                    })
                    .when(!can_reset, |d| d.opacity(0.55))
                    .child("Reset"),
            );

        let section_header = |title: &'static str| {
            div()
                .w_full()
                .flex_shrink_0()
                .flex()
                .flex_row()
                .items_center()
                .gap(rem(8.))
                .px(rem(10.))
                .pt(rem(6.))
                .pb(rem(4.))
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::NORMAL)
                        .text_color(rgba(t.text_faint))
                        .whitespace_nowrap()
                        .child(title),
                )
                .child(
                    div()
                        .flex_1()
                        .h(px(2.))
                        .mt(px(2.))
                        .bg(rgba(t.border_subtle)),
                )
        };

        const RAW_SLIDER_HEIGHT: f32 = 22.0;
        const RAW_TRACK_INSET: f32 = 2.5;
        const RAW_MIN_FILL_W: f32 = 10.0;

        let render_slider = |field: RawSliderField| {
            let val = adj.get(field);
            let frac = ((val + 1.0) * 0.5).clamp(0.0, 1.0); // 0.0..=1.0, 0.5 = center
            let is_non_zero = val.abs() >= 0.005;

            let measured_w = slider_bounds
                .borrow()
                .get(&field)
                .map(|&(_, w)| w)
                .filter(|&w| w > 1.0)
                .unwrap_or(180.0);
            let max_inner_w = (measured_w - RAW_TRACK_INSET * 2.0).max(0.0);
            let min_fill = RAW_MIN_FILL_W.min(max_inner_w);
            let fill_w = (min_fill + frac * (max_inner_w - min_fill)).clamp(0.0, max_inner_w);

            let root_down = self.root.clone();
            let path_down = path.clone();
            let root_edit = self.root.clone();
            let path_edit = path.clone();
            let bounds_ref = slider_bounds.clone();
            let group_id = field.id();

            let editing_state = raw_editing.as_ref().and_then(|(ep, ef, draft, sel_all)| {
                (ep == &path && *ef == field).then(|| (draft.clone(), *sel_all))
            });
            let is_editing = editing_state.is_some();

            let track_probe = canvas(
                move |bounds, _, _| {
                    bounds_ref
                        .borrow_mut()
                        .insert(field, (bounds.origin.x.as_f32(), bounds.size.width.as_f32()));
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0();

            div()
                .w_full()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap(rem(3.))
                .px(rem(8.))
                .py(rem(3.))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgba(t.text_primary))
                                .child(field.label()),
                        )
                        .child(
                            div()
                                .id(format!("{}-input", field.id()))
                                .relative()
                                .h(rem(18.))
                                .px(rem(5.))
                                .rounded(rem(5.))
                                .bg(rgba(if is_editing {
                                    t.bg_canvas
                                } else {
                                    0x00000000
                                }))
                                .border_1()
                                .border_color(rgba(if is_editing {
                                    t.border_strong
                                } else {
                                    0x00000000
                                }))
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_end()
                                .cursor_text()
                                .when(!is_editing, |d| {
                                    d.hover(|s| {
                                        s.bg(rgba(t.bg_sunken))
                                            .border_color(rgba(t.border_subtle))
                                    })
                                })
                                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                    let p = path_edit.clone();
                                    let _ = root_edit.update(cx, |root, cx| {
                                        root.begin_raw_slider_edit(p, field, cx);
                                    });
                                    cx.stop_propagation();
                                })
                                .font_family(crate::theme::FONT_MONO)
                                .text_size(rem(11.))
                                .line_height(gpui::relative(1.0))
                                .text_color(rgba(if is_editing || is_non_zero {
                                    t.text_primary
                                } else {
                                    t.text_muted
                                }))
                                .when_some(editing_state, |d, (draft, sel_all)| {
                                    let display = if draft.is_empty() {
                                        " ".to_string()
                                    } else {
                                        draft
                                    };
                                    d.child(
                                        div()
                                            .rounded(px(2.))
                                            .when(sel_all && display != " ", |span| {
                                                span.bg(rgba(t.selection))
                                            })
                                            .child(display),
                                    )
                                    .child(
                                        div()
                                            .absolute()
                                            .right(rem(3.))
                                            .top(rem(3.))
                                            .bottom(rem(3.))
                                            .w(px(1.))
                                            .bg(rgba(t.text_primary)),
                                    )
                                })
                                .when(!is_editing, |d| d.child(field.format_value(val))),
                        ),
                )
                .child(
                    div()
                        .id(field.id())
                        .group(group_id)
                        .relative()
                        .w_full()
                        .h(rem(RAW_SLIDER_HEIGHT))
                        .overflow_hidden()
                        .border_1()
                        .border_color(rgba(t.border_color))
                        .rounded(rem(6.))
                        .cursor_pointer()
                        .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, _, cx| {
                            let p = path_down.clone();
                            let x = ev.position.x.as_f32();
                            let click_count = ev.click_count;
                            let _ = root_down.update(cx, |root, cx| {
                                if click_count >= 2 {
                                    root.set_raw_slider_value(&p, field, 0.0, cx);
                                } else {
                                    root.begin_raw_slider_drag(p, field, x, cx);
                                }
                            });
                            cx.stop_propagation();
                        })
                        .child(track_probe)
                        // Full-width slider fill with compact capsule handle padded inside
                        .child(
                            div()
                                .absolute()
                                .left(px(RAW_TRACK_INSET))
                                .top(px(RAW_TRACK_INSET))
                                .bottom(px(RAW_TRACK_INSET))
                                .w(px(fill_w))
                                .rounded(rem(4.))
                                .bg(rgba(t.border_color))
                                .child(
                                    div()
                                        .group_hover(group_id, move |style| {
                                            style.bg(rgba(t.text_secondary))
                                        })
                                        .absolute()
                                        .right(px(3.5))
                                        .top(px(3.))
                                        .bottom(px(3.))
                                        .w(px(2.5))
                                        .rounded(px(999.))
                                        .bg(rgba(t.text_muted)),
                                ),
                        ),
                )
        };

        let root_panel_move = self.root.clone();
        let root_panel_up = self.root.clone();

        div()
            .w_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .pb(rem(8.))
            .on_mouse_move(move |ev: &gpui::MouseMoveEvent, _, cx| {
                let x = ev.position.x.as_f32();
                let pressed = ev.pressed_button == Some(MouseButton::Left);
                let _ = root_panel_move.update(cx, |root, cx| {
                    if root.raw_slider_drag.is_some() {
                        root.update_raw_slider_drag(x, pressed, cx);
                    }
                });
            })
            .on_mouse_up(MouseButton::Left, move |_, _, cx| {
                let _ = root_panel_up.update(cx, |root, _| {
                    root.end_raw_slider_drag();
                });
            })
            .child(header)
            .child(section_header("Light"))
            .children(RawSliderField::LIGHT.into_iter().map(&render_slider))
            .child(div().h(rem(14.)))
            .child(section_header("Color"))
            .children(RawSliderField::COLOR.into_iter().map(&render_slider))
            .into_any_element()
    }

    fn render_info(&self, cx: &mut App) -> AnyElement {
        let Some(entity) = self.root.upgrade() else {
            return div().into_any_element();
        };
        let info = entity.read(cx).active_file_info();
        let t = *crate::theme::active(cx);
        let mut rows = vec![
            info_row("File Name", info.name, t),
            info_row("File Size", info.size, t),
            info_row("Modified", info.modified, t),
        ];
        if let Some(dimensions) = info.dimensions {
            rows.push(info_row("Resolution", dimensions, t));
        }
        if let Some(dpi) = info.dpi {
            rows.push(info_row("DPI", dpi, t));
        }
        div()
            .flex()
            .flex_col()
            .gap(rem(8.))
            .px(rem(10.))
            .overflow_hidden()
            .children(rows)
            .into_any_element()
    }

    fn render_project(&self, cx: &mut App) -> AnyElement {
        let Some(entity) = self.root.upgrade() else {
            return div().into_any_element();
        };
        let (root_name, entries, active_path) = {
            let view = entity.read(cx);
            (
                view.project_root_name(),
                view.project_entries(),
                view.active_tab_path().map(str::to_string),
            )
        };
        let weak = self.root.clone();
        let t = *crate::theme::active(cx);
        let is_dark = crate::theme::mode(cx) == ThemeMode::Dark;
        div()
            .w_full()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .overflow_x_hidden()
            .when_some(root_name, |panel, name| {
                panel.child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(rem(5.))
                        .px(rem(10.))
                        .pb(rem(6.))
                        .child(
                            svg()
                                .data(ICON_FILES)
                                .w(rem(13.))
                                .h(rem(13.))
                                .flex_shrink_0()
                                .text_color(rgba(t.text_faint)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .text_xs()
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(rgba(t.text_faint))
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(name),
                        ),
                )
            })
            .when(entries.is_empty(), |panel| {
                panel.child(
                    div()
                        .id("project-open-folder")
                        .mx(rem(8.))
                        .px(rem(8.))
                        .py(rem(5.))
                        .rounded(rem(6.))
                        .cursor_pointer()
                        .text_sm()
                        .font_weight(WEIGHT_MEDIUM)
                        .text_color(rgba(t.text_secondary))
                        .hover(|s| s.bg(rgba(t.bg_hover)))
                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                            // Mouse handlers run while the view tree is still
                            // borrowed. Queue the action so the native picker
                            // cannot re-enter GPUI from inside that borrow.
                            cx.defer(|cx| cx.dispatch_action(&OpenFolder));
                            cx.stop_propagation();
                        })
                        .child("Open Folder…"),
                )
            })
            .children(entries.iter().map(move |entry| {
                let is_active = !entry.is_dir
                    && active_path
                        .as_deref()
                        .is_some_and(|p| p == entry.path.to_string_lossy().as_ref());
                project_row(weak.clone(), entry, is_active, is_dark, t)
            }))
            .into_any_element()
    }
}

fn info_row(label: &'static str, value: String, t: crate::theme::Theme) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .min_w(px(0.))
        .gap(rem(3.))
        .whitespace_nowrap()
        .child(
            div()
                .font_family(crate::theme::FONT_MONO)
                .text_xs()
                .font_weight(WEIGHT_MEDIUM)
                .text_color(rgba(t.text_secondary))
                .child(label),
        )
        .child(
            div()
                .w_full()
                .min_w(px(0.))
                .overflow_hidden()
                .text_ellipsis()
                .text_sm()
                .text_color(rgba(t.text_primary))
                .child(value),
        )
        .into_any_element()
}

fn project_row(
    root: WeakEntity<RootView>,
    entry: &ProjectEntry,
    is_active: bool,
    is_dark: bool,
    t: crate::theme::Theme,
) -> AnyElement {
    let path = entry.path.clone();
    let is_dir = entry.is_dir;
    let is_expanded = entry.is_expanded;
    let has_visible_children = entry.has_visible_children;
    let depth = entry.depth;
    let is_last = entry.is_last;
    let ancestors = entry.ancestor_has_next.clone();
    let icon_data = if is_dir {
        ICON_FOLDER
    } else {
        file_icon_for_path(&path)
    };
    let icon_color = if is_active {
        t.text_secondary
    } else {
        t.text_muted
    };
    let label_color = if is_active {
        t.text_primary
    } else {
        t.text_secondary
    };

    // Paint color-coded hierarchy lines, rounded elbows, and true circular endpoints.
    let guides = canvas(
        |_, _, _| {},
        move |bounds: Bounds<gpui::Pixels>, _, window, _| {
            let ox = bounds.origin.x.as_f32();
            let top = bounds.origin.y.as_f32();
            let bottom = top + bounds.size.height.as_f32();
            let mid_y = (top + bounds.size.height.as_f32() * 0.5).round();
            let col_x = |col: usize| (ox + TREE_BASE_X + col as f32 * TREE_STEP_X + 6.0).round();
            let paint_dot = |window: &mut gpui::Window, cx: f32, cy: f32, r: f32, color: u32| {
                const SEGMENTS: usize = 16;
                let mut circle = PathBuilder::fill();
                for i in 0..SEGMENTS {
                    let angle = (i as f32 / SEGMENTS as f32) * std::f32::consts::TAU;
                    let pt = point(px(cx + r * angle.cos()), px(cy + r * angle.sin()));
                    if i == 0 {
                        circle.move_to(pt);
                    } else {
                        circle.line_to(pt);
                    }
                }
                circle.close();
                if let Ok(built) = circle.build() {
                    window.paint_path(built, rgba(color));
                }
            };

            // 1. Continuous vertical rails for active ancestor levels.
            for (col, &has_next) in ancestors.iter().enumerate() {
                if !has_next {
                    continue;
                }
                let x = col_x(col);
                let color = hierarchy_level_color(col, is_dark);
                let mut p = PathBuilder::stroke(px(1.25));
                p.move_to(point(px(x), px(top)));
                p.line_to(point(px(x), px(bottom)));
                if let Ok(built) = p.build() {
                    window.paint_path(built, rgba(color));
                }
            }

            // 2. Parent level connector (vertical trunk + smooth rounded elbow + circular endpoint).
            if depth >= 1 {
                let parent_col = depth - 1;
                let x = col_x(parent_col);
                let color = hierarchy_level_color(parent_col, is_dark);
                let r = 5.0_f32;
                let arm_end = if is_dir {
                    (ox + TREE_BASE_X + depth as f32 * TREE_STEP_X - 3.5).round()
                } else {
                    (ox + TREE_BASE_X + depth as f32 * TREE_STEP_X + 1.5).round()
                };

                // Vertical continuation below the elbow if more siblings follow.
                if !is_last {
                    let mut cont = PathBuilder::stroke(px(1.25));
                    cont.move_to(point(px(x), px(mid_y - r)));
                    cont.line_to(point(px(x), px(bottom)));
                    if let Ok(built) = cont.build() {
                        window.paint_path(built, rgba(color));
                    }
                }

                // Vertical entry from top -> rounded quarter-circle -> horizontal arm.
                let mut elbow = PathBuilder::stroke(px(1.25));
                elbow.move_to(point(px(x), px(top)));
                elbow.line_to(point(px(x), px(mid_y - r)));
                elbow.curve_to(point(px(x + r), px(mid_y)), point(px(x), px(mid_y)));
                if arm_end > x + r {
                    elbow.line_to(point(px(arm_end), px(mid_y)));
                }
                if let Ok(built) = elbow.build() {
                    window.paint_path(built, rgba(color));
                }

                // Circular endpoint centered on the horizontal arm for both folders and files.
                paint_dot(window, arm_end.max(x + r), mid_y, 2.15, color);
            }

            // 3. Expanded folder stem: circular dot under the chevron leading straight
            //    into the first child's vertical line.
            if is_dir && is_expanded && has_visible_children {
                let x = col_x(depth);
                let color = hierarchy_level_color(depth, is_dark);
                let dot_y = (bottom - 3.5).max(mid_y + 5.0).round();
                paint_dot(window, x, dot_y, 2.0, color);
                let mut stem = PathBuilder::stroke(px(1.25));
                stem.move_to(point(px(x), px(dot_y)));
                stem.line_to(point(px(x), px(bottom)));
                if let Ok(built) = stem.build() {
                    window.paint_path(built, rgba(color));
                }
            }
        },
    )
    .absolute()
    .inset_0();

    let indent = TREE_BASE_X + depth as f32 * TREE_STEP_X;
    div()
        .id(format!("project-entry-{}", entry.path.display()))
        .relative()
        .w_full()
        .h(rem(TREE_ROW_H))
        .flex_shrink_0()
        .pl(rem(indent))
        .pr(rem(8.))
        .flex()
        .flex_row()
        .items_center()
        .gap(rem(5.))
        .cursor_pointer()
        .text_sm()
        .font_weight(WEIGHT_MEDIUM)
        .text_color(rgba(label_color))
        .whitespace_nowrap()
        .overflow_hidden()
        .when(is_active, |row| row.bg(rgba(t.bg_active)))
        .when(!is_active, |row| row.hover(|s| s.bg(rgba(t.bg_hover))))
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            let _ = root.update(cx, |root, cx| {
                if is_dir {
                    root.toggle_project_folder(path.clone(), cx);
                } else {
                    root.open_file_path(path.to_string_lossy().into_owned(), cx);
                }
            });
            cx.stop_propagation();
        })
        .child(guides)
        .when(is_dir, |row| {
            row.child(
                div()
                    .w(rem(12.))
                    .h(rem(12.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        svg()
                            .data(if is_expanded {
                                ICON_CHEVRON_DOWN
                            } else {
                                ICON_CHEVRON_RIGHT
                            })
                            .w(rem(11.))
                            .h(rem(11.))
                            .text_color(rgba(t.text_muted)),
                    ),
            )
        })
        .when(!is_dir, |row| row.child(div().w(rem(7.)).flex_shrink_0()))
        .child(
            svg()
                .data(icon_data)
                .w(rem(15.))
                .h(rem(15.))
                .flex_shrink_0()
                .text_color(rgba(icon_color)),
        )
        .child(
            div()
                .min_w(px(0.))
                .flex_1()
                .overflow_hidden()
                .text_ellipsis()
                .child(entry.name.clone()),
        )
        .into_any_element()
}

impl gpui::RenderOnce for DockView {
    fn render(self, window: &mut gpui::Window, cx: &mut App) -> impl gpui::IntoElement {
        let t = *crate::theme::active(cx);
        let root = self.root.clone();
        let side = self.side;
        let is_pdf_pages = self.visible == PanelKind::PdfPages;
        let body = self.render_body(window, cx);

        // Invisible overlay straddling the dock's inner edge: 2px over the
        // dock, 3px over the manuscript. No hover effect — the cursor
        // change is the only affordance, and the tab bar meets the dock
        // edge with zero gap.
        let root_move = self.root.clone();
        let root_up = self.root.clone();
        let handle = div()
            .id(self.divider_id())
            .absolute()
            .top(px(0.))
            .h_full()
            .w(rem(DOCK_HANDLE_WIDTH))
            .occlude()
            .cursor(CursorStyle::ResizeLeftRight)
            .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, window, cx| {
                let max = window.viewport_size().width.as_f32();
                let _ = root.update(cx, |root, cx| {
                    root.begin_dock_drag(side, ev.position.x.as_f32(), max, cx);
                });
                cx.stop_propagation();
            })
            .on_mouse_move(move |ev: &gpui::MouseMoveEvent, _, cx| {
                let _ = root_move.update(cx, |root, cx| {
                    root.drag_to(ev.position.x.as_f32(), cx);
                });
            })
            .on_mouse_up(MouseButton::Left, move |_, _, cx| {
                let _ = root_up.update(cx, |root, cx| {
                    root.end_drag(cx);
                });
            });
        let handle = match side {
            DockSide::Left => handle.right(rem(-4.)),
            // Keep the right-dock resize hitbox inside the dock. The
            // manuscript scrollbar owns the opposite edge of the seam.
            DockSide::Right => handle.left(px(0.)),
        };

        let panel = div()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(rgba(if side == DockSide::Left {
                t.bg_canvas
            } else {
                t.bg_sunken
            }))
            // 1px separator where the dock meets the tab bar / manuscript.
            .border_color(rgba(t.border_subtle))
            .when(side == DockSide::Left, |p| p.border_r_1())
            .when(side == DockSide::Right, |p| p.border_l_1())
            .when_some(self.header, |panel, header| panel.child(header))
            .child(
                div()
                    .id("dock-body-scroll")
                    .flex_1()
                    .min_h(px(0.))
                    .flex()
                    .flex_col()
                    .pt(rem(8.))
                    .pb(rem(8.))
                    .when(!is_pdf_pages, |d| d.overflow_y_scroll())
                    .when(is_pdf_pages, |d| d.overflow_hidden())
                    .child(body),
            );

        let panel = panel.when_some(self.footer, |panel, footer| panel.child(footer));

        // Fixed-width slot; the handle floats above the seam and adds no
        // layout width, so dock + tab bar always touch exactly.
        div()
            .relative()
            .w(px(self.width.max(0.0)))
            .h_full()
            .child(panel)
            .child(handle)
            .into_any_element()
    }
}
