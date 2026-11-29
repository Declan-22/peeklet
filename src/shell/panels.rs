//! Panel registry: every sidebar panel, dockable in either dock.
//!
//! Only the file tree survives from the manuscript era. The file-preview
//! panels (info, image tools, PDF page strip, color palette) land here as
//! the viewers for each file type are built.

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum PanelKind {
    /// Tree of files on disk; clicking a file previews it.
    Files,
    /// Metadata for the active file.
    Info,
    PdfPages,
}

impl PanelKind {
    /// Every registered panel. The bottom bar and the file-type viewers
    /// both enumerate panels through this list.
    #[allow(dead_code)]
    pub fn all() -> [PanelKind; 3] {
        [PanelKind::Files, PanelKind::Info, PanelKind::PdfPages]
    }

    /// Stable storage key for persistence.
    pub fn key(self) -> &'static str {
        match self {
            PanelKind::Files => "files",
            PanelKind::Info => "info",
            PanelKind::PdfPages => "pdf-pages",
        }
    }

    pub fn from_key(s: &str) -> Option<PanelKind> {
        match s {
            "files" => Some(PanelKind::Files),
            "info" => Some(PanelKind::Info),
            "pdf-pages" => Some(PanelKind::PdfPages),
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
            PanelKind::Info => ICON_INFO,
            PanelKind::PdfPages => ICON_PDF,
        }
    }
}

pub const ICON_FILES: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24">
	<path d="M0 0h24v24H0z" fill="none" />
	<g fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.5">
		<path d="M17 10.5A2.5 2.5 0 0 0 14.5 8H13c-.6 0-1.1-.3-1.4-.8l-.6-.9c-.3-.5-.8-.8-1.4-.8H8a3 3 0 0 0-3 3v7a3 3 0 0 0 3 3" />
		<path d="M8 18.5h7.4c.8 0 1.5-.5 1.8-1.2l1.6-4.3c.4-1-.3-2-1.3-2h-7.3c-.8 0-1.5.5-1.8 1.2L6 17.6" />
	</g>
</svg>"#;

pub const ICON_INFO: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 256 256">
	<path d="M0 0h256v256H0z" fill="none" />
	<path fill="currentColor" d="M128 24a104 104 0 1 0 104 104A104.11 104.11 0 0 0 128 24m0 192a88 88 0 1 1 88-88a88.1 88.1 0 0 1-88 88m16-40a8 8 0 0 1-8 8a16 16 0 0 1-16-16v-40a8 8 0 0 1 0-16a16 16 0 0 1 16 16v40a8 8 0 0 1-8 8m-32-92a12 12 0 1 1 12 12a12 12 0 0 1-12-12" />
</svg>"#;

pub const ICON_PDF: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24">
	<path d="M0 0h24v24H0z" fill="none" />
	<path fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.5" d="M6 3.5h7l5 5V20a.5.5 0 0 1-.5.5h-11A.5.5 0 0 1 6 20zM13 3.5V9h5M8.5 15.5v-3h1a1 1 0 0 1 0 2h-1m3 1v-3h1a1.5 1.5 0 0 1 0 3zm4-3v3m0-1.5h1.5" />
</svg>"#;
