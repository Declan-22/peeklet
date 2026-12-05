//! Shared UI widgets for Settings and confirmation modals.

use gpui::{
    AnyElement, App, FontWeight, MouseButton, ScrollHandle, WeakEntity, deferred, div, prelude::*,
    px, rgba, svg,
};

use crate::theme::{Theme, ThemeMode, WEIGHT_MEDIUM, lerp_rgb, rem};

use super::root::RootView;

const ICON_SEARCH: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24">
	<path d="M0 0h24v24H0z" fill="none" />
	<g fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.75">
		<circle cx="11" cy="11" r="7" />
		<path d="m20 20-3.5-3.5" />
	</g>
</svg>"#;

const ICON_CLOSE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1em" height="1em" viewBox="0 0 24 24">
	<path d="M0 0h24v24H0z" fill="none" />
	<path fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.75" d="M18 6 6 18M6 6l12 12" />
</svg>"#;

pub(super) struct SettingsModalState<'a> {
    pub tab: usize,
    pub is_dark: bool,
    pub ui_scale: f32,
    pub windows_open_with: bool,
    pub windows_open_with_t: f32,
    pub wrap_text: bool,
    pub wrap_text_t: f32,
    pub wrap_code: bool,
    pub wrap_code_t: f32,
    pub line_numbers: bool,
    pub line_numbers_t: f32,
    pub syntax_highlighting: bool,
    pub syntax_highlighting_t: f32,
    pub shortcut_query: &'a str,
    pub shortcut_search_focused: bool,
    pub caret_visible: bool,
    pub scroll_handle: &'a ScrollHandle,
    pub progress: f32,
}

struct ShortcutEntry {
    label: &'static str,
    keys: &'static [&'static str],
}

struct ShortcutGroup {
    title: &'static str,
    entries: &'static [ShortcutEntry],
}

const SHORTCUT_GROUPS: &[ShortcutGroup] = &[
    ShortcutGroup {
        title: "Global & Navigation",
        entries: &[
            ShortcutEntry {
                label: "Open File",
                keys: &["Ctrl + O"],
            },
            ShortcutEntry {
                label: "Save File / Snapshot Version",
                keys: &["Ctrl + S"],
            },
            ShortcutEntry {
                label: "Close Active Tab",
                keys: &["Ctrl + W"],
            },
            ShortcutEntry {
                label: "Next Tab",
                keys: &["Ctrl + Tab", "Ctrl + PageDown"],
            },
            ShortcutEntry {
                label: "Previous Tab",
                keys: &["Ctrl + Shift + Tab", "Ctrl + PageUp"],
            },
            ShortcutEntry {
                label: "Find in File",
                keys: &["Ctrl + F"],
            },
            ShortcutEntry {
                label: "Global Search",
                keys: &["Ctrl + Shift + F"],
            },
            ShortcutEntry {
                label: "Next Search Match",
                keys: &["Enter"],
            },
            ShortcutEntry {
                label: "Previous Search Match",
                keys: &["Shift + Enter"],
            },
            ShortcutEntry {
                label: "Open Global Search Match",
                keys: &["Alt + Enter"],
            },
            ShortcutEntry {
                label: "Close Search / Diff Preview",
                keys: &["Escape"],
            },
        ],
    },
    ShortcutGroup {
        title: "Editing & Multi-Cursor",
        entries: &[
            ShortcutEntry {
                label: "Undo",
                keys: &["Ctrl + Z"],
            },
            ShortcutEntry {
                label: "Redo",
                keys: &["Ctrl + Shift + Z"],
            },
            ShortcutEntry {
                label: "Cut",
                keys: &["Ctrl + X"],
            },
            ShortcutEntry {
                label: "Copy",
                keys: &["Ctrl + C"],
            },
            ShortcutEntry {
                label: "Paste",
                keys: &["Ctrl + V"],
            },
            ShortcutEntry {
                label: "Select All",
                keys: &["Ctrl + A"],
            },
            ShortcutEntry {
                label: "Select Next Occurrence",
                keys: &["Ctrl + D"],
            },
            ShortcutEntry {
                label: "Add Cursor Above",
                keys: &["Ctrl + Shift + ↑"],
            },
            ShortcutEntry {
                label: "Add Cursor Below",
                keys: &["Ctrl + Shift + ↓"],
            },
            ShortcutEntry {
                label: "Clear Extra Cursors",
                keys: &["Escape"],
            },
            ShortcutEntry {
                label: "Move Line Up",
                keys: &["Alt + ↑"],
            },
            ShortcutEntry {
                label: "Move Line Down",
                keys: &["Alt + ↓"],
            },
            ShortcutEntry {
                label: "Duplicate Line",
                keys: &["Ctrl + Shift + D"],
            },
            ShortcutEntry {
                label: "Delete Line",
                keys: &["Ctrl + Shift + K"],
            },
            ShortcutEntry {
                label: "Toggle Line Comment",
                keys: &["Ctrl + /"],
            },
            ShortcutEntry {
                label: "Indent Line",
                keys: &["Ctrl + ]"],
            },
            ShortcutEntry {
                label: "Outdent Line",
                keys: &["Ctrl + ["],
            },
            ShortcutEntry {
                label: "Move Word Left",
                keys: &["Ctrl + ←"],
            },
            ShortcutEntry {
                label: "Move Word Right",
                keys: &["Ctrl + →"],
            },
        ],
    },
    ShortcutGroup {
        title: "Markdown",
        entries: &[
            ShortcutEntry {
                label: "Bold",
                keys: &["Ctrl + B"],
            },
            ShortcutEntry {
                label: "Italic",
                keys: &["Ctrl + I"],
            },
            ShortcutEntry {
                label: "Inline Code",
                keys: &["Ctrl + E"],
            },
            ShortcutEntry {
                label: "Strikethrough",
                keys: &["Ctrl + Shift + S", "Ctrl + Shift + X"],
            },
            ShortcutEntry {
                label: "Insert Link",
                keys: &["Ctrl + K"],
            },
            ShortcutEntry {
                label: "Ordered List",
                keys: &["Ctrl + Shift + 7"],
            },
            ShortcutEntry {
                label: "Bullet List",
                keys: &["Ctrl + Shift + 8"],
            },
            ShortcutEntry {
                label: "Toggle Task List",
                keys: &["Ctrl + L", "Ctrl + Shift + 9"],
            },
            ShortcutEntry {
                label: "Toggle Checkbox on Current Line",
                keys: &["Ctrl + Enter"],
            },
        ],
    },
    ShortcutGroup {
        title: "Typst",
        entries: &[
            ShortcutEntry {
                label: "Strong (Bold)",
                keys: &["Ctrl + B"],
            },
            ShortcutEntry {
                label: "Emphasis (Italic)",
                keys: &["Ctrl + I"],
            },
            ShortcutEntry {
                label: "Raw / Inline Code",
                keys: &["Ctrl + E"],
            },
        ],
    },
    ShortcutGroup {
        title: "Images",
        entries: &[
            ShortcutEntry {
                label: "Select Tool",
                keys: &["1"],
            },
            ShortcutEntry {
                label: "Pen Tool",
                keys: &["2"],
            },
            ShortcutEntry {
                label: "Highlighter Tool",
                keys: &["3"],
            },
            ShortcutEntry {
                label: "Eraser Tool",
                keys: &["4"],
            },
            ShortcutEntry {
                label: "Shapes Tool",
                keys: &["5"],
            },
            ShortcutEntry {
                label: "Crop Tool",
                keys: &["6"],
            },
            ShortcutEntry {
                label: "Eyedropper Tool",
                keys: &["7"],
            },
            ShortcutEntry {
                label: "Apply Crop",
                keys: &["Enter"],
            },
            ShortcutEntry {
                label: "Cancel Crop / Close Tool Popup",
                keys: &["Escape"],
            },
        ],
    },
    ShortcutGroup {
        title: "PDF",
        entries: &[
            ShortcutEntry {
                label: "Copy Selected Text or Pages",
                keys: &["Ctrl + C"],
            },
            ShortcutEntry {
                label: "Paste Copied Pages",
                keys: &["Ctrl + V"],
            },
            ShortcutEntry {
                label: "Select All Text",
                keys: &["Ctrl + A"],
            },
            ShortcutEntry {
                label: "Select Range of Pages",
                keys: &["Shift + Click"],
            },
            ShortcutEntry {
                label: "Toggle Page Selection",
                keys: &["Ctrl + Click"],
            },
        ],
    },
];

pub(super) fn render_settings_modal(
    t: Theme,
    shell: WeakEntity<RootView>,
    state: SettingsModalState<'_>,
) -> AnyElement {
    let shell_backdrop = shell.clone();
    let shell_close = shell.clone();
    let shell_blur = shell.clone();

    let (title, subtitle) = match state.tab {
        0 => (
            "General",
            "Appearance, interface scaling, and system integration.",
        ),
        1 => (
            "Formatting",
            "Line wrapping, editor gutters, and syntax display.",
        ),
        _ => (
            "Shortcuts",
            "Keyboard shortcuts for quick navigation and control.",
        ),
    };

    let body: AnyElement = match state.tab {
        0 => render_general_tab(t, shell.clone(), &state),
        1 => render_formatting_tab(t, shell.clone(), &state),
        _ => render_shortcuts_tab(t, shell.clone(), &state),
    };

    let p = state.progress.clamp(0.0, 1.0);
    deferred(
        div()
            .absolute()
            .inset_0()
            .occlude()
            .opacity(p)
            .bg(rgba(0x00000040))
            .p(rem(24.))
            .flex()
            .items_center()
            .justify_center()
            .on_scroll_wheel(|_, _, cx| {
                cx.stop_propagation();
            })
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                let _ = shell_backdrop.update(cx, |root, cx| {
                    root.set_settings_open(false, cx);
                });
            })
            .child(
                div()
                    .w(rem(820.))
                    .max_w_full()
                    .h(rem(580.))
                    .max_h_full()
                    .mt(rem((1.0 - p) * 6.0))
                    .rounded(rem(18.))
                    .bg(rgba(t.bg_canvas))
                    .shadow(vec![t.shadow_lg()])
                    .flex()
                    .flex_row()
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                        let _ = shell_blur.update(cx, |root, cx| {
                            if root.settings_shortcut_search_focused {
                                root.settings_shortcut_search_focused = false;
                                cx.notify();
                            }
                        });
                        cx.stop_propagation();
                    })
                    // Left sidebar navigation
                    .child(
                        div()
                            .w(rem(196.))
                            .flex_shrink_0()
                            .h_full()
                            .rounded_l(rem(18.))
                            .bg(rgba(t.bg_sunken))
                            .flex()
                            .flex_col()
                            .px(rem(8.))
                            .py(rem(16.))
                            .gap(rem(2.))
                            .child(
                                div()
                                    .px(rem(8.))
                                    .pb(rem(4.))
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgba(t.text_muted))
                                    .child("Settings"),
                            )
                            .child(settings_tab_button(
                                t,
                                shell.clone(),
                                0,
                                "General",
                                state.tab == 0,
                            ))
                            .child(settings_tab_button(
                                t,
                                shell.clone(),
                                1,
                                "Formatting",
                                state.tab == 1,
                            ))
                            .child(settings_tab_button(
                                t,
                                shell.clone(),
                                2,
                                "Shortcuts",
                                state.tab == 2,
                            )),
                    )
                    // Right content pane
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .rounded_r(rem(18.))
                            .bg(rgba(t.bg_canvas))
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .child(
                                div()
                                    .id("settings-content-scroll")
                                    .flex_1()
                                    .w_full()
                                    .overflow_y_scroll()
                                    .track_scroll(state.scroll_handle)
                                    .px(rem(48.))
                                    .pt(rem(32.))
                                    .pb(rem(32.))
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(rem(4.))
                                            .mb(rem(22.))
                                            .pr(rem(28.))
                                            .child(
                                                div()
                                                    .text_size(rem(18.))
                                                    .line_height(rem(24.))
                                                    .font_weight(WEIGHT_MEDIUM)
                                                    .text_color(rgba(t.text_primary))
                                                    .child(title),
                                            )
                                            .child(
                                                div()
                                                    .text_size(rem(13.))
                                                    .line_height(rem(18.))
                                                    .text_color(rgba(t.text_muted))
                                                    .child(subtitle),
                                            ),
                                    )
                                    .child(body),
                            )
                            // Floating top-right close button
                            .child(
                                div()
                                    .id("settings-close")
                                    .absolute()
                                    .top(rem(16.))
                                    .right(rem(18.))
                                    .w(rem(28.))
                                    .h(rem(28.))
                                    .rounded(rem(6.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_color(rgba(t.text_muted))
                                    .hover(|s| {
                                        s.bg(rgba(t.bg_hover))
                                            .text_color(rgba(t.text_primary))
                                    })
                                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                        let _ = shell_close.update(cx, |root, cx| {
                                            root.set_settings_open(false, cx);
                                        });
                                        cx.stop_propagation();
                                    })
                                    .child(
                                        svg()
                                            .data(ICON_CLOSE)
                                            .w(rem(14.))
                                            .h(rem(14.))
                                            .text_color(rgba(t.text_muted)),
                                    ),
                            ),
                    ),
            ),
    )
    .with_priority(10000)
    .into_any_element()
}

fn settings_section(t: Theme, title: &'static str, rows: Vec<AnyElement>) -> AnyElement {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(rem(6.))
        .child(
            div()
                .pl(rem(10.))
                .text_size(rem(13.))
                .font_weight(FontWeight::NORMAL)
                .text_color(rgba(t.text_muted))
                .child(title),
        )
        .child(
            div()
                .w_full()
                .rounded(rem(10.))
                .border_1()
                .border_color(rgba(t.border_subtle))
                .bg(rgba(t.bg_canvas))
                .overflow_hidden()
                .flex()
                .flex_col()
                .children(rows),
        )
        .into_any_element()
}

fn render_general_tab(
    t: Theme,
    shell: WeakEntity<RootView>,
    state: &SettingsModalState<'_>,
) -> AnyElement {
    let shell_light = shell.clone();
    let shell_dark = shell.clone();
    let shell_dec = shell.clone();
    let shell_reset = shell.clone();
    let shell_inc = shell.clone();
    let is_dark = state.is_dark;
    let cur_scale = state.ui_scale;
    let scale_pct = (cur_scale * 100.0).round() as i32;

    let theme_row = div()
        .w_full()
        .px(rem(12.))
        .py(rem(11.))
        .border_b_1()
        .border_color(rgba(t.border_subtle))
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(rem(16.))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(0.))
                .child(
                    div()
                        .text_sm()
                        .text_color(rgba(t.text_primary))
                        .child("Theme"),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgba(t.text_secondary))
                        .child("Switch between Paper Light and Paper Dark."),
                ),
        )
        .child(
            div()
                .p(rem(2.))
                .rounded(rem(8.))
                .bg(rgba(t.bg_sunken))
                .border_1()
                .border_color(rgba(t.border_subtle))
                .flex()
                .flex_row()
                .gap(rem(2.))
                .child(
                    div()
                        .id("settings-theme-light")
                        .px(rem(12.))
                        .py(rem(4.))
                        .rounded(rem(6.))
                        .cursor_pointer()
                        .text_xs()
                        .font_weight(WEIGHT_MEDIUM)
                        .bg(rgba(if !is_dark {
                            t.bg_elevated
                        } else {
                            0x00000000
                        }))
                        .text_color(rgba(if !is_dark {
                            t.text_primary
                        } else {
                            t.text_secondary
                        }))
                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                            crate::theme::state::set_mode(ThemeMode::Light, cx);
                            let _ = shell_light.update(cx, |root, cx| {
                                root.store.set("theme.mode", "light");
                                cx.notify();
                            });
                        })
                        .child("Light"),
                )
                .child(
                    div()
                        .id("settings-theme-dark")
                        .px(rem(12.))
                        .py(rem(4.))
                        .rounded(rem(6.))
                        .cursor_pointer()
                        .text_xs()
                        .font_weight(WEIGHT_MEDIUM)
                        .bg(rgba(if is_dark {
                            t.bg_elevated
                        } else {
                            0x00000000
                        }))
                        .text_color(rgba(if is_dark {
                            t.text_primary
                        } else {
                            t.text_secondary
                        }))
                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                            crate::theme::state::set_mode(ThemeMode::Dark, cx);
                            let _ = shell_dark.update(cx, |root, cx| {
                                root.store.set("theme.mode", "dark");
                                cx.notify();
                            });
                        })
                        .child("Dark"),
                ),
        )
        .into_any_element();

    let scale_row = div()
        .w_full()
        .px(rem(12.))
        .py(rem(11.))
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(rem(16.))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(0.))
                .child(
                    div()
                        .text_sm()
                        .text_color(rgba(t.text_primary))
                        .child("UI Scale"),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgba(t.text_secondary))
                        .child("Scale interface controls, icons, and text (75% – 150%)."),
                ),
        )
        .child(
            div()
                .p(rem(2.))
                .rounded(rem(8.))
                .bg(rgba(t.bg_sunken))
                .border_1()
                .border_color(rgba(t.border_subtle))
                .flex()
                .flex_row()
                .items_center()
                .gap(rem(2.))
                .child(
                    div()
                        .id("settings-scale-dec")
                        .w(rem(24.))
                        .h(rem(22.))
                        .rounded(rem(6.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .text_xs()
                        .font_weight(WEIGHT_MEDIUM)
                        .text_color(rgba(if cur_scale <= 0.76 {
                            t.text_faint
                        } else {
                            t.text_primary
                        }))
                        .hover(|s| s.bg(rgba(t.bg_hover)))
                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                            let _ = shell_dec.update(cx, |root, cx| {
                                root.set_ui_scale(root.ui_scale - 0.05, cx);
                            });
                        })
                        .child("−"),
                )
                .child(
                    div()
                        .id("settings-scale-reset")
                        .min_w(rem(44.))
                        .h(rem(22.))
                        .px(rem(6.))
                        .rounded(rem(6.))
                        .bg(rgba(t.bg_elevated))
                        .hover(|s| s.bg(rgba(t.bg_hover)))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .text_xs()
                        .font_weight(WEIGHT_MEDIUM)
                        .text_color(rgba(t.text_primary))
                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                            let _ = shell_reset.update(cx, |root, cx| {
                                root.set_ui_scale(1.0, cx);
                            });
                        })
                        .child(format!("{scale_pct}%")),
                )
                .child(
                    div()
                        .id("settings-scale-inc")
                        .w(rem(24.))
                        .h(rem(22.))
                        .rounded(rem(6.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .text_xs()
                        .font_weight(WEIGHT_MEDIUM)
                        .text_color(rgba(if cur_scale >= 1.49 {
                            t.text_faint
                        } else {
                            t.text_primary
                        }))
                        .hover(|s| s.bg(rgba(t.bg_hover)))
                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                            let _ = shell_inc.update(cx, |root, cx| {
                                root.set_ui_scale(root.ui_scale + 0.05, cx);
                            });
                        })
                        .child("+"),
                ),
        )
        .into_any_element();

    let open_with_row = settings_toggle(
        t,
        shell,
        "Windows \"Open with\"",
        "Register Peeklet for supported files in Explorer and Default Apps.",
        state.windows_open_with,
        state.windows_open_with_t,
        "windows_open_with",
        false,
    );

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(rem(20.))
        .child(settings_section(t, "Appearance", vec![theme_row, scale_row]))
        .child(settings_section(t, "System", vec![open_with_row]))
        .into_any_element()
}

fn render_formatting_tab(
    t: Theme,
    shell: WeakEntity<RootView>,
    state: &SettingsModalState<'_>,
) -> AnyElement {
    let wrap_text_row = settings_toggle(
        t,
        shell.clone(),
        "Wrap text files",
        "Wrap long lines in plain text and Markdown documents.",
        state.wrap_text,
        state.wrap_text_t,
        "wrap_text",
        true,
    );
    let wrap_code_row = settings_toggle(
        t,
        shell.clone(),
        "Wrap code files",
        "Wrap long lines in source code instead of scrolling horizontally.",
        state.wrap_code,
        state.wrap_code_t,
        "wrap_code",
        false,
    );
    let line_numbers_row = settings_toggle(
        t,
        shell.clone(),
        "Line numbers",
        "Show the line number gutter beside source code.",
        state.line_numbers,
        state.line_numbers_t,
        "line_numbers",
        true,
    );
    let syntax_row = settings_toggle(
        t,
        shell,
        "Syntax highlighting",
        "Colorize keywords, strings, and comments in code files.",
        state.syntax_highlighting,
        state.syntax_highlighting_t,
        "syntax_highlighting",
        false,
    );

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(rem(20.))
        .child(settings_section(
            t,
            "Wrapping",
            vec![wrap_text_row, wrap_code_row],
        ))
        .child(settings_section(
            t,
            "Code Display",
            vec![line_numbers_row, syntax_row],
        ))
        .into_any_element()
}

fn render_shortcuts_tab(
    t: Theme,
    shell: WeakEntity<RootView>,
    state: &SettingsModalState<'_>,
) -> AnyElement {
    let query = state.shortcut_query;
    let query_lower = query.trim().to_ascii_lowercase();
    let focused = state.shortcut_search_focused;
    let shell_focus = shell.clone();
    let shell_clear = shell.clone();

    let caret_color = if state.caret_visible {
        t.text_primary
    } else {
        0x00000000
    };
    let search_bar = div()
        .id("settings-shortcuts-search")
        .w_full()
        .h(rem(30.))
        .pl(rem(9.))
        .pr(rem(5.))
        .mb(rem(20.))
        .rounded(rem(8.))
        .bg(rgba(t.bg_canvas))
        .border_1()
        .border_color(rgba(if focused {
            t.border_color
        } else {
            t.border_subtle
        }))
        .flex()
        .flex_row()
        .items_center()
        .gap(rem(6.))
        .cursor_text()
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            let _ = shell_focus.update(cx, |root, cx| {
                root.settings_shortcut_search_focused = true;
                root.reset_caret_blink();
                cx.notify();
            });
            cx.stop_propagation();
        })
        .child(
            svg()
                .data(ICON_SEARCH)
                .w(rem(14.))
                .h(rem(14.))
                .flex_shrink_0()
                .text_color(rgba(t.text_faint)),
        )
        .child(
            div()
                .relative()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_row()
                .items_center()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_sm()
                .font_weight(WEIGHT_MEDIUM)
                .text_color(rgba(if query.is_empty() {
                    t.text_faint
                } else {
                    t.text_primary
                }))
                .when(focused && query.is_empty(), |el| {
                    el.child(
                        div()
                            .absolute()
                            .left(px(0.))
                            .w(rem(1.5))
                            .h(rem(14.))
                            .bg(rgba(caret_color)),
                    )
                })
                .child(if query.is_empty() {
                    "Search shortcuts...".to_string()
                } else {
                    query.to_string()
                })
                .when(focused && !query.is_empty(), |el| {
                    el.child(
                        div()
                            .w(rem(1.5))
                            .h(rem(14.))
                            .ml(px(0.5))
                            .bg(rgba(caret_color)),
                    )
                }),
        )
        .when(!query.is_empty(), |d| {
            d.child(
                div()
                    .id("settings-shortcuts-clear")
                    .w(rem(20.))
                    .h(rem(20.))
                    .rounded(rem(6.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|s| s.bg(rgba(t.bg_hover)))
                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                        let _ = shell_clear.update(cx, |root, cx| {
                            root.settings_shortcut_query.clear();
                            root.settings_shortcut_search_focused = true;
                            root.reset_caret_blink();
                            cx.notify();
                        });
                        cx.stop_propagation();
                    })
                    .child(
                        svg()
                            .data(ICON_CLOSE)
                            .w(rem(12.))
                            .h(rem(12.))
                            .text_color(rgba(t.text_secondary)),
                    ),
            )
        });

    let mut sections: Vec<AnyElement> = Vec::new();
    for group in SHORTCUT_GROUPS {
        let group_matches =
            !query_lower.is_empty() && group.title.to_ascii_lowercase().contains(&query_lower);
        let matched: Vec<&ShortcutEntry> = group
            .entries
            .iter()
            .filter(|entry| {
                if query_lower.is_empty() || group_matches {
                    return true;
                }
                if entry.label.to_ascii_lowercase().contains(&query_lower) {
                    return true;
                }
                entry
                    .keys
                    .iter()
                    .any(|k| k.to_ascii_lowercase().contains(&query_lower))
            })
            .collect();

        if matched.is_empty() {
            continue;
        }

        let count = matched.len();
        let rows: Vec<AnyElement> = matched
            .into_iter()
            .enumerate()
            .map(|(i, entry)| shortcut_row(t, entry, i + 1 < count))
            .collect();
        sections.push(settings_section(t, group.title, rows));
    }

    let mut content = div().w_full().flex().flex_col().child(search_bar);
    if sections.is_empty() {
        content = content.child(
            div()
                .w_full()
                .py(rem(36.))
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(rgba(t.text_muted))
                .child(format!("No shortcuts match \"{}\".", query.trim())),
        );
    } else {
        content = content.child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(rem(20.))
                .children(sections),
        );
    }

    content.into_any_element()
}

fn shortcut_row(t: Theme, entry: &ShortcutEntry, divider: bool) -> AnyElement {
    let mut row = div()
        .w_full()
        .px(rem(12.))
        .py(rem(10.))
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(rem(16.));
    if divider {
        row = row.border_b_1().border_color(rgba(t.border_subtle));
    }

    let pills = div()
        .flex()
        .flex_col()
        .items_end()
        .gap(rem(5.))
        .flex_shrink_0()
        .children(entry.keys.iter().map(|combo| {
            let parts: Vec<&str> = combo.split(" + ").collect();
            let mut pill = div()
                .px(rem(10.))
                .py(rem(3.))
                .rounded(rem(999.))
                .bg(rgba(t.bg_canvas))
                .border_1()
                .border_color(rgba(t.border_subtle))
                .flex()
                .flex_row()
                .items_center()
                .text_xs()
                .line_height(rem(14.))
                .whitespace_nowrap();
            for (idx, part) in parts.iter().enumerate() {
                if idx > 0 {
                    pill = pill.child(
                        div()
                            .px(rem(3.))
                            .text_color(rgba(t.text_faint))
                            .child("+"),
                    );
                }
                pill = pill.child(div().text_color(rgba(t.text_secondary)).child(*part));
            }
            pill
        }));

    row.child(
        div()
            .text_sm()
            .text_color(rgba(t.text_primary))
            .child(entry.label),
    )
    .child(pills)
    .into_any_element()
}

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
        .px(rem(8.))
        .py(rem(4.))
        .rounded(rem(9.))
        .cursor_pointer()
        .text_sm()
        .font_weight(FontWeight::NORMAL)
        .text_color(rgba(if active {
            t.text_primary
        } else {
            t.text_secondary
        }))
        .bg(rgba(if active { t.bg_active } else { 0x00000000 }))
        .hover(|s| {
            s.bg(rgba(if active { t.bg_active } else { t.bg_hover }))
                .text_color(rgba(t.text_primary))
        })
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            let _ = shell.update(cx, |root, cx| {
                root.settings_tab = index;
                root.settings_shortcut_search_focused = false;
                root.reset_settings_scroll(cx);
            });
            cx.stop_propagation();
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
    visual_t: f32,
    kind: &'static str,
    divider: bool,
) -> AnyElement {
    let shell2 = shell.clone();
    let p = visual_t.clamp(0.0, 1.0);
    let track_bg = lerp_rgb(t.bg_hover, t.accent, p);
    let thumb_bg = lerp_rgb(t.text_secondary, 0xffffffff, p);
    let thumb_left = 2.0 + p * 16.0;
    let mut row = div()
        .w_full()
        .px(rem(12.))
        .py(rem(11.))
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(rem(16.));
    if divider {
        row = row.border_b_1().border_color(rgba(t.border_subtle));
    }
    row.child(
        div()
            .flex()
            .flex_col()
            .gap(px(0.))
            .child(
                div()
                    .text_sm()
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
            .border_color(rgba(t.border_strong))
            .bg(rgba(track_bg))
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
                    .left(rem(thumb_left))
                    .w(rem(14.))
                    .h(rem(14.))
                    .rounded(rem(8.))
                    .border_1()
                    .border_color(rgba(t.border_color))
                    .bg(rgba(thumb_bg)),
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
