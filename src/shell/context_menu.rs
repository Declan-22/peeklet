//! Reusable right-click context menu matching `dropdown.rs` styling and
//! pure opacity fade-in animation.

use gpui::{AnyElement, App, MouseButton, WeakEntity, Window, div, prelude::*, px, rgba};

use super::dropdown::{ENTRY_HEIGHT, PANEL_PADDING_X, PANEL_PADDING_Y, SEPARATOR_HEIGHT};
use super::root::RootView;
use crate::theme::{Theme, WEIGHT_MEDIUM, rem, with_alpha};

const ITEM_GAP: f32 = 2.0;
const ITEM_PADDING_X: f32 = 6.0;

pub struct ContextMenuItem {
    pub id: &'static str,
    pub label: &'static str,
    pub disabled: bool,
    pub hover_fade: f32,
    pub on_click: Box<dyn Fn(&mut Window, &mut App)>,
}

pub enum ContextMenuEntry {
    Item(ContextMenuItem),
    Separator,
}

/// Renders a positioned popup context menu clamped inside `window.viewport_size()`,
/// wrapped in a full-screen click-away dismiss backdrop.
pub fn render_context_menu(
    root: WeakEntity<RootView>,
    raw_x: f32,
    raw_y: f32,
    width: f32,
    progress: f32,
    entries: Vec<ContextMenuEntry>,
    on_dismiss: impl Fn(&mut Window, &mut App) + Clone + 'static,
    window: &Window,
    t: &Theme,
) -> AnyElement {
    let opacity = progress.clamp(0.0, 1.0);
    let entry_count = entries.len();
    let content_h: f32 = entries
        .iter()
        .map(|e| match e {
            ContextMenuEntry::Item(_) => ENTRY_HEIGHT,
            ContextMenuEntry::Separator => SEPARATOR_HEIGHT,
        })
        .sum();
    let est_h = PANEL_PADDING_Y * 2.0
        + content_h
        + entry_count.saturating_sub(1) as f32 * ITEM_GAP
        + 2.0;

    let scale = window.rem_size().as_f32() / 16.0;
    let vp = window.viewport_size();
    let max_x = (vp.width.as_f32() - width * scale - 8.0).max(8.0);
    let max_y = (vp.height.as_f32() - est_h * scale - 8.0).max(8.0);
    let x = raw_x.clamp(8.0, max_x);
    let y = raw_y.clamp(8.0, max_y);

    let mut panel = div()
        .occlude()
        .absolute()
        .left(px(x))
        .top(px(y))
        .w(rem(width))
        .flex()
        .flex_col()
        .px(rem(PANEL_PADDING_X))
        .py(rem(PANEL_PADDING_Y))
        .gap(rem(ITEM_GAP))
        .bg(rgba(t.bg_canvas))
        .border_1()
        .border_color(rgba(t.border_subtle))
        .rounded(rem(10.))
        .shadow(vec![t.shadow_lg()])
        .opacity(opacity)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation());

    for entry in entries {
        match entry {
            ContextMenuEntry::Separator => {
                panel = panel.child(
                    div()
                        .h(px(1.))
                        .mx(rem(10.))
                        .my(rem(5.))
                        .bg(rgba(t.border_subtle)),
                );
            }
            ContextMenuEntry::Item(item) => {
                let on_click = item.on_click;
                let disabled = item.disabled;
                let fg = if disabled {
                    t.text_faint
                } else {
                    t.text_primary
                };
                let fade_key = format!("ctx-item-{}", item.id);
                let hov = if disabled { 0.0 } else { item.hover_fade };

                let mut row = div()
                    .id(item.id)
                    .flex()
                    .flex_row()
                    .items_center()
                    .h(rem(ENTRY_HEIGHT))
                    .px(rem(ITEM_PADDING_X))
                    .rounded(rem(8.))
                    .text_sm()
                    .font_weight(WEIGHT_MEDIUM)
                    .text_color(rgba(fg))
                    .whitespace_nowrap()
                    .bg(rgba(with_alpha(t.bg_hover, hov)))
                    .child(item.label);

                if !disabled {
                    let root_hover = root.clone();
                    row = row
                        .cursor_pointer()
                        .on_hover(move |hovered, _, cx| {
                            let target = if *hovered { 1.0 } else { 0.0 };
                            let _ = root_hover.update(cx, |root, cx| {
                                root.animate_fade(&fade_key, target, cx);
                            });
                        })
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            on_click(window, cx);
                            cx.stop_propagation();
                        });
                }

                panel = panel.child(row);
            }
        }
    }

    let dismiss_left = on_dismiss.clone();
    let dismiss_right = on_dismiss;
    div()
        .absolute()
        .top(px(0.))
        .bottom(px(0.))
        .left(px(0.))
        .right(px(0.))
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            dismiss_left(window, cx);
        })
        .on_mouse_down(MouseButton::Right, move |_, window, cx| {
            dismiss_right(window, cx);
        })
        .child(panel)
        .into_any_element()
}
