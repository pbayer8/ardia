use std::time::{Duration, Instant};

use ardia_state::{BrowserState, TabId};
use ardia_theme::motion::{CubicBezier, TAB_SLIDE_MS};
use gpui::{
    Anchor, AnyElement, App, Bounds, Context, IntoElement, ParentElement, Pixels, Render,
    SharedString, Styled, Window, anchored, deferred, div, point, prelude::*, size,
};

use super::{TimelineView, Visit};
use crate::look::Palette;
use crate::primitives::a11y::{Accessible, Role};
use crate::primitives::favicon::{Favicon, render_favicon};
use crate::primitives::icons::{Icon, icon};
use crate::scale::px;
use crate::sidebar::{hover_card::TabAnchor, motion_clock, row_look};

pub(super) struct Feedback {
    source: Bounds<Pixels>,
    target: Option<(TabId, TabAnchor)>,
    waited_for_layout: bool,
    started: Option<Instant>,
    existing: bool,
    title: Option<SharedString>,
    favicon: Favicon,
    p: Palette,
}

impl Feedback {
    pub(super) fn show(
        view: &TimelineView,
        visit: &Visit,
        source: Bounds<Pixels>,
        target: Option<(TabId, TabAnchor)>,
        existing: bool,
        titled: bool,
        cx: &mut App,
    ) {
        let feedback = cx.new(|_| Self {
            source,
            target,
            waited_for_layout: false,
            started: None,
            existing,
            title: titled.then(|| visit.title.clone().into()),
            favicon: view.icon(visit, &view.p),
            p: view.p,
        });
        let id = feedback.entity_id();
        view.ui.update(cx, |ui, cx| {
            ui.feedback = Some(feedback);
            cx.notify();
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(1100))
                    .await;
                let _ = this.update(cx, |ui, cx| {
                    if ui
                        .feedback
                        .as_ref()
                        .is_some_and(|effect| effect.entity_id() == id)
                    {
                        ui.feedback = None;
                        cx.notify();
                    }
                });
            })
            .detach();
        });
    }

    pub(super) fn in_layout(&self, state: &BrowserState) -> bool {
        self.target
            .as_ref()
            .is_none_or(|(tab, _)| state.tabs.contains_key(tab))
    }

    fn confirmation(&self) -> AnyElement {
        anchored()
            .attach(self.source, Anchor::BottomLeft)
            .offset(point(Pixels::ZERO, px(2.)))
            .snap_to_window()
            .child(
                div()
                    .id("history-put-back-confirmation")
                    .a11y(Role::Status, "Put back")
                    .debug_selector(|| "history-put-back-confirmation".into())
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .px(px(7.))
                    .py(px(3.))
                    .rounded(px(6.))
                    .bg(self.p.popover_fill)
                    .border(px(1.))
                    .border_color(self.p.popover_border)
                    .text_color(self.p.text)
                    .text_size(px(11.))
                    .child(icon(Icon::Check, 11., self.p.text))
                    .child("Put back"),
            )
            .into_any_element()
    }

    fn moving_tab(&self, bounds: Bounds<Pixels>, opacity: f32) -> AnyElement {
        div()
            .debug_selector(|| "history-put-back-flight".into())
            .w(bounds.size.width)
            .h(bounds.size.height)
            .rounded(px(row_look::chrome_radius()))
            .bg(self.p.popover_fill)
            .border(px(1.))
            .border_color(self.p.popover_border)
            .opacity(opacity)
            .overflow_hidden()
            .flex()
            .items_center()
            .when(self.title.is_some(), |tab| tab.px(px(8.)).gap(px(6.)))
            .when(self.title.is_none(), |tab| tab.justify_center())
            .child(render_favicon(&self.favicon, 16., &self.p))
            .when_some(self.title.clone(), |tab, title| {
                tab.child(
                    div()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(self.p.text)
                        .child(title),
                )
            })
            .into_any_element()
    }
}

fn between(from: Bounds<Pixels>, to: Bounds<Pixels>, t: f32) -> Bounds<Pixels> {
    let at = |a: Pixels, b: Pixels| a + (b - a) * t;
    Bounds::new(
        point(at(from.left(), to.left()), at(from.top(), to.top())),
        size(
            at(from.size.width, to.size.width),
            at(from.size.height, to.size.height),
        ),
    )
}

impl Render for Feedback {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = div().absolute().top_0().left_0();
        let target = self.target.as_ref().and_then(|(_, anchor)| anchor.get());
        if target.is_none() && self.target.is_some() && !self.waited_for_layout {
            self.waited_for_layout = true;
            window.request_animation_frame();
            return root;
        }
        let target = target.filter(|_| !cx.reduce_motion());
        let start = *self.started.get_or_insert_with(|| {
            ardia_telemetry::counts::count(match (target.is_some(), self.existing) {
                (true, false) => "history_time_machine_put_back_flights",
                (true, true) => "history_time_machine_put_back_highlights",
                (false, _) => "history_time_machine_put_back_confirmations",
            });
            motion_clock::now()
        });
        let Some(to) = target else {
            self.target = None;
            return root.child(deferred(self.confirmation()).with_priority(2));
        };
        let duration = if self.existing { 350 } else { TAB_SLIDE_MS };
        let t = motion_clock::since(start).as_secs_f64()
            / Duration::from_millis(duration).as_secs_f64();
        if t >= 1. {
            return root;
        }
        window.request_animation_frame();
        let (bounds, face) = if self.existing {
            (
                to,
                div()
                    .debug_selector(|| "history-put-back-highlight".into())
                    .w(to.size.width)
                    .h(to.size.height)
                    .rounded(px(row_look::chrome_radius()))
                    .bg(self.p.form_accent.opacity(0.15))
                    .border(px(1.))
                    .border_color(self.p.form_accent)
                    .opacity((1. - t) as f32)
                    .into_any_element(),
            )
        } else {
            let bounds = between(self.source, to, CubicBezier::EASE_OUT_CUBIC.ease(t) as f32);
            (
                bounds,
                self.moving_tab(bounds, 0.9 * ((1. - t) * 4.).min(1.) as f32),
            )
        };
        root.child(
            deferred(
                anchored()
                    .position(bounds.origin)
                    .snap_to_window()
                    .child(face),
            )
            .with_priority(2),
        )
    }
}
