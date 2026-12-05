use std::cell::{Cell, RefCell};
use std::ptr::NonNull;
use std::sync::{OnceLock, Weak};
use std::time::Duration;

use block2::RcBlock;
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject, Bool, ClassBuilder, Sel};
use objc2::{class, msg_send, sel};
use objc2_app_kit::{NSEvent, NSEventType};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use serde_json::{Value, json};

use super::{Kind, Point, Release, Site, Tracker, Verdict, coordinator, enabled, tracker};
use crate::coordinator::AppCoordinator;

const RIGHT_BUTTON: usize = 1 << 1;
const NONACTIVATING_PANEL: usize = 1 << 7;
const BUFFERED: usize = 2;
const TRANSIENT: usize = 1 << 3;
const IGNORES_CYCLE: usize = 1 << 6;
const FULL_SCREEN_AUXILIARY: usize = 1 << 8;
const ABOVE: isize = 1;
const ROUND: usize = 1;
const LINE_WIDTH: f64 = 4.0;
const BADGE_RADIUS: f64 = 8.0;
const BADGE_PAD_X: f64 = 14.0;
const BADGE_PAD_Y: f64 = 7.0;
const LABEL_SIZE: f64 = 15.0;
const SEMIBOLD: f64 = 0.3;

struct Trail {
    panel: Retained<AnyObject>,
    view: Retained<AnyObject>,
    label: Retained<AnyObject>,
    title: Option<&'static str>,
}

#[derive(Default)]
struct Drawn {
    points: Vec<NSPoint>,
    badge: Option<NSRect>,
}

thread_local! {
    static PRESS: RefCell<Option<Retained<NSEvent>>> = const { RefCell::new(None) };
    static PAGE: RefCell<Option<objc2::rc::Weak<AnyObject>>> = const { RefCell::new(None) };
    static WINDOW: RefCell<Option<Retained<AnyObject>>> = const { RefCell::new(None) };
    static CLOSING: RefCell<Option<Retained<AnyObject>>> = const { RefCell::new(None) };
    static TRAIL: RefCell<Option<Trail>> = const { RefCell::new(None) };
    static DRAWN: RefCell<Drawn> = RefCell::new(Drawn::default());
    static DRIVING: Cell<bool> = const { Cell::new(false) };
    static GESTURE: Cell<u64> = const { Cell::new(0) };
}

pub fn driving<R>(run: impl FnOnce() -> R) -> R {
    let before = DRIVING.replace(true);
    let out = run();
    DRIVING.set(before);
    out
}

fn me() -> Option<std::sync::Arc<AppCoordinator>> {
    coordinator().get().and_then(Weak::upgrade)
}

pub fn install() {
    let handler = RcBlock::new(|event: NonNull<NSEvent>| -> *mut NSEvent {
        if passes(event) {
            event.as_ptr()
        } else {
            std::ptr::null_mut()
        }
    });
    let mask: u64 = (1 << NSEventType::RightMouseDown.0)
        | (1 << NSEventType::RightMouseDragged.0)
        | (1 << NSEventType::RightMouseUp.0);
    let monitor: Option<Retained<AnyObject>> = unsafe {
        msg_send![class!(NSEvent), addLocalMonitorForEventsMatchingMask: mask, handler: &*handler]
    };
    std::mem::forget(monitor);
    std::mem::forget(handler);
    observe_resign_active();
}

fn notification_center() -> Option<Retained<AnyObject>> {
    unsafe { msg_send![class!(NSNotificationCenter), defaultCenter] }
}

fn observe(name: &str, object: Option<&AnyObject>) -> Option<Retained<AnyObject>> {
    let center = notification_center()?;
    let queue: Option<Retained<AnyObject>> =
        unsafe { msg_send![class!(NSOperationQueue), mainQueue] };
    let queue = queue?;
    let block = RcBlock::new(|_: NonNull<AnyObject>| cancel());
    let name = NSString::from_str(name);
    let object: *const AnyObject = object.map_or(std::ptr::null(), |o| o as *const AnyObject);
    unsafe {
        msg_send![
            &*center,
            addObserverForName: &*name,
            object: object,
            queue: &*queue,
            usingBlock: &*block
        ]
    }
}

fn observe_resign_active() {
    std::mem::forget(observe("NSApplicationDidResignActiveNotification", None));
}

fn stop_observing_close() {
    let Some(token) = CLOSING.take() else {
        return;
    };
    if let Some(center) = notification_center() {
        let _: () = unsafe { msg_send![&*center, removeObserver: &*token] };
    }
}

fn passes(event: NonNull<NSEvent>) -> bool {
    let shown = unsafe { event.as_ref() };
    let kind = match shown.r#type() {
        NSEventType::RightMouseDown => Kind::Down,
        NSEventType::RightMouseDragged => Kind::Dragged,
        NSEventType::RightMouseUp => Kind::Up,
        _ => return true,
    };
    let untouched = tracker(|tracker| {
        tracker.lets_through(kind, shown.timestamp())
            || (kind == Kind::Down && !enabled() && !tracker.is_tracking())
    });
    if untouched {
        return true;
    }
    let Some(me) = me() else {
        return true;
    };
    if kind == Kind::Down && me.is_shutting_down() && !tracker(|t| t.is_tracking()) {
        return true;
    }
    match kind {
        Kind::Down => began(&me, event),
        Kind::Dragged => moved(shown),
        Kind::Up => ended(&me, shown),
    }
}

fn point(at: NSPoint) -> Point {
    Point::new(at.x, at.y)
}

fn event_window(event: &NSEvent) -> Option<Retained<AnyObject>> {
    unsafe { msg_send![event, window] }
}

fn screen_point(event: &NSEvent) -> Point {
    let at = event.locationInWindow();
    match event_window(event) {
        Some(window) => point(unsafe { msg_send![&*window, convertPointToScreen: at] }),
        None => point(at),
    }
}

fn hit_view(window: &AnyObject, at: NSPoint) -> *mut AnyObject {
    unsafe {
        let content: *mut AnyObject = msg_send![window, contentView];
        if content.is_null() {
            return std::ptr::null_mut();
        }
        let frame: *mut AnyObject = msg_send![content, superview];
        let root = if frame.is_null() { content } else { frame };
        msg_send![root, hitTest: at]
    }
}

fn within(hit: *mut AnyObject, view: usize) -> bool {
    if hit.is_null() || view == 0 {
        return false;
    }
    if hit as usize == view {
        return true;
    }
    let inside: Bool = unsafe { msg_send![hit, isDescendantOf: view as *mut AnyObject] };
    inside.as_bool()
}

fn site_at(me: &AppCoordinator, window: &AnyObject, at: NSPoint) -> Option<Site> {
    let window_id = me.window_of_native(window as *const AnyObject as usize)?;
    let hit = hit_view(window, at);
    let handle = window as *const AnyObject as *mut std::ffi::c_void;
    let tab = unsafe { ardia_engine::macos::tab_at(handle, at.x, at.y) }
        .and_then(|engine_tab| me.state_tab(engine_tab))
        .or_else(|| crate::webkit::page::page_under_press(Some(window), at))?;
    let views = me.tab_views(&tab)?;
    let page = views.page_view?.as_ptr() as usize;
    if !within(hit, page) {
        return None;
    }
    if views
        .devtools_view
        .is_some_and(|devtools| within(hit, devtools.as_ptr() as usize))
    {
        return None;
    }
    let state = me.store().snapshot();
    super::admits(&state, &window_id, &tab).then_some(Site {
        window: window_id,
        tab,
        page,
    })
}

fn began(me: &AppCoordinator, event: NonNull<NSEvent>) -> bool {
    finish();
    let shown = unsafe { event.as_ref() };
    let window = event_window(shown);
    let at = shown.locationInWindow();
    let clean = super::modifiers_allow(shown.modifierFlags().0 as u64);
    let site = window
        .as_deref()
        .filter(|_| clean && enabled())
        .and_then(|window| site_at(me, window, at));
    let screen = screen_point(shown);
    let driving = DRIVING.get();
    let verdict = tracker(|t| t.press(shown.timestamp(), site, point(at), screen, driving));
    if verdict == Verdict::Pass {
        return true;
    }
    PRESS.set(unsafe { Retained::retain(event.as_ptr()) });
    let page = tracker(|t| t.site().map(|site| site.page));
    PAGE.set(page.map(|page| {
        let page = unsafe { &*(page as *const AnyObject) };
        objc2::rc::Weak::new(page)
    }));
    CLOSING.set(
        window
            .as_deref()
            .and_then(|w| observe("NSWindowWillCloseNotification", Some(w))),
    );
    WINDOW.set(window);
    let serial = GESTURE.get().wrapping_add(1);
    GESTURE.set(serial);
    if !DRIVING.get() {
        watch_release(serial);
    }
    false
}

fn moved(event: &NSEvent) -> bool {
    if !enabled() {
        cancel();
    }
    let screen = screen_point(event);
    let verdict = tracker(|t| t.drag(screen));
    match verdict {
        Verdict::Pass => true,
        Verdict::Swallow => false,
        Verdict::Draw { points, title } => {
            draw(&points, title);
            false
        }
    }
}

fn page_alive(site: &Site) -> bool {
    PAGE.with_borrow(|page| {
        page.as_ref()
            .and_then(objc2::rc::Weak::load)
            .is_some_and(|alive| Retained::as_ptr(&alive) as usize == site.page)
    })
}

fn still_there(me: &AppCoordinator, window: Option<&AnyObject>, site: &Site, at: Point) -> bool {
    let Some(window) = window else {
        return false;
    };
    let visible: Bool = unsafe { msg_send![window, isVisible] };
    visible.as_bool()
        && page_alive(site)
        && site_at(me, window, NSPoint::new(at.x, at.y)).as_ref() == Some(site)
}

fn ended(me: &AppCoordinator, event: &NSEvent) -> bool {
    let window = WINDOW.take();
    let press = PRESS.take();
    let screen = screen_point(event);
    let serial = GESTURE.get();
    let pressed = tracker(|t| t.pressed());
    let there = pressed
        .as_ref()
        .is_some_and(|(site, at)| still_there(me, window.as_deref(), site, *at));
    if GESTURE.get() != serial {
        return false;
    }
    let live = enabled() && !me.is_shutting_down();
    let release = tracker(|t| t.release(event.timestamp(), screen, live, |_, _| there));
    finish();
    match release {
        Release::Pass => true,
        Release::Cancelled | Release::PageGone | Release::Unrecognized => false,
        Release::Replay => {
            replay(press.as_deref(), event);
            false
        }
        Release::Run { site, action } => {
            let ran = me.run_mouse_gesture(&site, action);
            tracker(|t| t.ran(action, ran));
            false
        }
    }
}

fn replay(press: Option<&NSEvent>, release: &NSEvent) {
    let Some(press) = press else {
        return;
    };
    let app: Option<Retained<AnyObject>> =
        unsafe { msg_send![class!(NSApplication), sharedApplication] };
    let Some(app) = app else {
        return;
    };
    unsafe {
        let _: () = msg_send![&*app, postEvent: release, atStart: Bool::YES];
        let _: () = msg_send![&*app, postEvent: press, atStart: Bool::YES];
    }
}

pub fn cancel() {
    if tracker(Tracker::cancel) {
        close_trail();
    }
}

pub fn shut_down() {
    tracker(Tracker::clear);
    GESTURE.set(GESTURE.get().wrapping_add(1));
    finish();
}

fn finish() {
    WINDOW.set(None);
    PRESS.set(None);
    PAGE.set(None);
    stop_observing_close();
    close_trail();
}

fn uptime() -> f64 {
    let info: Option<Retained<AnyObject>> =
        unsafe { msg_send![class!(NSProcessInfo), processInfo] };
    info.map_or(0.0, |info| unsafe { msg_send![&*info, systemUptime] })
}

fn right_button_down() -> bool {
    let pressed: usize = unsafe { msg_send![class!(NSEvent), pressedMouseButtons] };
    pressed & RIGHT_BUTTON != 0
}

fn watch_release(serial: u64) {
    let delay = Duration::from_secs_f64(super::RELEASE_WATCH_SECONDS);
    crate::counted::main_queue::later_on_main(crate::counted::token(), delay, move || {
        if GESTURE.get() != serial {
            return;
        }
        let now = uptime();
        let held = right_button_down();
        let (abandoned, tracking) = tracker(|tracker| {
            let abandoned = tracker.watch(now, held);
            (abandoned, tracker.is_tracking())
        });
        if abandoned || !tracking {
            finish();
        } else {
            watch_release(serial);
        }
    });
}

fn registered(name: &std::ffi::CStr, build: impl FnOnce() -> Option<&'static AnyClass>) -> usize {
    AnyClass::get(name)
        .or_else(build)
        .map_or(0, |class| class as *const AnyClass as usize)
}

fn class_at(raw: usize) -> Option<&'static AnyClass> {
    (raw != 0).then(|| unsafe { &*(raw as *const AnyClass) })
}

extern "C" fn never(_: &AnyObject, _: Sel) -> Bool {
    Bool::NO
}

fn panel_class() -> Option<&'static AnyClass> {
    static CLASS: OnceLock<usize> = OnceLock::new();
    class_at(*CLASS.get_or_init(|| {
        registered(c"ArdiaGpuiGestureTrailPanel", || {
            let mut builder =
                ClassBuilder::new(c"ArdiaGpuiGestureTrailPanel", AnyClass::get(c"NSPanel")?)?;
            unsafe {
                builder.add_method(sel!(canBecomeKeyWindow), never as extern "C" fn(_, _) -> _);
                builder.add_method(sel!(canBecomeMainWindow), never as extern "C" fn(_, _) -> _);
            }
            Some(builder.register())
        })
    }))
}

extern "C" fn draw_trail(_: &AnyObject, _: Sel, _: NSRect) {
    DRAWN.with_borrow(|drawn| unsafe {
        if let Some((first, rest)) = drawn.points.split_first()
            && !rest.is_empty()
        {
            let path: Retained<AnyObject> = msg_send![class!(NSBezierPath), bezierPath];
            let _: () = msg_send![&*path, moveToPoint: *first];
            for next in rest {
                let _: () = msg_send![&*path, lineToPoint: *next];
            }
            let _: () = msg_send![&*path, setLineWidth: LINE_WIDTH];
            let _: () = msg_send![&*path, setLineCapStyle: ROUND];
            let _: () = msg_send![&*path, setLineJoinStyle: ROUND];
            let accent: Retained<AnyObject> = msg_send![class!(NSColor), controlAccentColor];
            let color: Retained<AnyObject> = msg_send![&*accent, colorWithAlphaComponent: 0.9f64];
            let _: () = msg_send![&*color, setStroke];
            let _: () = msg_send![&*path, stroke];
        }
        if let Some(badge) = drawn.badge {
            let shape: Retained<AnyObject> = msg_send![
                class!(NSBezierPath),
                bezierPathWithRoundedRect: badge,
                xRadius: BADGE_RADIUS,
                yRadius: BADGE_RADIUS
            ];
            let fill: Retained<AnyObject> =
                msg_send![class!(NSColor), colorWithWhite: 0.0f64, alpha: 0.72f64];
            let _: () = msg_send![&*fill, setFill];
            let _: () = msg_send![&*shape, fill];
        }
    });
}

fn view_class() -> Option<&'static AnyClass> {
    static CLASS: OnceLock<usize> = OnceLock::new();
    class_at(*CLASS.get_or_init(|| {
        registered(c"ArdiaGpuiGestureTrailView", || {
            let mut builder =
                ClassBuilder::new(c"ArdiaGpuiGestureTrailView", AnyClass::get(c"NSView")?)?;
            unsafe {
                builder.add_method(sel!(drawRect:), draw_trail as extern "C" fn(_, _, _));
            }
            Some(builder.register())
        })
    }))
}

impl Trail {
    fn over(window: &AnyObject) -> Option<Trail> {
        let panel_class = panel_class()?;
        let view_class = view_class()?;
        unsafe {
            let frame: NSRect = msg_send![window, frame];
            let allocated: Allocated<AnyObject> = msg_send![panel_class, alloc];
            let panel: Option<Retained<AnyObject>> = msg_send![
                allocated,
                initWithContentRect: frame,
                styleMask: NONACTIVATING_PANEL,
                backing: BUFFERED,
                defer: Bool::NO
            ];
            let panel = panel?;
            let _: () = msg_send![&*panel, setReleasedWhenClosed: Bool::NO];
            let _: () = msg_send![&*panel, setOpaque: Bool::NO];
            let clear: Retained<AnyObject> = msg_send![class!(NSColor), clearColor];
            let _: () = msg_send![&*panel, setBackgroundColor: &*clear];
            let _: () = msg_send![&*panel, setHasShadow: Bool::NO];
            let _: () = msg_send![&*panel, setIgnoresMouseEvents: Bool::YES];
            let behavior = TRANSIENT | IGNORES_CYCLE | FULL_SCREEN_AUXILIARY;
            let _: () = msg_send![&*panel, setCollectionBehavior: behavior];
            let allocated: Allocated<AnyObject> = msg_send![view_class, alloc];
            let bounds = NSRect::new(NSPoint::new(0.0, 0.0), frame.size);
            let view: Option<Retained<AnyObject>> = msg_send![allocated, initWithFrame: bounds];
            let view = view?;
            let empty = NSString::from_str("");
            let label: Option<Retained<AnyObject>> =
                msg_send![class!(NSTextField), labelWithString: &*empty];
            let label = label?;
            let font: Retained<AnyObject> =
                msg_send![class!(NSFont), systemFontOfSize: LABEL_SIZE, weight: SEMIBOLD];
            let _: () = msg_send![&*label, setFont: &*font];
            let white: Retained<AnyObject> = msg_send![class!(NSColor), whiteColor];
            let _: () = msg_send![&*label, setTextColor: &*white];
            let _: () = msg_send![&*label, setHidden: Bool::YES];
            let _: () = msg_send![&*view, addSubview: &*label];
            let _: () = msg_send![&*panel, setContentView: &*view];
            let _: () = msg_send![window, addChildWindow: &*panel, ordered: ABOVE];
            Some(Trail {
                panel,
                view,
                label,
                title: None,
            })
        }
    }

    fn show_title(&mut self, title: Option<&'static str>) -> Option<NSRect> {
        let Some(title) = title else {
            if self.title.take().is_some() {
                let _: () = unsafe { msg_send![&*self.label, setHidden: Bool::YES] };
            }
            return None;
        };
        unsafe {
            if self.title != Some(title) {
                let text = NSString::from_str(title);
                let _: () = msg_send![&*self.label, setStringValue: &*text];
                let _: () = msg_send![&*self.label, sizeToFit];
                self.title = Some(title);
            }
            let label: NSRect = msg_send![&*self.label, frame];
            let bounds: NSRect = msg_send![&*self.view, bounds];
            let size = NSSize::new(
                label.size.width + 2.0 * BADGE_PAD_X,
                label.size.height + 2.0 * BADGE_PAD_Y,
            );
            let origin = NSPoint::new(
                (bounds.size.width - size.width) / 2.0,
                (bounds.size.height - size.height) / 2.0,
            );
            let at = NSPoint::new(origin.x + BADGE_PAD_X, origin.y + BADGE_PAD_Y);
            let _: () = msg_send![&*self.label, setFrameOrigin: at];
            let _: () = msg_send![&*self.label, setHidden: Bool::NO];
            Some(NSRect::new(origin, size))
        }
    }

    fn close(self) {
        unsafe {
            let parent: *mut AnyObject = msg_send![&*self.panel, parentWindow];
            if !parent.is_null() {
                let _: () = msg_send![parent, removeChildWindow: &*self.panel];
            }
            let _: () = msg_send![&*self.panel, orderOut: std::ptr::null::<AnyObject>()];
        }
    }
}

fn draw(points: &[Point], title: Option<&'static str>) {
    let window = WINDOW.with_borrow(Clone::clone);
    TRAIL.with_borrow_mut(|trail| {
        if trail.is_none() {
            *trail = window.as_deref().and_then(Trail::over);
        }
        let Some(trail) = trail.as_mut() else {
            return;
        };
        let frame: NSRect = unsafe { msg_send![&*trail.panel, frame] };
        let badge = trail.show_title(title);
        DRAWN.with_borrow_mut(|drawn| {
            drawn.points = points
                .iter()
                .map(|p| NSPoint::new(p.x - frame.origin.x, p.y - frame.origin.y))
                .collect();
            drawn.badge = badge;
        });
        let _: () = unsafe { msg_send![&*trail.view, setNeedsDisplay: Bool::YES] };
    });
}

fn close_trail() {
    if let Some(trail) = TRAIL.take() {
        trail.close();
    }
    DRAWN.set(Drawn::default());
}

pub fn trail_report() -> Value {
    TRAIL.with_borrow(|trail| {
        let Some(trail) = trail else {
            return Value::Null;
        };
        unsafe {
            let number: isize = msg_send![&*trail.panel, windowNumber];
            let parent: *mut AnyObject = msg_send![&*trail.panel, parentWindow];
            let parent_number: isize = if parent.is_null() {
                0
            } else {
                msg_send![parent, windowNumber]
            };
            let key: Bool = msg_send![&*trail.panel, canBecomeKeyWindow];
            let main: Bool = msg_send![&*trail.panel, canBecomeMainWindow];
            let ignores: Bool = msg_send![&*trail.panel, ignoresMouseEvents];
            let visible: Bool = msg_send![&*trail.panel, isVisible];
            json!({
                "window": number,
                "parent": parent_number,
                "title": trail.title,
                "points": DRAWN.with_borrow(|drawn| drawn.points.len()),
                "canBecomeKey": key.as_bool(),
                "canBecomeMain": main.as_bool(),
                "ignoresMouseEvents": ignores.as_bool(),
                "visible": visible.as_bool(),
            })
        }
    })
}
