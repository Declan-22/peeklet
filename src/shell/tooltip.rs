//! Reusable compact tooltip with an optional inline shortcut hint.
//!
//! Uses a custom `Element` (`AdaptiveTooltip`) that measures the tooltip's
//! actual laid-out size against the anchor button's screen bounds and the
//! window viewport, automatically centering when there is room, clamping
//! horizontally inside the window edges, and flipping above the anchor when
//! near the bottom of the window.

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Element, ElementId, FontWeight, GlobalElementId,
    InspectorElementId, IntoElement, LayoutId, Pixels, Position, Size, Style, Window, deferred,
    div, point, prelude::*, px, rgba,
};

use crate::theme::{Theme, rem};

const EDGE_MARGIN: f32 = 6.0;
const ANCHOR_GAP: f32 = 6.0;

/// Renders a boundary-aware tooltip anchored to its parent `.relative()`
/// control. Centers horizontally by default, clamps inside the window edges,
/// and automatically flips above the control when near the bottom edge.
pub fn render_anchored_tooltip(
    label: &'static str,
    shortcut: Option<&'static str>,
    progress: f32,
    t: &Theme,
) -> AnyElement {
    let is_dark = (t.bg_canvas >> 24) < 0x80;
    let bg = if is_dark { t.bg_hover } else { t.bg_elevated };
    let pill = div()
        .opacity(progress.clamp(0.0, 1.0))
        .flex()
        .flex_row()
        .items_center()
        .gap(rem(6.))
        .px(rem(7.))
        .py(rem(2.5))
        .rounded(rem(6.))
        .bg(rgba(bg))
        .border_1()
        .border_color(rgba(t.border_strong))
        .shadow(vec![t.shadow_md()])
        .font_family(crate::theme::FONT_UI)
        .font_weight(FontWeight::MEDIUM)
        .text_size(rem(12.5))
        .line_height(rem(16.))
        .text_color(rgba(t.text_primary))
        .whitespace_nowrap()
        .child(label)
        .when_some(shortcut, |el, key| {
            el.child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(rem(12.))
                    .text_color(rgba(t.text_muted))
                    .child(key),
            )
        })
        .into_any_element();

    deferred(AdaptiveTooltip { pill })
        .with_priority(1100)
        .into_any_element()
}

struct AdaptiveTooltip {
    pill: AnyElement,
}

impl IntoElement for AdaptiveTooltip {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for AdaptiveTooltip {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.position = Position::Absolute;
        style.inset = gpui::Edges::all(px(0.).into());
        let layout_id = window.request_layout(style, [], cx);
        (layout_id, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let pill_size = self.pill.layout_as_root(
            Size::new(AvailableSpace::MinContent, AvailableSpace::MinContent),
            window,
            cx,
        );
        let viewport = window.viewport_size();
        let margin = px(EDGE_MARGIN);
        let gap = px(ANCHOR_GAP);

        // Center horizontally on the anchor, clamping inside the window edges.
        let ideal_x = bounds.origin.x + (bounds.size.width - pill_size.width) * 0.5;
        let max_x = (viewport.width - pill_size.width - margin).max(margin);
        let x = ideal_x.clamp(margin, max_x);

        // Prefer below the anchor; flip above if it would clip the bottom edge.
        let below_y = bounds.origin.y + bounds.size.height + gap;
        let y = if below_y + pill_size.height + margin > viewport.height {
            (bounds.origin.y - pill_size.height - gap).max(margin)
        } else {
            below_y
        };

        self.pill.prepaint_at(point(x, y), window, cx);
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.pill.paint(window, cx);
    }
}
