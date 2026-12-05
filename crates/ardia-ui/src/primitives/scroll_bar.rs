use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use gpui::{
    App, DispatchPhase, ElementId, Entity, EntityId, Hitbox, HitboxBehavior, Hsla, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point,
    RenderOnce, ScrollEvent, ScrollHandle, SharedString, Styled, Task, Window, WindowId, canvas,
    div, point, prelude::*,
};

use crate::look::Palette;
use crate::primitives::tokens::Curve;
use crate::scale::{points, px};
use crate::sidebar::motion_clock;

pub const THUMB_WIDTH: f32 = 6.0;
pub const THUMB_MIN: f32 = 24.0;
pub const THUMB_EDGE: f32 = 2.0;
pub const STRIP_WIDTH: f32 = 10.0;
pub const TRACK_END: f32 = 2.0;
pub const OVERFLOW_SLACK: f32 = 0.5;
pub const MOVED_SLACK: f32 = 0.5;
pub const HOLD: Duration = Duration::from_millis(1000);
pub const FLASH: Duration = Duration::from_millis(600);
pub const FADE: Duration = Duration::from_millis(200);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Track {
    pub length: f32,
    pub viewport: f32,
    pub content: f32,
}

impl Track {
    pub fn room(&self) -> f32 {
        (self.content - self.viewport).max(0.0)
    }

    pub fn overflows(&self) -> bool {
        self.viewport > 0.0 && self.length > 0.0 && self.room() > OVERFLOW_SLACK
    }

    pub fn thumb_length(&self) -> f32 {
        let length = self.length.max(0.0);
        if self.content <= 0.0 {
            return length;
        }
        (length * self.viewport / self.content)
            .max(THUMB_MIN.min(length))
            .min(length)
    }

    pub fn travel(&self) -> f32 {
        (self.length - self.thumb_length()).max(0.0)
    }

    pub fn clamp(&self, offset: f32) -> f32 {
        offset.clamp(0.0, self.room())
    }

    pub fn thumb_top(&self, offset: f32) -> f32 {
        let room = self.room();
        if room <= 0.0 {
            return 0.0;
        }
        self.travel() * (offset / room).clamp(0.0, 1.0)
    }

    pub fn on_thumb(&self, offset: f32, y: f32) -> bool {
        let top = self.thumb_top(offset);
        y >= top && y <= top + self.thumb_length()
    }

    pub fn offset_after_drag(&self, from_offset: f32, dy: f32) -> f32 {
        let travel = self.travel();
        if travel <= 0.0 {
            return self.clamp(from_offset);
        }
        self.clamp(from_offset + dy * self.room() / travel)
    }

    pub fn offset_centring_at(&self, y: f32) -> f32 {
        let travel = self.travel();
        if travel <= 0.0 {
            return 0.0;
        }
        let top = y - self.thumb_length() / 2.0;
        self.room() * (top / travel).clamp(0.0, 1.0)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Reveal {
    pub until: Option<Instant>,
}

impl Reveal {
    pub fn wake(&mut self, now: Instant, hold: Duration) {
        let to = now + hold;
        self.until = Some(self.until.map_or(to, |until| until.max(to)));
    }

    pub fn end_hold(&mut self, now: Instant) {
        if let Some(until) = self.until
            && until > now
        {
            self.until = Some(now);
        }
    }

    pub fn opacity(&self, held: bool, now: Instant, fade: Duration) -> f32 {
        if held {
            return 1.0;
        }
        let Some(until) = self.until else {
            return 0.0;
        };
        if now < until {
            return 1.0;
        }
        let gone = now.saturating_duration_since(until);
        if fade.is_zero() || gone >= fade {
            return 0.0;
        }
        1.0 - Curve::Exit.ease(gone.as_secs_f32() / fade.as_secs_f32())
    }

    pub fn fading(&self, held: bool, now: Instant, fade: Duration) -> bool {
        !held
            && self
                .until
                .is_some_and(|until| now >= until && now.saturating_duration_since(until) < fade)
    }

    pub fn hold_left(&self, held: bool, now: Instant) -> Option<Duration> {
        if held {
            return None;
        }
        self.until
            .map(|until| until.saturating_duration_since(now))
            .filter(|left| !left.is_zero())
    }
}

struct ActiveDrag {
    token: u64,
    window: WindowId,
    bar: EntityId,
    origin: Point<Pixels>,
}

thread_local! {
    static NEXT_DRAG_TOKEN: Cell<u64> = const { Cell::new(1) };
    static ACTIVE_DRAGS: RefCell<Vec<ActiveDrag>> = const { RefCell::new(Vec::new()) };
}

struct DragGuard {
    token: u64,
}

impl DragGuard {
    fn start(window: WindowId, bar: EntityId, origin: Point<Pixels>) -> Self {
        let token = NEXT_DRAG_TOKEN.with(|next| {
            let token = next.get();
            next.set(token.wrapping_add(1).max(1));
            token
        });
        ACTIVE_DRAGS.with(|drags| {
            let mut drags = drags.borrow_mut();
            drags.retain(|entry| entry.bar != bar);
            drags.push(ActiveDrag {
                token,
                window,
                bar,
                origin,
            });
        });
        Self { token }
    }
}

impl Drop for DragGuard {
    fn drop(&mut self) {
        ACTIVE_DRAGS.with(|drags| {
            drags.borrow_mut().retain(|entry| entry.token != self.token);
        });
    }
}

pub fn active_drag(window: &Window) -> Option<(EntityId, Point<Pixels>)> {
    let id = window.window_handle().window_id();
    ACTIVE_DRAGS.with(|drags| {
        drags
            .borrow()
            .iter()
            .rev()
            .find(|entry| entry.window == id)
            .map(|entry| (entry.bar, entry.origin))
    })
}

pub fn is_dragging_bar(window: &Window, bar: EntityId) -> bool {
    let id = window.window_handle().window_id();
    ACTIVE_DRAGS.with(|drags| {
        drags
            .borrow()
            .iter()
            .any(|entry| entry.window == id && entry.bar == bar)
    })
}

struct ThumbDrag {
    from_y: f32,
    from_offset: f32,
    _guard: DragGuard,
}

#[derive(Default)]
pub struct ScrollBarState {
    reveal: Reveal,
    hovered: bool,
    inside: Option<bool>,
    drag: Option<ThumbDrag>,
    strip: Option<Hitbox>,
    wake: Option<(Instant, Task<()>)>,
    offset: Option<f32>,
}

impl ScrollBarState {
    fn held(&self) -> bool {
        self.hovered || self.drag.is_some()
    }

    pub fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    pub fn is_hovered(&self) -> bool {
        self.hovered
    }

    pub fn over_strip(&self, window: &Window) -> bool {
        self.drag.is_some()
            || self.hovered
            || self
                .strip
                .as_ref()
                .is_some_and(|hitbox| hitbox.is_hovered(window))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Insets {
    top: f32,
    bottom: f32,
}

impl Insets {
    fn track(self, handle: &ScrollHandle) -> Track {
        let viewport = points(handle.bounds().size.height);
        Track {
            length: viewport - self.top - self.bottom,
            viewport,
            content: viewport + points(handle.max_offset().y),
        }
    }

    fn y_in_track(self, handle: &ScrollHandle, y: gpui::Pixels) -> f32 {
        points(y) - points(handle.bounds().top()) - self.top
    }
}

pub fn scrolled(handle: &ScrollHandle) -> f32 {
    -points(handle.offset().y)
}

fn scroll_to(handle: &ScrollHandle, offset: f32) {
    let now = handle.offset();
    handle.set_offset(point(now.x, -px(offset)));
}

#[derive(IntoElement)]
pub struct ScrollBar {
    id: SharedString,
    handle: ScrollHandle,
    rest: Hsla,
    active: Hsla,
    insets: Insets,
    trailing: f32,
    counts: Option<&'static str>,
    state: Option<Entity<ScrollBarState>>,
}

pub fn scroll_bar(id: impl Into<SharedString>, handle: &ScrollHandle, p: &Palette) -> ScrollBar {
    ScrollBar {
        id: id.into(),
        handle: handle.clone(),
        rest: p.text_tertiary,
        active: p.text_secondary,
        insets: Insets {
            top: TRACK_END,
            bottom: TRACK_END,
        },
        trailing: 0.0,
        counts: None,
        state: None,
    }
}

impl ScrollBar {
    pub fn insets(mut self, top: f32, bottom: f32) -> Self {
        self.insets = Insets { top, bottom };
        self
    }

    pub fn trailing(mut self, inset: f32) -> Self {
        self.trailing = inset;
        self
    }

    pub fn counts(mut self, field: &'static str) -> Self {
        self.counts = Some(field);
        self
    }

    pub fn state(mut self, state: Entity<ScrollBarState>) -> Self {
        self.state = Some(state);
        self
    }
}

fn wake_when_hold_ends(
    state: &Entity<ScrollBarState>,
    reveal: Reveal,
    held: bool,
    now: Instant,
    window: &mut Window,
    cx: &mut App,
) {
    let (Some(left), Some(until)) = (reveal.hold_left(held, now), reveal.until) else {
        return;
    };
    if state
        .read(cx)
        .wake
        .as_ref()
        .is_some_and(|(at, _)| *at == until)
    {
        return;
    }
    let weak = state.downgrade();
    let task = window.spawn(cx, async move |cx| {
        cx.background_executor().timer(left).await;
        let _ = weak.update(cx, |bar, cx| {
            bar.reveal.end_hold(motion_clock::now());
            bar.wake = None;
            cx.notify();
        });
    });
    state.update(cx, |bar, _| bar.wake = Some((until, task)));
}

fn end_drag(state: &Entity<ScrollBarState>, cx: &mut App) {
    state.update(cx, |bar, cx| {
        if bar.drag.take().is_some() {
            bar.reveal.wake(motion_clock::now(), HOLD);
            cx.notify();
        }
    });
}

fn strip_probe(state: Entity<ScrollBarState>) -> impl IntoElement {
    canvas(
        move |bounds, window, cx| {
            let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
            state.update(cx, |bar, _| bar.strip = Some(hitbox));
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

fn watch(state: Entity<ScrollBarState>, handle: ScrollHandle, insets: Insets) -> impl IntoElement {
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox, window, _| {
            let moved = state.clone();
            let over = hitbox.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                if let Some((from_y, from_offset)) = moved
                    .read(cx)
                    .drag
                    .as_ref()
                    .map(|drag| (drag.from_y, drag.from_offset))
                {
                    if event.pressed_button != Some(MouseButton::Left) {
                        end_drag(&moved, cx);
                    } else {
                        let track = insets.track(&handle);
                        let y = insets.y_in_track(&handle, event.position.y);
                        let next = track.offset_after_drag(from_offset, y - from_y);
                        if (next - scrolled(&handle)).abs() > f32::EPSILON {
                            scroll_to(&handle, next);
                            moved.update(cx, |_, cx| cx.notify());
                        }
                    }
                }
                let inside = over.is_hovered(window);
                let was = moved.read(cx).inside;
                if was == Some(inside) {
                    return;
                }
                let flash = !was.unwrap_or(false)
                    && inside
                    && event.pressed_button.is_none()
                    && !cx.has_active_drag();
                moved.update(cx, |bar, cx| {
                    bar.inside = Some(inside);
                    if flash {
                        bar.reveal.wake(motion_clock::now(), FLASH);
                        cx.notify();
                    }
                });
            });
            let released = state.clone();
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture
                    && event.button == MouseButton::Left
                    && released.read(cx).is_dragging()
                {
                    end_drag(&released, cx);
                }
            });
            window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture || !hitbox.should_handle_scroll(window) {
                    return;
                }
                let delta = event.delta.pixel_delta(window.line_height());
                if delta.y.abs() <= delta.x.abs() {
                    return;
                }
                state.update(cx, |bar, cx| {
                    bar.reveal.wake(motion_clock::now(), HOLD);
                    cx.notify();
                });
            });
        },
    )
    .absolute()
    .size_full()
}

fn press(
    state: &Entity<ScrollBarState>,
    handle: &ScrollHandle,
    insets: Insets,
    counts: Option<&'static str>,
) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static {
    let state = state.clone();
    let handle = handle.clone();
    move |event, window, cx| {
        cx.stop_propagation();
        let track = insets.track(&handle);
        if !track.overflows() {
            return;
        }
        let y = insets.y_in_track(&handle, event.position.y);
        let at = scrolled(&handle);
        let from_offset = if track.on_thumb(at, y) {
            at
        } else {
            let to = track.offset_centring_at(y);
            scroll_to(&handle, to);
            to
        };
        if let Some(field) = counts {
            ardia_telemetry::counts::count(field);
        }
        let guard = DragGuard::start(
            window.window_handle().window_id(),
            state.entity_id(),
            event.position,
        );
        state.update(cx, |bar, cx| {
            bar.drag = Some(ThumbDrag {
                from_y: y,
                from_offset,
                _guard: guard,
            });
            cx.notify();
        });
    }
}

impl RenderOnce for ScrollBar {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = self.state.take().unwrap_or_else(|| {
            window.use_keyed_state(ElementId::Name(self.id.clone()), cx, |_, _| {
                ScrollBarState::default()
            })
        });
        canvas(
            move |bounds, window, cx| {
                let mut overlay = self.overlay(state, window, cx).into_any_element();
                overlay.prepaint_as_root(bounds.origin, bounds.size.into(), window, cx);
                overlay
            },
            |_, mut overlay, window, cx| overlay.paint(window, cx),
        )
        .absolute()
        .inset_0()
    }
}

impl ScrollBar {
    fn overlay(
        self,
        state: Entity<ScrollBarState>,
        window: &mut Window,
        cx: &mut App,
    ) -> impl IntoElement {
        let now = motion_clock::now();
        let fade = if cx.reduce_motion() {
            Duration::ZERO
        } else {
            FADE
        };
        let track = self.insets.track(&self.handle);
        let overflows = track.overflows();
        let others_drag = cx.has_active_drag();
        let offset = scrolled(&self.handle);
        let (reveal, held) = state.update(cx, |bar, _| {
            if !overflows || others_drag {
                bar.hovered = false;
            }
            if !overflows {
                bar.drag = None;
                bar.strip = None;
            }
            let moved = bar
                .offset
                .replace(offset)
                .is_some_and(|seen| (seen - offset).abs() > MOVED_SLACK);
            if moved && overflows {
                bar.reveal.wake(now, HOLD);
            }
            (bar.reveal, bar.held())
        });
        let auto_hide = cx.should_auto_hide_scrollbars();
        let opacity = if overflows {
            reveal.opacity(held || !auto_hide, now, fade)
        } else {
            0.0
        };
        if overflows && auto_hide {
            if reveal.fading(held, now, fade) {
                window.request_animation_frame();
            }
            wake_when_hold_ends(&state, reveal, held, now, window, cx);
        }
        let takes_presses = opacity > 0.0 && !others_drag;
        let thumb_top = track.thumb_top(offset);
        let color = if held { self.active } else { self.rest };
        let strip_id = self.id.clone();
        let thumb_id = self.id.clone();
        let hover_state = state.clone();
        let probe_state = state.clone();
        let insets = self.insets;
        div()
            .relative()
            .size_full()
            .when(overflows, |this| {
                this.child(
                    div()
                        .id(SharedString::from(format!("{}:strip", self.id)))
                        .debug_selector(move || format!("scroll-bar-strip:{strip_id}"))
                        .absolute()
                        .top(px(insets.top))
                        .h(px(track.length))
                        .right(px(self.trailing))
                        .w(px(STRIP_WIDTH))
                        .when(!others_drag, |this| {
                            this.on_hover(move |hovered, _, cx| {
                                let hovered = *hovered;
                                hover_state.update(cx, |bar, cx| {
                                    if bar.hovered != hovered {
                                        bar.hovered = hovered;
                                        if !hovered {
                                            bar.reveal.wake(motion_clock::now(), HOLD);
                                        }
                                        cx.notify();
                                    }
                                });
                            })
                        })
                        .when(takes_presses, |this| {
                            this.cursor_default().on_mouse_down(
                                MouseButton::Left,
                                press(&state, &self.handle, insets, self.counts),
                            )
                        })
                        .child(strip_probe(probe_state))
                        .when(opacity > 0.0, |this| {
                            this.child(
                                div()
                                    .debug_selector(move || format!("scroll-bar-thumb:{thumb_id}"))
                                    .absolute()
                                    .top(px(thumb_top))
                                    .right(px(THUMB_EDGE))
                                    .w(px(THUMB_WIDTH))
                                    .h(px(track.thumb_length()))
                                    .rounded(px(THUMB_WIDTH / 2.0))
                                    .bg(color.opacity(opacity)),
                            )
                        }),
                )
            })
            .child(watch(state, self.handle, insets))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(length: f32, viewport: f32, content: f32) -> Track {
        Track {
            length,
            viewport,
            content,
        }
    }

    #[test]
    fn a_list_that_fits_shows_no_bar() {
        assert!(!track(396.0, 400.0, 400.0).overflows());
        assert!(!track(396.0, 400.0, 400.4).overflows());
        assert!(!track(0.0, 0.0, 900.0).overflows());
        assert!(track(396.0, 400.0, 401.0).overflows());
    }

    #[test]
    fn the_thumb_is_as_long_as_the_shown_share_but_never_shorter_than_the_floor() {
        assert_eq!(track(400.0, 400.0, 800.0).thumb_length(), 200.0);
        assert_eq!(track(400.0, 400.0, 40_000.0).thumb_length(), THUMB_MIN);
        assert_eq!(track(10.0, 400.0, 40_000.0).thumb_length(), 10.0);
        assert_eq!(track(400.0, 400.0, 0.0).thumb_length(), 400.0);
    }

    #[test]
    fn the_thumb_travels_the_track_as_the_list_scrolls() {
        let t = track(400.0, 400.0, 800.0);
        assert_eq!(t.thumb_top(0.0), 0.0);
        assert_eq!(t.thumb_top(200.0), 100.0);
        assert_eq!(t.thumb_top(400.0), 200.0);
        assert_eq!(t.thumb_top(900.0), 200.0);
        assert_eq!(t.thumb_top(-50.0), 0.0);
        assert!(t.on_thumb(200.0, 150.0));
        assert!(!t.on_thumb(200.0, 50.0));
        assert_eq!(track(400.0, 400.0, 400.0).thumb_top(10.0), 0.0);
    }

    #[test]
    fn dragging_the_thumb_moves_the_list_by_the_content_to_track_ratio() {
        let t = track(400.0, 400.0, 1200.0);
        let thumb = t.thumb_length();
        let travel = 400.0 - thumb;
        let moved = t.offset_after_drag(100.0, 10.0);
        assert!((moved - (100.0 + 10.0 * 800.0 / travel)).abs() < 1e-3);
        assert_eq!(t.offset_after_drag(100.0, -1000.0), 0.0);
        assert_eq!(t.offset_after_drag(100.0, 1000.0), 800.0);
        assert_eq!(t.offset_after_drag(0.0, travel), 800.0);
        assert_eq!(
            track(24.0, 400.0, 40_000.0).offset_after_drag(30.0, 5.0),
            30.0
        );
    }

    #[test]
    fn a_press_on_the_track_centres_the_thumb_on_the_press() {
        let t = track(400.0, 400.0, 800.0);
        assert_eq!(t.offset_centring_at(200.0), 200.0);
        assert_eq!(t.thumb_top(t.offset_centring_at(300.0)) + 100.0, 300.0);
        assert_eq!(t.offset_centring_at(5.0), 0.0);
        assert_eq!(t.offset_centring_at(399.0), 400.0);
    }

    #[test]
    fn the_bar_shows_while_scrolling_then_fades_after_its_hold() {
        let start = Instant::now();
        let mut reveal = Reveal::default();
        assert_eq!(reveal.opacity(false, start, FADE), 0.0);
        reveal.wake(start, HOLD);
        assert_eq!(reveal.opacity(false, start + HOLD / 2, FADE), 1.0);
        assert_eq!(reveal.hold_left(false, start + HOLD / 2), Some(HOLD / 2));
        let fading = start + HOLD + FADE / 2;
        assert!(reveal.fading(false, fading, FADE));
        let half = reveal.opacity(false, fading, FADE);
        assert!(half > 0.0 && half < 1.0);
        assert_eq!(reveal.opacity(false, start + HOLD + FADE, FADE), 0.0);
        assert!(!reveal.fading(false, start + HOLD + FADE, FADE));
        assert_eq!(reveal.hold_left(false, start + HOLD), None);
    }

    #[test]
    fn hovering_or_dragging_holds_the_bar_and_a_later_wake_extends_it() {
        let start = Instant::now();
        let mut reveal = Reveal::default();
        assert_eq!(reveal.opacity(true, start, FADE), 1.0);
        assert_eq!(reveal.hold_left(true, start), None);
        reveal.wake(start, HOLD);
        reveal.wake(start + HOLD - FLASH, FLASH);
        assert_eq!(reveal.until, Some(start + HOLD));
        reveal.wake(start + HOLD / 2, HOLD);
        assert_eq!(reveal.until, Some(start + HOLD / 2 + HOLD));
        assert_eq!(reveal.opacity(false, start + HOLD, FADE), 1.0);
    }

    #[test]
    fn the_wake_timer_starts_the_fade_even_when_the_clock_lags() {
        let start = Instant::now();
        let mut reveal = Reveal::default();
        reveal.wake(start, HOLD);
        reveal.end_hold(start + Duration::from_millis(10));
        assert_eq!(reveal.until, Some(start + Duration::from_millis(10)));
        assert!(reveal.fading(false, start + Duration::from_millis(20), FADE));
        reveal.end_hold(start + HOLD * 3);
        assert_eq!(reveal.until, Some(start + Duration::from_millis(10)));
    }

    struct ScrolledByCode {
        height: std::rc::Rc<std::cell::Cell<f32>>,
        handle: ScrollHandle,
        p: Palette,
    }

    impl gpui::Render for ScrolledByCode {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            div()
                .w(gpui::px(200.))
                .h(gpui::px(self.height.get()))
                .relative()
                .child(
                    div()
                        .id("scrolled-by-code")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.handle)
                        .children((0..40).map(|row| {
                            div()
                                .flex_none()
                                .h(gpui::px(30.))
                                .child(SharedString::from(format!("row {row}")))
                        })),
                )
                .child(scroll_bar("scrolled-by-code", &self.handle, &self.p))
        }
    }

    #[gpui::test]
    fn a_scroll_applied_during_layout_still_shows_the_bar_where_the_list_went(
        cx: &mut gpui::TestAppContext,
    ) {
        let handle = ScrollHandle::new();
        let p = crate::look::Look::new(
            &crate::mock::fresh_state(),
            "w",
            gpui::WindowAppearance::Light,
        )
        .p;
        let shown = handle.clone();
        let height = std::rc::Rc::new(std::cell::Cell::new(300.0));
        let list_height = height.clone();
        let (view, visual) = cx.add_window_view(move |_, _| ScrolledByCode {
            height: list_height,
            handle: shown,
            p,
        });
        motion_clock::step_by_hand();
        visual.run_until_parked();
        let mut settled = false;
        for _ in 0..8 {
            if visual.update(|window, cx| window.simulate_next_frame(cx)) == 0 {
                settled = true;
                break;
            }
            visual.run_until_parked();
        }
        let hidden = visual
            .debug_bounds("scroll-bar-thumb:scrolled-by-code")
            .is_none();
        visual.update(|_, cx| {
            handle.scroll_to_item(30);
            view.update(cx, |_, cx| cx.notify());
        });
        visual.run_until_parked();
        let went = scrolled(&handle);
        let thumb = visual.debug_bounds("scroll-bar-thumb:scrolled-by-code");
        let resized = visual.update(|window, cx| {
            height.set(180.0);
            window.refresh();
            window.draw(cx).clear(cx);
            window.debug_bounds("scroll-bar-thumb:scrolled-by-code")
        });
        motion_clock::run_freely();
        let resized = resized.expect("the revealed thumb remains visible during resize");
        let viewport = points(handle.bounds().size.height);
        assert_eq!(viewport, 180.0);
        let expected = track(
            viewport - 2.0 * TRACK_END,
            viewport,
            viewport + points(handle.max_offset().y),
        );
        assert!(
            (points(resized.size.height) - expected.thumb_length()).abs() < 1.0,
            "the first resized frame uses the new thumb length: {resized:?}, {expected:?}"
        );
        assert!(settled, "the first frames stop asking for more");
        assert_eq!(
            hidden,
            visual.update(|_, cx| cx.should_auto_hide_scrollbars()),
            "an untouched list follows the system scroller preference"
        );
        assert!(went > 0.0, "the list scrolled to the row");
        let thumb = thumb.expect("the bar shows on the frame that moved the list");
        assert!(
            f32::from(thumb.top()) > 0.0,
            "the thumb sits where the list went: {thumb:?}"
        );
    }

    struct HoverPanel {
        handle: ScrollHandle,
        p: Palette,
        hovered: std::rc::Rc<std::cell::Cell<bool>>,
    }

    impl gpui::Render for HoverPanel {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            let hovered = self.hovered.clone();
            div()
                .id("hover-panel")
                .w(gpui::px(200.))
                .h(gpui::px(300.))
                .relative()
                .on_hover(move |over, _, _| hovered.set(*over))
                .child(
                    div()
                        .id("hover-panel-list")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.handle)
                        .children((0..40).map(|row| {
                            div()
                                .flex_none()
                                .h(gpui::px(30.))
                                .child(SharedString::from(format!("row {row}")))
                        })),
                )
                .child(scroll_bar("hover-panel", &self.handle, &self.p))
        }
    }

    #[gpui::test]
    fn a_panel_that_closes_when_the_pointer_leaves_stays_open_over_its_scroll_bar(
        cx: &mut gpui::TestAppContext,
    ) {
        let handle = ScrollHandle::new();
        let hovered = std::rc::Rc::new(std::cell::Cell::new(false));
        let p = crate::look::Look::new(
            &crate::mock::fresh_state(),
            "w",
            gpui::WindowAppearance::Light,
        )
        .p;
        let (shown, seen) = (handle.clone(), hovered.clone());
        let (_, visual) = cx.add_window_view(move |_, _| HoverPanel {
            handle: shown,
            p,
            hovered: seen,
        });
        visual.run_until_parked();
        let inside = gpui::point(gpui::px(60.), gpui::px(150.));
        visual.simulate_mouse_move(inside, None, gpui::Modifiers::none());
        visual.run_until_parked();
        let in_panel = hovered.get();
        let strip = visual
            .debug_bounds("scroll-bar-strip:hover-panel")
            .expect("an overflowing list has a scroll strip");
        let grab = gpui::point(strip.center().x, strip.top() + gpui::px(20.));
        visual.simulate_mouse_move(grab, None, gpui::Modifiers::none());
        visual.run_until_parked();
        let over_strip = hovered.get();
        visual.simulate_mouse_down(grab, MouseButton::Left, gpui::Modifiers::none());
        visual.run_until_parked();
        let pressed = hovered.get();
        let to = gpui::point(grab.x, grab.y + gpui::px(80.));
        visual.simulate_mouse_move(to, Some(MouseButton::Left), gpui::Modifiers::none());
        visual.run_until_parked();
        let dragging = hovered.get();
        visual.simulate_mouse_up(to, MouseButton::Left, gpui::Modifiers::none());
        visual.run_until_parked();
        assert!(
            in_panel,
            "the panel is hovered with the pointer in its list"
        );
        assert!(over_strip, "the panel stays hovered over its scroll bar");
        assert!(pressed, "pressing the thumb keeps the panel hovered");
        assert!(dragging, "dragging the thumb keeps the panel hovered");
        assert!(scrolled(&handle) > 0.0, "the drag scrolled the list");
    }

    #[test]
    fn reduced_motion_hides_the_bar_at_once_after_its_hold() {
        let start = Instant::now();
        let mut reveal = Reveal::default();
        reveal.wake(start, HOLD);
        assert_eq!(reveal.opacity(false, start + HOLD, Duration::ZERO), 0.0);
        assert!(!reveal.fading(false, start + HOLD, Duration::ZERO));
    }

    struct PressReleasePanel {
        handle: ScrollHandle,
        bar: Entity<ScrollBarState>,
        p: Palette,
    }

    impl gpui::Render for PressReleasePanel {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            div()
                .w(gpui::px(200.))
                .h(gpui::px(300.))
                .relative()
                .child(
                    div()
                        .id("press-release-list")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.handle)
                        .children((0..40).map(|row| {
                            div()
                                .flex_none()
                                .h(gpui::px(30.))
                                .child(SharedString::from(format!("row {row}")))
                        })),
                )
                .child(scroll_bar("press-release", &self.handle, &self.p).state(self.bar.clone()))
        }
    }

    #[gpui::test]
    fn press_and_release_between_frames_does_not_leave_drag_stuck(cx: &mut gpui::TestAppContext) {
        let handle = ScrollHandle::new();
        let p = crate::look::Look::new(
            &crate::mock::fresh_state(),
            "w",
            gpui::WindowAppearance::Light,
        )
        .p;
        let bar = cx.new(|_| ScrollBarState::default());
        let bar_view = bar.clone();
        let (_, visual) = cx.add_window_view(move |_, _| PressReleasePanel {
            handle,
            bar: bar_view,
            p,
        });
        visual.run_until_parked();
        let strip = visual
            .debug_bounds("scroll-bar-strip:press-release")
            .expect("an overflowing list has a scroll strip");
        let grab = gpui::point(strip.center().x, strip.top() + gpui::px(20.));
        visual.simulate_mouse_move(grab, None, gpui::Modifiers::none());
        visual.run_until_parked();
        visual.simulate_mouse_down(grab, MouseButton::Left, gpui::Modifiers::none());
        let dragging_mid = visual.update(|_, cx| bar.read(cx).is_dragging());
        visual.simulate_mouse_up(grab, MouseButton::Left, gpui::Modifiers::none());
        let dragging_after = visual.update(|_, cx| bar.read(cx).is_dragging());
        visual.run_until_parked();
        let dragging_settled = visual.update(|_, cx| bar.read(cx).is_dragging());
        let active_after = visual.update(|window, _| active_drag(window).is_some());
        assert!(dragging_mid, "mouse down starts a drag");
        assert!(
            !dragging_after,
            "mouse up before the next frame immediately ends the drag"
        );
        assert!(
            !dragging_settled,
            "the drag stays ended after the following frame"
        );
        assert!(!active_after, "no active drag marker remains");
    }
}
