//! Panel registry: every sidebar panel, dockable in either dock.
//!
//! Only the file tree survives from the manuscript era. The file-preview
//! panels (info, image tools, PDF page strip, color palette) land here as
//! the viewers for each file type are built.

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum PanelKind {
    /// Tree of files on disk; clicking a file previews it.
    Files,
    /// Saved bookmarked tabs for quick reopening.
    Bookmarks,
    /// Local version history timeline for the active file.
    History,
    /// Metadata for the active file.
    Info,
    PdfPages,
    /// Non-destructive Camera Raw Light & Color adjustments for image files.
    CameraRaw,
    /// Saved eyedropper color palettes grouped by source image file.
    ColorPalette,
}

impl PanelKind {
    /// Every registered panel. The bottom bar and the file-type viewers
    /// both enumerate panels through this list.
    #[allow(dead_code)]
    pub fn all() -> [PanelKind; 7] {
        [
            PanelKind::Files,
            PanelKind::Bookmarks,
            PanelKind::History,
            PanelKind::Info,
            PanelKind::PdfPages,
            PanelKind::CameraRaw,
            PanelKind::ColorPalette,
        ]
    }

    /// Stable storage key for persistence.
    pub fn key(self) -> &'static str {
        match self {
            PanelKind::Files => "files",
            PanelKind::Bookmarks => "bookmarks",
            PanelKind::History => "history",
            PanelKind::Info => "info",
            PanelKind::PdfPages => "pdf-pages",
            PanelKind::CameraRaw => "camera-raw",
            PanelKind::ColorPalette => "color-palette",
        }
    }

    pub fn from_key(s: &str) -> Option<PanelKind> {
        match s {
            "files" => Some(PanelKind::Files),
            "bookmarks" => Some(PanelKind::Bookmarks),
            "history" => Some(PanelKind::History),
            "info" => Some(PanelKind::Info),
            "pdf-pages" => Some(PanelKind::PdfPages),
            "camera-raw" => Some(PanelKind::CameraRaw),
            "color-palette" => Some(PanelKind::ColorPalette),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DockSide {
    Left,
    Right,
}

impl PanelKind {
    #[allow(dead_code)]
    pub fn icon(self) -> &'static [u8] {
        match self {
            PanelKind::Files => ICON_FILES,
            PanelKind::Bookmarks => ICON_BOOKMARKS,
            PanelKind::History => ICON_HISTORY,
            PanelKind::Info => ICON_INFO,
            PanelKind::PdfPages => ICON_PDF,
            PanelKind::CameraRaw => ICON_CAMERA_RAW,
            PanelKind::ColorPalette => ICON_COLOR_PALETTE,
        }
    }
}

pub const ICON_COLOR_PALETTE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24">
	<path d="M0 0h24v24H0z" fill="none" />
	<g fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="2">
		<path fill="currentColor" fill-opacity=".4" d="M2 17L2 5C2 3.3431 3.3431 2 5 2L9 2C10.6569 2 12 3.3431 12 5L12 17C12 19.7614 9.7614 22 7 22C4.2386 22 2 19.7614 2 17Z" stroke="none" />
		<path d="M3 17L3 5C3 3.8954 3.8954 3 5 3L9 3C10.1046 3 11 3.8954 11 5L11 17C11 19.2091 9.2091 21 7 21C4.7909 21 3 19.2091 3 17ZM10.0642 19.5712L17.7776 10.3786C18.4876 9.5325 18.3773 8.271 17.5311 7.561L14.4669 4.9898C13.6208 4.2798 12.3593 4.3902 11.6493 5.2363L11 6.0101M7.6946 20.9392L19.347 18.8846C20.4348 18.6928 21.1611 17.6555 20.9693 16.5677L20.2748 12.6285C20.0829 11.5407 19.0456 10.8143 17.9578 11.0061L17.1284 11.1524" />
		<path fill="currentColor" d="M6 17C6 17.5523 6.4477 18 7 18C7.5523 18 8 17.5523 8 17C8 16.4477 7.5523 16 7 16C6.4477 16 6 16.4477 6 17Z" stroke="none" />
	</g>
</svg>"#;

pub const ICON_CAMERA_RAW: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24">
	<path d="M0 0h24v24H0z" fill="none" />
	<g fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="2">
		<path fill="currentColor" fill-opacity=".4" d="M9 3L11 3C13.2091 3 15 4.7909 15 7C15 9.2091 13.2091 11 11 11L9 11C6.7909 11 5 9.2091 5 7C5 4.7909 6.7909 3 9 3ZM13 13L15 13C17.2091 13 19 14.7909 19 17C19 19.2091 17.2091 21 15 21L13 21C10.7909 21 9 19.2091 9 17C9 14.7909 10.7909 13 13 13Z" stroke="none" />
		<path d="M6 7C6 5.3431 7.3431 4 9 4L11 4C12.6569 4 14 5.3431 14 7C14 8.6569 12.6569 10 11 10L9 10C7.3431 10 6 8.6569 6 7ZM10 17C10 15.3431 11.3431 14 13 14L15 14C16.6569 14 18 15.3431 18 17C18 18.6569 16.6569 20 15 20L13 20C11.3431 20 10 18.6569 10 17ZM3 7H6M14 7H21M3 17H10M18 17H21" />
	</g>
</svg>"#;

pub const ICON_FILES: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24">
	<path d="M0 0h24v24H0z" fill="none" />
	<g fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.75">
		<path fill="currentColor" fill-opacity=".2" fill-rule="evenodd" d="m5 20l2.18-7.42a1.5 1.5 0 0 1 1.44-1.08H19.5a1.5 1.5 0 0 1 1.43 1.92l-1.51 5.14A2 2 0 0 1 17.5 20Z" stroke="none" />
		<path fill="currentColor" fill-opacity=".2" fill-rule="evenodd" d="M5 20a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2h4l2 2h6a2 2 0 0 1 2 2v2.5H8.62a1.5 1.5 0 0 0-1.44 1.08z" class="wm-a" stroke="none" />
		<path d="M5 20a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2h4l2 2h6a2 2 0 0 1 2 2v2.5" class="wm-a" />
		<path d="m5 20l2.18-7.42a1.5 1.5 0 0 1 1.44-1.08H19.5a1.5 1.5 0 0 1 1.43 1.92l-1.51 5.14A2 2 0 0 1 17.5 20Z" />
	</g>
</svg>"#;

pub const ICON_INFO: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 256 256">
	<path d="M0 0h256v256H0z" fill="none" />
	<path fill="currentColor" d="M128 24a104 104 0 1 0 104 104A104.11 104.11 0 0 0 128 24m0 192a88 88 0 1 1 88-88a88.1 88.1 0 0 1-88 88m16-40a8 8 0 0 1-8 8a16 16 0 0 1-16-16v-40a8 8 0 0 1 0-16a16 16 0 0 1 16 16v40a8 8 0 0 1-8 8m-32-92a12 12 0 1 1 12 12a12 12 0 0 1-12-12" />
</svg>"#;

pub const ICON_PDF: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24">
	<path d="M0 0h24v24H0z" fill="none" />
	<path fill="currentColor" fill-opacity=".25" fill-rule="evenodd" d="M3.36 9.68 Q3.36 7.68 5.36 7.68 L18.64 7.68 Q20.64 7.68 20.64 9.68 L20.64 14.32 Q20.64 16.32 18.64 16.32 L5.36 16.32 Q3.36 16.32 3.36 14.32 Z" class="secondary" />
	<g fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.75" class="primary">
		<path d="M3.36 9.68 Q3.36 7.68 5.36 7.68 L18.64 7.68 Q20.64 7.68 20.64 9.68 L20.64 14.32 Q20.64 16.32 18.64 16.32 L5.36 16.32 Q3.36 16.32 3.36 14.32 Z" />
		<path d="M6.6 3.9 L 17.4 3.9" />
		<path d="M6.6 20.1 L 17.4 20.1" />
	</g>
</svg>"#;

pub const ICON_BOOKMARKS: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24">
	<path d="M0 0h24v24H0z" fill="none" />
	<g fill="none">
		<path fill="currentColor" d="M4.62 6.41c0-1.88 0-2.83.58-3.41c.6-.59 1.53-.59 3.42-.59h6.76c1.89 0 2.83 0 3.42.59c.58.58.58 1.53.58 3.41v10.16c0 2.3 0 3.46-.52 4.03a2 2 0 0 1-1.31.65c-.77.06-1.69-.64-3.52-2.04c-.77-.59-1.15-.88-1.58-.98a2 2 0 0 0-.87 0c-.43.1-.82.39-1.59.98c-1.85 1.41-2.78 2.12-3.56 2.05a2 2 0 0 1-1.28-.64c-.53-.57-.53-1.74-.53-4.06z" opacity=".2" />
		<path stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.5" d="M13.72 18.84c-.68-.6-1.02-.92-1.41-1a2 2 0 0 0-.62 0c-.4.08-.73.4-1.41 1c-2.04 1.83-3.06 2.75-3.94 2.66A2 2 0 0 1 5.2 21c-.65-.6-.65-1.97-.65-4.7V9.87c0-3.26 0-4.88.89-5.98a4 4 0 0 1 .6-.6c1.1-.89 2.72-.89 5.97-.89s4.88 0 5.98.9a4 4 0 0 1 .6.59c.88 1.1.88 2.72.88 5.98v6.4c0 2.74 0 4.11-.65 4.7a2 2 0 0 1-1.15.52c-.88.09-1.9-.83-3.94-2.66" />
	</g>
</svg>"#;

pub const ICON_UNBOOKMARK: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24">
	<path d="M0 0h24v24H0z" fill="none" />
	<g fill="none">
		<path stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.5" d="M8.77 10.22h6.46" />
		<path fill="currentColor" d="M4.62 6.41c0-1.88 0-2.83.58-3.41c.6-.59 1.53-.59 3.42-.59h6.76c1.89 0 2.83 0 3.42.59c.58.58.58 1.53.58 3.41v10.16c0 2.3 0 3.46-.52 4.03a2 2 0 0 1-1.31.65c-.77.06-1.69-.64-3.52-2.04c-.77-.59-1.15-.88-1.58-.98a2 2 0 0 0-.87 0c-.43.1-.82.39-1.59.98c-1.85 1.41-2.78 2.12-3.56 2.04a2 2 0 0 1-1.28-.63c-.53-.57-.53-1.74-.53-4.06z" opacity=".2" />
		<path stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.5" d="M13.72 18.84c-.68-.61-1.02-.92-1.41-1a2 2 0 0 0-.62 0c-.4.08-.73.39-1.41 1c-2.04 1.83-3.06 2.75-3.94 2.66A2 2 0 0 1 5.2 21c-.65-.6-.65-1.97-.65-4.7V9.87c0-3.26 0-4.88.89-5.98a4 4 0 0 1 .6-.6c1.1-.89 2.72-.89 5.97-.89s4.88 0 5.98.9a4 4 0 0 1 .6.59c.88 1.1.88 2.72.88 5.98v6.4c0 2.74 0 4.11-.65 4.7a2 2 0 0 1-1.15.52c-.88.09-1.9-.83-3.94-2.66" />
	</g>
</svg>"#;

pub const ICON_BOOKMARKS_EMPTY: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24">
	<path d="M0 0h24v24H0z" fill="none" />
	<g fill="none">
		<path stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.05" d="m2.74 2.74l18.52 18.52" />
		<path fill="currentColor" d="M4.62 9.8c0-3.18 0-4.77.85-5.85a4 4 0 0 1 .68-.69c1.09-.85 2.68-.85 5.85-.85s4.76 0 5.85.85a4 4 0 0 1 .68.69c.85 1.08.85 2.67.85 5.84v6.78c0 2.3 0 3.46-.52 4.03a2 2 0 0 1-1.31.65c-.77.06-1.69-.64-3.52-2.04c-.77-.59-1.15-.88-1.58-.98a2 2 0 0 0-.87 0c-.43.1-.82.39-1.59.98c-1.85 1.41-2.78 2.12-3.56 2.04a2 2 0 0 1-1.28-.63c-.53-.57-.53-1.74-.53-4.06z" opacity=".2" />
		<path stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.05" d="M19.39 19.36c-.08.8-.24 1.32-.58 1.63a2 2 0 0 1-1.15.51c-.88.09-1.9-.83-3.94-2.66c-.68-.61-1.02-.92-1.41-1a2 2 0 0 0-.62 0c-.4.08-.73.39-1.41 1c-2.04 1.83-3.06 2.75-3.94 2.66A2 2 0 0 1 5.2 21c-.65-.6-.65-1.97-.65-4.7V9.87c0-2.42-.01-3.88.35-4.95m14.56 10.34V9.88c0-3.26 0-4.88-.89-5.98a4 4 0 0 0-.6-.6c-1.1-.89-2.72-.89-5.97-.89c-2.38 0-3.9 0-4.96.35" />
	</g>
</svg>"#;

pub const ICON_HISTORY: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24">
	<path d="M0 0h24v24H0z" fill="none" />
	<path fill="currentColor" fill-opacity=".25" fill-rule="evenodd" d="M9.29 3.1 L15.14 3.1 A2.62 2.62 0 0 1 17.76 5.72 L17.76 15.24 Q17.76 17.24 15.76 17.24 L13.04 17.24 Q12.52 17.24 12.52 17.76 L12.52 18.28 A2.62 2.62 0 0 1 7.29 18.28 L7.29 5.1 Q7.29 3.1 9.29 3.1 Z" class="secondary" />
	<g fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.75" class="primary">
		<path d="M17.76 17.24 L17.76 5.72 A2.62 2.62 0 0 0 15.14 3.1 L4.67 3.1" />
		<path d="M4.67 3.1 A2.62 2.62 0 0 1 7.29 5.72 L7.29 18.28 A2.62 2.62 0 0 0 9.91 20.9" />
		<path d="M4.67 3.1 A2.62 2.62 0 0 0 2.05 5.72 L2.05 6.81 Q2.05 7.81 3.05 7.81 L7.29 7.81" />
		<path d="M9.91 20.9 L19.33 20.9 A2.62 2.62 0 0 0 21.95 18.28 L21.95 17.76 Q21.95 17.24 21.43 17.24 L13.04 17.24 Q12.52 17.24 12.52 17.76 L12.52 18.28 A2.62 2.62 0 0 1 9.91 20.9" />
		<path d="M10.74 8.34 L 14.3 8.34" />
		<path d="M10.74 12.52 L 14.3 12.52" />
	</g>
</svg>"#;

pub const ICON_HISTORY_EMPTY: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24">
	<path d="M0 0h24v24H0z" fill="none" />
	<path fill="currentColor" fill-opacity=".25" fill-rule="evenodd" d="M9.29 3.1 L15.14 3.1 A2.62 2.62 0 0 1 17.76 5.72 L17.76 15.24 Q17.76 17.24 15.76 17.24 L13.04 17.24 Q12.52 17.24 12.52 17.76 L12.52 18.28 A2.62 2.62 0 0 1 7.29 18.28 L7.29 5.1 Q7.29 3.1 9.29 3.1 Z" class="secondary" />
	<g fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.05" class="primary">
		<path d="M17.76 17.24 L17.76 5.72 A2.62 2.62 0 0 0 15.14 3.1 L4.67 3.1" />
		<path d="M4.67 3.1 A2.62 2.62 0 0 1 7.29 5.72 L7.29 18.28 A2.62 2.62 0 0 0 9.91 20.9" />
		<path d="M4.67 3.1 A2.62 2.62 0 0 0 2.05 5.72 L2.05 6.81 Q2.05 7.81 3.05 7.81 L7.29 7.81" />
		<path d="M9.91 20.9 L19.33 20.9 A2.62 2.62 0 0 0 21.95 18.28 L21.95 17.76 Q21.95 17.24 21.43 17.24 L13.04 17.24 Q12.52 17.24 12.52 17.76 L12.52 18.28 A2.62 2.62 0 0 1 9.91 20.9" />
		<path d="M10.74 8.34 L 14.3 8.34" />
		<path d="M10.74 12.52 L 14.3 12.52" />
	</g>
</svg>"#;
