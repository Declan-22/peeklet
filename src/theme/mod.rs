pub mod color;
pub mod state;
pub mod theme;

pub use state::{active, init, mode, toggle};
pub use theme::{
    FONT_MONO, FONT_PLAYFUL, FONT_SERIF, FONT_TEXT, FONT_UI, PAD_CARD, PAD_MENU, RADIUS_LG,
    RADIUS_MD, RADIUS_SM, RADIUS_XL, Theme, ThemeMode, WEIGHT_MEDIUM, lerp_rgb, with_alpha,
};

/// Convert a design-time pixel value (at 100% UI scale, where 1rem = 16px)
/// into `gpui::Rems` so it scales proportionally with `window.set_rem_size`.
#[inline]
pub fn rem(px_at_100: f32) -> gpui::Rems {
    gpui::rems(px_at_100 / 16.0)
}
