use gpui::{
    AnyElement, App, CursorStyle, DispatchPhase, Entity, HitboxBehavior, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PinchEvent, Pixels, Point, ScrollEvent,
    ScrollPhase, Styled, TouchPhase, Window, canvas, point,
};

use super::{GraphState, points, px};

#[derive(Clone, Copy)]
pub(super) struct CanvasGrab {
    start: Point<Pixels>,
    center: i64,
    units: f64,
    viewport: f32,
    row_offset: Option<Pixels>,
    active: bool,
}

#[derive(Default)]
pub(super) struct PanAxis {
    delta_x: f32,
    delta_y: f32,
    horizontal: Option<bool>,
}

impl GraphState {
    pub(super) fn dragging_canvas(&self) -> bool {
        self.grab.is_some_and(|grab| grab.active)
    }

    fn begin_grab(&mut self, start: Point<Pixels>) {
        let Some(chart) = self.chart() else { return };
        self.stop_focus();
        self.grab = Some(CanvasGrab {
            start,
            center: chart.center(),
            units: chart.units,
            viewport: chart.viewport,
            row_offset: self
                .scroll
                .bounds()
                .contains(&start)
                .then(|| self.scroll.offset().y),
            active: false,
        });
    }

    fn drag_to(&mut self, position: Point<Pixels>) -> bool {
        let Some(grab) = self.grab.as_mut() else {
            return false;
        };
        let delta = position - grab.start;
        let distance = if grab.row_offset.is_some() {
            delta.magnitude()
        } else {
            f64::from(delta.x.abs())
        };
        if !grab.active && distance <= f64::from(px(4.)) {
            return false;
        }
        grab.active = true;
        let grab = *grab;
        if let Some(top) = grab.row_offset {
            let y = (top + delta.y).clamp(-self.scroll.max_offset().y, Pixels::ZERO);
            self.scroll.set_offset(point(self.scroll.offset().x, y));
        }
        self.pan_from(
            grab.center,
            grab.units,
            f64::from(-points(delta.x) / grab.viewport),
        );
        true
    }

    fn pinch(&mut self, event: &PinchEvent) -> bool {
        if self.grab.is_some()
            || matches!(event.phase, TouchPhase::Ended | TouchPhase::Cancelled)
            || event.delta == 0.
            || !event.delta.is_finite()
        {
            return false;
        }
        let Some(chart) = self.chart() else {
            return false;
        };
        let x = points(event.position.x - self.scroll.bounds().left());
        let fraction = f64::from((x / chart.viewport).clamp(0., 1.));
        let factor = 1. / (1. + f64::from(event.delta)).max(0.1);
        self.stop_focus();
        self.range = Some(chart.zoom_at(fraction, factor));
        true
    }

    fn horizontal_scroll(&mut self, event: &ScrollEvent) -> bool {
        if self.grab.is_some() {
            return true;
        }
        self.stop_focus();
        let delta = event.delta.pixel_delta(px(28.));
        let (mut dx, mut dy) = (points(delta.x), points(delta.y));
        if event.modifiers.shift && dx == 0. {
            (dx, dy) = (dy, 0.);
        }
        if matches!(
            event.gesture_phase,
            ScrollPhase::MayBegin | ScrollPhase::Began
        ) {
            self.pan_axis = Default::default();
        }
        let axis = &mut self.pan_axis;
        let horizontal = if event.gesture_phase != ScrollPhase::None
            || event.momentum_phase != ScrollPhase::None
        {
            axis.delta_x += dx;
            axis.delta_y += dy;
            if axis.horizontal.is_none() && axis.delta_x.abs().max(axis.delta_y.abs()) > 6. {
                if axis.delta_x.abs() > axis.delta_y.abs() * 1.2 {
                    axis.horizontal = Some(true);
                } else if axis.delta_y.abs() > axis.delta_x.abs() * 1.2 {
                    axis.horizontal = Some(false);
                }
            }
            axis.horizontal.unwrap_or(dx.abs() > dy.abs())
        } else {
            dx.abs() > dy.abs()
        };
        if !horizontal || dx == 0. {
            return false;
        }
        let Some(chart) = self.chart() else {
            return false;
        };
        self.pan_from(chart.center(), chart.units, f64::from(-dx / chart.viewport));
        true
    }
}

pub(super) fn pinch_handler(
    graph: Entity<GraphState>,
) -> impl Fn(&PinchEvent, &mut Window, &mut App) {
    move |event, window, app| {
        graph.update(app, |state, cx| {
            if state.pinch(event) {
                cx.notify();
            }
        });
        window.prevent_default();
        app.stop_propagation();
    }
}

pub(super) fn gesture_layer(graph: &Entity<GraphState>) -> AnyElement {
    let down = graph.clone();
    let motion = graph.clone();
    let up = graph.clone();
    let wheel = graph.clone();
    let pinch = pinch_handler(graph.clone());
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox, window, cx| {
            let hit = hitbox.id;
            if down.read(cx).dragging_canvas() {
                window.set_window_cursor_style(CursorStyle::ClosedHand);
            } else {
                window.set_cursor_style(CursorStyle::OpenHand, &hitbox);
            }
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                    if hit.is_hovered(window) {
                        down.update(cx, |state, _| state.begin_grab(event.position));
                    } else if down.read(cx).grab.is_some() {
                        down.update(cx, |state, cx| {
                            state.grab = None;
                            cx.notify();
                        });
                    }
                }
            });
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture || motion.read(cx).grab.is_none() {
                    return;
                }
                if !event.dragging() {
                    motion.update(cx, |state, cx| {
                        state.grab = None;
                        cx.notify();
                    });
                    if window.captured_hitbox() == Some(hit) {
                        window.release_pointer();
                    }
                    return;
                }
                if motion.update(cx, |state, cx| {
                    let active = state.drag_to(event.position);
                    if active {
                        cx.notify();
                    }
                    active
                }) {
                    window.capture_pointer(hit);
                    cx.stop_propagation();
                }
            });
            window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture
                    || event.button != MouseButton::Left
                    || up.read(cx).grab.is_none()
                {
                    return;
                }
                let dragged = up.update(cx, |state, cx| {
                    let active = state.drag_to(event.position);
                    state.grab = None;
                    if active {
                        cx.notify();
                    }
                    active
                });
                if dragged {
                    window.prevent_default();
                    cx.stop_propagation();
                }
            });
            window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture || !hit.should_handle_scroll(window) {
                    return;
                }
                if wheel.update(cx, |state, cx| {
                    let handled = state.horizontal_scroll(event);
                    if handled {
                        cx.notify();
                    }
                    handled
                }) {
                    window.prevent_default();
                    cx.stop_propagation();
                }
            });
            window.on_mouse_event(move |event: &PinchEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture && hit.should_handle_pinch(window) {
                    pinch(event, window, cx);
                }
            });
        },
    )
    .absolute()
    .inset_0()
    .into_any_element()
}
