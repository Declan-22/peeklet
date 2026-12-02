//! Shared UI widgets for Settings and confirmation modals.

use gpui::{AnyElement, App, FontWeight, MouseButton, WeakEntity, div, prelude::*, rgba};

use crate::theme::{Theme, WEIGHT_MEDIUM, rem};

use super::root::RootView;

pub(super) fn settings_tab_button(
    t: Theme,
    shell: WeakEntity<RootView>,
    index: usize,
    label: &'static str,
    active: bool,
) -> AnyElement {
    div()
        .id(format!("settings-tab-{}", index))
        .w_full()
        .px(rem(10.))
        .py(rem(6.))
        .rounded(rem(7.))
        .cursor_pointer()
        .text_sm()
        .font_weight(if active {
            WEIGHT_MEDIUM
        } else {
            FontWeight::NORMAL
        })
        .text_color(rgba(if active {
            t.text_primary
        } else {
            t.text_secondary
        }))
        .border_1()
        .border_color(rgba(if active { t.border_color } else { 0x00000000 }))
        .bg(rgba(if active { t.bg_hover } else { 0x00000000 }))
        .hover(|s| s.bg(rgba(t.bg_hover)))
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            let _ = shell.update(cx, |root, cx| {
                root.settings_tab = index;
                cx.notify();
            });
        })
        .child(label)
        .into_any_element()
}

pub(super) fn settings_toggle(
    t: Theme,
    shell: WeakEntity<RootView>,
    label: &'static str,
    description: &'static str,
    value: bool,
    kind: &'static str,
    divider: bool,
) -> AnyElement {
    let shell2 = shell.clone();
    let mut row = div()
        .w_full()
        .py(rem(12.))
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(rem(16.));
    if divider {
        row = row.border_b_1().border_color(rgba(t.border_color));
    }
    row.child(
        div()
            .flex()
            .flex_col()
            .gap(rem(2.))
            .child(
                div()
                    .text_sm()
                    .font_weight(WEIGHT_MEDIUM)
                    .text_color(rgba(t.text_primary))
                    .child(label),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgba(t.text_secondary))
                    .child(description),
            ),
    )
    .child(
        div()
            .id(format!("settings-toggle-{}", label))
            .relative()
            .flex_shrink_0()
            .w(rem(36.))
            .h(rem(20.))
            .rounded(rem(10.))
            .cursor_pointer()
            .border_1()
            .border_color(rgba(if value {
                t.accent
            } else {
                t.border_strong
            }))
            .bg(rgba(if value { t.accent } else { t.bg_hover }))
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                let _ = shell2.update(cx, |root, cx| match kind {
                    "wrap_text" => root.set_wrap_text_files(!value, cx),
                    "wrap_code" => root.set_wrap_code_files(!value, cx),
                    "line_numbers" => root.set_line_numbers(!value, cx),
                    "syntax_highlighting" => root.set_syntax_highlighting(!value, cx),
                    "windows_open_with" => root.set_windows_open_with(!value, cx),
                    _ => {}
                });
            })
            .child(
                div()
                    .absolute()
                    .top(rem(2.))
                    .left(rem(if value { 18.0 } else { 2.0 }))
                    .w(rem(14.))
                    .h(rem(14.))
                    .rounded(rem(7.))
                    .bg(rgba(if value { 0xffffffff } else { t.text_secondary })),
            ),
    )
    .into_any_element()
}

pub(super) fn modal_button(
    t: Theme,
    label: &'static str,
    _primary: bool,
    on_click: impl Fn(&mut App) + 'static + Clone,
) -> AnyElement {
    let cb = on_click.clone();
    div()
        .id(format!("modal-{}", label))
        .flex_1()
        .flex()
        .items_center()
        .justify_center()
        .px(rem(12.))
        .py(rem(4.))
        .rounded(rem(10.))
        .cursor_pointer()
        .border_1()
        .border_color(rgba(t.border_subtle))
        .bg(rgba(t.bg_hover))
        .hover(|s| {
            s.bg(rgba(t.bg_sunken))
                .border_color(rgba(t.border_color))
        })
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            cb(cx);
        })
        .child(label)
        .into_any_element()
}
