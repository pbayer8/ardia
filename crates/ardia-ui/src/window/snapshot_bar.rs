use super::layout::{ChromeLayout, Rect};
use super::motion::{Curve, Motion};
use crate::pages::TimelineSession;
use crate::scale::px;
use crate::window::chrome::Chrome;
use ardia_state::ProfileId;
use ardia_state::model::EffectiveLayout;
use gpui::{AnyElement, App, IntoElement, ParentElement, Styled, Window, div, prelude::*};
use std::time::Instant;

pub(super) struct FloatingSnapshot {
    pub session: TimelineSession,
    pub layout: ChromeLayout,
    pub pane: Rect,
    pub profile: ProfileId,
}

pub(super) struct SnapshotBarMotion {
    shown: Motion,
    resting: Option<FloatingSnapshot>,
}

impl Default for SnapshotBarMotion {
    fn default() -> Self {
        Self {
            shown: Motion::rest(0.),
            resting: None,
        }
    }
}

impl SnapshotBarMotion {
    pub fn update(
        &mut self,
        snapshot: Option<FloatingSnapshot>,
        current: (&ProfileId, EffectiveLayout),
        reduce: bool,
        now: Instant,
    ) {
        if self
            .resting
            .as_ref()
            .is_some_and(|old| &old.profile != current.0 || old.layout.layout != current.1)
        {
            *self = Self::default();
        }
        if let Some(frame) = snapshot {
            self.resting = Some(frame);
            self.shown.snap(1.);
        } else if reduce {
            *self = Self::default();
        } else if self.resting.is_some() {
            if self.shown.target() != 0. {
                let (duration, curve) = if current.1 == EffectiveLayout::TopStrip {
                    (crate::sidebar::tab_strip::PEEK_OUT, Curve::EaseOut)
                } else {
                    super::sidebar_peek::peek_transition(
                        false,
                        current.1 == EffectiveLayout::ArcSidebar,
                    )
                };
                self.shown.go(0., duration, curve, now);
            }
            if !self.shown.running(now) {
                self.resting = None;
            }
        }
    }

    pub fn frame(&self, now: Instant) -> Option<SnapshotBarFrame<'_>> {
        let snapshot = self.resting.as_ref()?;
        let shown = self.shown.value(now);
        let hidden = 1. - shown;
        let (dx, dy) = if let Some(strip) = snapshot.layout.strip {
            (
                0.,
                -hidden * (strip.y - snapshot.pane.y + snapshot.session.page_top_padding()),
            )
        } else {
            let panel = snapshot.layout.peek?;
            let travel = panel.w + super::layout::PEEK_OVERRUN;
            (
                hidden
                    * if snapshot.layout.trailing {
                        travel
                    } else {
                        -travel
                    },
                0.,
            )
        };
        Some(SnapshotBarFrame {
            snapshot,
            shown,
            dx,
            dy,
            leaving: self.shown.target() == 0.,
        })
    }

    pub fn running(&self, now: Instant) -> bool {
        self.shown.running(now)
    }
}

pub(super) struct SnapshotBarFrame<'a> {
    snapshot: &'a FloatingSnapshot,
    shown: f32,
    dx: f32,
    dy: f32,
    leaving: bool,
}

impl SnapshotBarFrame<'_> {
    pub fn lights(&self) -> Option<[f32; 2]> {
        self.snapshot
            .layout
            .lights
            .map(|[x, y]| [x + self.dx, y + self.dy])
    }

    pub fn render(&self, c: &Chrome, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let FloatingSnapshot {
            layout,
            session,
            pane,
            ..
        } = self.snapshot;
        let rect = layout.peek.or(layout.strip)?;
        let chrome = Chrome { layout, ..*c };
        let shield = if layout.strip.is_some() {
            Rect::new(pane.x, pane.y, pane.w, session.page_top_padding())
        } else {
            rect
        };
        Some(
            div()
                .absolute()
                .left(px(pane.x))
                .top(px(pane.y))
                .w(px(pane.w))
                .h(px(pane.h))
                .overflow_hidden()
                .child(
                    div()
                        .absolute()
                        .left(px(self.dx - pane.x))
                        .top(px(self.dy - pane.y))
                        .w(px(layout.width))
                        .h(px(layout.height))
                        .when(
                            self.shown < 1. && !layout.sidebar_shows_address(),
                            |layer| layer.opacity(self.shown).opacity_group(),
                        )
                        .child(session.tab_bar(&chrome, rect, true, window, cx))
                        .when(self.leaving, |layer| {
                            layer.child(
                                div()
                                    .absolute()
                                    .left(px(shield.x))
                                    .top(px(shield.y))
                                    .w(px(shield.w))
                                    .h(px(shield.h))
                                    .occlude(),
                            )
                        }),
                )
                .into_any_element(),
        )
    }
}
