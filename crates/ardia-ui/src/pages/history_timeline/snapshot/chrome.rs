use super::super::{TimelineView, date_label, time_label};
use crate::look::{Look, Palette};
use crate::primitives::a11y::Accessible;
use crate::primitives::controls::{focus_ring, keyboard_focus, keyboard_only, tooltip};
use crate::primitives::glass_states::{
    GLASS_CONTROL_GROUP, GlassBacking, GlassStates, stateful_glass,
};
use crate::primitives::icons::{Icon, icon};
use crate::primitives::theme_bridge::{themed_fill, vibrancy_under};
use crate::scale::px;
use crate::sidebar::{floating_sidebar_frame, peek_backdrop};
use crate::window::chrome::Chrome;
use crate::window::layout::{ARC_FIELD_ROW, Rect};
use ardia_state::model::EffectiveLayout;
use ardia_theme::layout::toolbar;
use gpui::{
    AnyElement, App, FontWeight, IntoElement, ParentElement, Styled, Window, div, prelude::*,
};

pub(super) struct Caption<'a> {
    pub(super) at: i64,
    pub(super) recorded: bool,
    pub(super) windows: &'a [&'a str],
    pub(super) selected_window: usize,
    pub(super) room: f32,
}

impl Caption<'_> {
    pub(super) fn render(
        self,
        view: &TimelineView,
        p: &Palette,
        window: &mut Window,
        cx: &mut App,
    ) -> gpui::Stateful<gpui::Div> {
        let date = if self.room < 90. {
            "%-m/%-d"
        } else if self.room < 124. {
            "%b %-d"
        } else {
            "%a, %b %-d"
        };
        let switch_window = (self.windows.len() > 1).then(|| {
            let index = self.selected_window;
            let next = self.windows[(index + 1) % self.windows.len()].to_owned();
            let kind = if self.recorded {
                "Recorded window"
            } else {
                "Window"
            };
            let label = format!(
                "{kind} {} of {}. Show next window",
                index + 1,
                self.windows.len()
            );
            let ui = view.ui.clone();
            let id = "history-snapshot-next-window".into();
            let focus = keyboard_focus(&id, true, window, cx);
            keyboard_only(div().id(id), &focus)
                .a11y_button(label.clone())
                .relative()
                .flex_none()
                .cursor_pointer()
                .rounded(px(4.))
                .px(px(3.))
                .text_size(px(10.))
                .line_height(px(16.))
                .text_color(p.text_secondary)
                .hover(|s| s.bg(p.tab_hover))
                .tooltip(tooltip(label.into(), p))
                .child(format!("{}/{}", index + 1, self.windows.len()))
                .when(focus.is_focused(window), |s| {
                    s.child(focus_ring(p.form_accent, 4., false))
                })
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, _, cx| {
                    ui.update(cx, |ui, cx| {
                        ui.snapshot_window = Some(next.clone());
                        cx.notify();
                    })
                })
        });
        let source_note = "These tabs come from saved browser history. The data folder can include visits from other profiles that used it.";
        crate::sidebar::header::window_drag(div())
            .id("history-snapshot-caption")
            .debug_selector(|| "history-snapshot-caption".into())
            .flex_none()
            .min_w_0()
            .flex()
            .flex_col()
            .justify_center()
            .when(self.recorded, |s| s.tooltip(tooltip(source_note.into(), p)))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(10.))
                            .line_height(px(13.))
                            .text_color(p.text_secondary)
                            .child("Tabs from"),
                    )
                    .children(switch_window),
            )
            .child(
                div()
                    .truncate()
                    .text_size(px(if self.room < 90. { 11. } else { 12. }))
                    .line_height(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.text_tab)
                    .child(format!(
                        "{} · {}",
                        date_label(self.at, date),
                        time_label(self.at)
                    )),
            )
    }
}

pub(super) fn floating_surface(c: &Chrome, rect: Rect, window: &Window) -> gpui::Div {
    let look = c.look.surface();
    let size = [c.layout.width, c.layout.height];
    let radius = c.layout.frame.peek.radius;
    let panel = floating_sidebar_frame(look, radius);
    let fill = themed_fill(&look.treatment, size, vibrancy_under(look.dark));
    if window.composites_visual_effects() {
        let backdrop = peek_backdrop::peek_backdrop(
            &look.treatment,
            crate::window::looks_active(window),
            size,
            rect,
        );
        let state = if crate::window::keeps_key_look() {
            gpui::VisualEffectState::Active
        } else {
            gpui::VisualEffectState::FollowsWindowActiveState
        };
        return panel.child(peek_backdrop::surface(
            "history-snapshot-backdrop",
            backdrop,
            state,
            fill.under,
            gpui::Corners::all(px(radius)),
        ));
    }
    let fill = fill.reframed(size, [rect.x, rect.y], [rect.w, rect.h]);
    panel
        .bg(fill.under)
        .children(fill.layers.iter().map(|layer| {
            div()
                .absolute()
                .inset_0()
                .rounded(px(radius))
                .bg(layer.background())
        }))
}

pub(super) fn field_surface(
    field: gpui::Stateful<gpui::Div>,
    look: &Look,
    radius: f32,
    enabled: bool,
) -> gpui::Stateful<gpui::Div> {
    let p = look.p;
    let states = if enabled {
        GlassStates::HOVER_ONLY
    } else {
        GlassStates::held(crate::primitives::glass::GlassState::Rest)
    };
    field
        .group(GLASS_CONTROL_GROUP)
        .relative()
        .w_full()
        .rounded(px(radius))
        .text_size(px(13.))
        .text_color(p.text_tab)
        .when(enabled, |s| s.cursor_pointer())
        .when(look.glass, |s| {
            s.child(stateful_glass(look, radius, states, GlassBacking::Native))
        })
        .when(!look.glass, |s| {
            s.bg(p.pinned_resting)
                .border(px(crate::sidebar::FIELD_BORDER))
                .border_color(p.pinned_resting_stroke)
                .when(enabled, |s| s.hover(|s| s.bg(p.tab_hover)))
        })
}

pub(super) fn exit_field(
    view: &TimelineView,
    c: &Chrome,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let top = c.layout.layout == EffectiveLayout::TopStrip;
    let row = toolbar::row(c.state.settings.compact_toolbar);
    let (height, radius) = if top {
        (row.field, row.field_radius)
    } else {
        (ARC_FIELD_ROW, crate::sidebar::row_look::chrome_radius())
    };
    let p = *c.p;
    let id = "history-time-machine-exit".into();
    let focus = keyboard_focus(&id, true, window, cx);
    let focused = focus.is_focused(window);
    let label = || {
        div()
            .absolute()
            .left(px(26.))
            .right(px(26.))
            .top_0()
            .bottom_0()
            .flex()
            .items_center()
            .justify_center()
    };
    let view = view.clone();
    keyboard_only(div().id(id), &focus)
        .debug_selector(|| "history-time-machine-exit".into())
        .a11y_button("Exit Time Machine")
        .map(|field| field_surface(field, c.look, radius, true))
        .h(px(height))
        .child(
            div()
                .debug_selector(|| "history-time-machine-cross".into())
                .absolute()
                .left(px(10.))
                .w(px(11.))
                .top_0()
                .bottom_0()
                .flex()
                .items_center()
                .child(icon(Icon::XMark, 11., p.text_secondary)),
        )
        .when(!focused, |s| {
            s.child(
                label()
                    .group_hover(GLASS_CONTROL_GROUP, |s| s.invisible())
                    .child(
                        div()
                            .debug_selector(|| "history-time-machine-label".into())
                            .min_w_0()
                            .max_w_full()
                            .truncate()
                            .child("Time Machine"),
                    ),
            )
        })
        .child(
            label()
                .when(!focused, |s| {
                    s.invisible()
                        .group_hover(GLASS_CONTROL_GROUP, |s| s.visible())
                })
                .child(
                    div()
                        .debug_selector(|| "history-time-machine-exit-label".into())
                        .min_w_0()
                        .max_w_full()
                        .truncate()
                        .child("Exit Time Machine"),
                ),
        )
        .when(focused, |s| {
            s.child(focus_ring(p.form_accent, radius, false))
        })
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, window, cx| view.exit_time_machine(window, cx))
        .into_any_element()
}
