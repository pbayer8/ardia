use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::time::{Duration, Instant};

use ardia_state::TabId;
use gpui::{AnyElement, Bounds, IntoElement, Pixels, Point, Styled, canvas};

use crate::msg::MenuTarget;
use crate::window::chrome::Chrome;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Holders {
    pub menu: bool,
    pub rename: bool,
    pub icon_picker: bool,
    pub downloads: bool,
    pub popover: bool,
    pub panel: bool,
    pub find: bool,
    pub history_menu: bool,
    pub extension_popup: bool,
}

impl Holders {
    pub fn hold_hover(&self) -> bool {
        self.menu
            || self.rename
            || self.icon_picker
            || self.downloads
            || self.popover
            || self.panel
            || self.find
            || self.history_menu
            || self.extension_popup
    }
}

pub const PEEK_ARRIVAL_MS: u64 = 400;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Slides {
    pub dock_until: Option<Instant>,
    pub peek_leaving_until: Option<Instant>,
    pub peek_arrived_at: Option<Instant>,
}

impl Slides {
    pub fn sliding(&self, now: Instant) -> bool {
        self.dock_until.is_some_and(|until| now < until)
            || self.peek_leaving_until.is_some_and(|until| now < until)
            || self.peek_arrived_at.is_some_and(|at| {
                now.saturating_duration_since(at) < Duration::from_millis(PEEK_ARRIVAL_MS)
            })
    }
}

#[derive(Clone, Debug, Default)]
struct FieldBounds {
    sidebar: Option<Bounds<Pixels>>,
    toolbar: HashMap<TabId, Bounds<Pixels>>,
}

thread_local! {
    static SLIDES: RefCell<HashMap<String, Slides>> = RefCell::new(HashMap::new());
    static HELD: RefCell<HashMap<String, bool>> = RefCell::new(HashMap::new());
    static FIELD_BOUNDS: RefCell<HashMap<String, FieldBounds>> = RefCell::new(HashMap::new());
    static NATIVE_MENUS: Cell<usize> = const { Cell::new(0) };
}

pub(crate) fn forget_window(window: &str) {
    SLIDES.with(|slides| crate::window::forget::drop_window_keys(&mut slides.borrow_mut(), window));
    HELD.with(|held| crate::window::forget::drop_window_keys(&mut held.borrow_mut(), window));
    FIELD_BOUNDS
        .with(|bounds| crate::window::forget::drop_window_keys(&mut bounds.borrow_mut(), window));
}

#[cfg(test)]
pub(crate) fn kept_for(window: &str) -> Vec<(&'static str, usize)> {
    vec![
        (
            "hover_hold::SLIDES",
            SLIDES
                .with(|slides| crate::window::forget::count_window_keys(&slides.borrow(), window)),
        ),
        (
            "hover_hold::HELD",
            HELD.with(|held| crate::window::forget::count_window_keys(&held.borrow(), window)),
        ),
        (
            "hover_hold::FIELD_BOUNDS",
            FIELD_BOUNDS
                .with(|bounds| crate::window::forget::count_window_keys(&bounds.borrow(), window)),
        ),
    ]
}

pub fn record_sidebar_field(window: &str, bounds: Bounds<Pixels>) {
    FIELD_BOUNDS.with(|map| {
        map.borrow_mut()
            .entry(window.to_owned())
            .or_default()
            .sidebar = Some(bounds);
    });
}

pub fn record_toolbar_field(window: &str, tab: TabId, bounds: Bounds<Pixels>) {
    FIELD_BOUNDS.with(|map| {
        map.borrow_mut()
            .entry(window.to_owned())
            .or_default()
            .toolbar
            .insert(tab, bounds);
    });
}

pub fn clear_sidebar_field(window: &str) {
    FIELD_BOUNDS.with(|map| {
        if let Some(entry) = map.borrow_mut().get_mut(window) {
            entry.sidebar = None;
        }
    });
}

pub fn clear_toolbar_field(window: &str) {
    FIELD_BOUNDS.with(|map| {
        if let Some(entry) = map.borrow_mut().get_mut(window) {
            entry.toolbar.clear();
        }
    });
}

pub fn retain_toolbar_fields(window: &str, keep: impl Fn(&TabId) -> bool) {
    FIELD_BOUNDS.with(|map| {
        if let Some(entry) = map.borrow_mut().get_mut(window) {
            entry.toolbar.retain(|tab, _| keep(tab));
        }
    });
}

pub fn pointer_in_sidebar_field(window: &str, point: Point<Pixels>) -> bool {
    FIELD_BOUNDS.with(|map| {
        map.borrow()
            .get(window)
            .and_then(|entry| entry.sidebar)
            .is_some_and(|bounds| bounds.contains(&point))
    })
}

pub fn pointer_in_toolbar_field(window: &str, point: Point<Pixels>) -> bool {
    FIELD_BOUNDS.with(|map| {
        map.borrow()
            .get(window)
            .is_some_and(|entry| entry.toolbar.values().any(|bounds| bounds.contains(&point)))
    })
}

pub fn sidebar_field_probe(window: String) -> AnyElement {
    canvas(
        move |bounds, _, _| record_sidebar_field(&window, bounds),
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

pub fn toolbar_field_probe(window: String, tab: TabId) -> AnyElement {
    canvas(
        move |bounds, _, _| record_toolbar_field(&window, tab.clone(), bounds),
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

pub fn address_field_held(c: &Chrome) -> bool {
    use ardia_state::windows::Popover;
    let sidebar = c.layout.sidebar_shows_address();
    let popover_held = match &c.window.chrome.popover {
        Some(Popover::SiteControls | Popover::BlockedPopups | Popover::Extensions) => true,
        Some(Popover::Zoom) => !c.ui.zoom_bubble,
        Some(Popover::Custom(name)) if name == crate::site::render::HIDDEN_ELEMENTS_POPOVER => true,
        Some(Popover::Cast(..)) => sidebar,
        _ => false,
    };
    let menu_held = match &c.ui.menu {
        Some((MenuTarget::UrlBar(..), _)) => true,
        Some((MenuTarget::Extensions | MenuTarget::Extension(_) | MenuTarget::CastRoutes, _)) => {
            sidebar
        }
        _ => false,
    };
    let sidebar_overlay = sidebar && c.host.extension_popup(&c.window.id).is_some();
    popover_held || menu_held || sidebar_overlay
}

pub fn address_field_hovered(c: &Chrome) -> bool {
    c.ui.url_hover || address_field_held(c)
}

pub fn native_menu_opened() {
    NATIVE_MENUS.with(|n| n.set(n.get() + 1));
}

pub fn native_menu_closed() {
    NATIVE_MENUS.with(|n| n.set(n.get().saturating_sub(1)));
}

pub fn native_menu_shown() -> bool {
    NATIVE_MENUS.with(Cell::get) > 0
}

pub fn holders_of(c: &Chrome) -> Holders {
    use ardia_state::windows::Popover;
    let window = c.window.id.as_str();
    let popover = c.window.chrome.popover.as_ref();
    Holders {
        menu: c.ui.menu.is_some(),
        rename: c.ui.rename.is_some(),
        icon_picker: crate::sidebar::icon_picker::is_open(window),
        downloads: c.window.chrome.downloads_open || matches!(popover, Some(Popover::Downloads)),
        popover: popover.is_some_and(|p| !matches!(p, Popover::Downloads | Popover::History)),
        panel: c.window.chrome.command_bar.open,
        find: c
            .state
            .tabs
            .values()
            .any(|tab| tab.window_id == c.window.id && tab.live.find.open),
        history_menu: matches!(popover, Some(Popover::History)),
        extension_popup: c.host.extension_popup(&c.window.id).is_some(),
    }
}

pub fn note(c: &Chrome) {
    let held = holders_of(c).hold_hover();
    HELD.with(|h| h.borrow_mut().insert(c.window.id.as_str().to_owned(), held));
}

pub fn set(window: &str, held: bool) {
    HELD.with(|h| h.borrow_mut().insert(window.to_owned(), held));
}

pub fn note_slides(
    window: &str,
    dock: &crate::window::motion::Motion,
    peek: &crate::window::motion::Motion,
    now: Instant,
) {
    SLIDES.with(|slides| {
        let mut slides = slides.borrow_mut();
        let entry = slides.entry(window.to_owned()).or_default();
        entry.dock_until = dock.ends_at().filter(|_| dock.running(now));
        let peek_shown = peek.target() > 0.5;
        entry.peek_leaving_until = peek.ends_at().filter(|_| !peek_shown && peek.running(now));
        if !peek_shown {
            entry.peek_arrived_at = None;
        }
    });
}

pub fn note_peek_arrived(window: &str, at: Instant) {
    SLIDES.with(|slides| {
        slides
            .borrow_mut()
            .entry(window.to_owned())
            .or_default()
            .peek_arrived_at = Some(at);
    });
}

pub fn sidebar_sliding(window: &str) -> bool {
    let now = crate::sidebar::motion_clock::now();
    SLIDES.with(|slides| {
        slides
            .borrow()
            .get(window)
            .is_some_and(|slides| slides.sliding(now))
    })
}

pub fn hover_held(window: &str) -> bool {
    native_menu_shown() || HELD.with(|h| h.borrow().get(window).copied().unwrap_or(false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_owner_holds_hover() {
        assert!(!Holders::default().hold_hover());
        for holders in [
            Holders {
                menu: true,
                ..Default::default()
            },
            Holders {
                rename: true,
                ..Default::default()
            },
            Holders {
                icon_picker: true,
                ..Default::default()
            },
            Holders {
                downloads: true,
                ..Default::default()
            },
            Holders {
                popover: true,
                ..Default::default()
            },
            Holders {
                panel: true,
                ..Default::default()
            },
            Holders {
                find: true,
                ..Default::default()
            },
            Holders {
                history_menu: true,
                ..Default::default()
            },
            Holders {
                extension_popup: true,
                ..Default::default()
            },
        ] {
            assert!(holders.hold_hover());
        }
    }

    #[test]
    fn the_sidebar_counts_as_sliding_while_the_dock_moves_and_the_peek_comes_or_goes() {
        use crate::window::motion::{Curve, Motion};
        let start = Instant::now();
        let ms = |n: u64| start + Duration::from_millis(n);
        let mut dock = Motion::rest(0.0);
        let mut peek = Motion::rest(0.0);
        dock.go(1.0, Duration::from_millis(200), Curve::Linear, start);
        note_slides("w-slide-test", &dock, &peek, start);
        let slides = SLIDES.with(|s| s.borrow()["w-slide-test"]);
        assert!(slides.sliding(ms(150)));
        assert!(!slides.sliding(ms(201)));
        dock.snap(1.0);
        peek.go(1.0, Duration::from_millis(150), Curve::Linear, start);
        note_peek_arrived("w-slide-test", start);
        note_slides("w-slide-test", &dock, &peek, start);
        let slides = SLIDES.with(|s| s.borrow()["w-slide-test"]);
        assert!(slides.sliding(ms(399)));
        assert!(!slides.sliding(ms(401)));
        peek.go(0.0, Duration::from_millis(150), Curve::Linear, ms(500));
        note_slides("w-slide-test", &dock, &peek, ms(500));
        let slides = SLIDES.with(|s| s.borrow()["w-slide-test"]);
        assert_eq!(slides.peek_arrived_at, None);
        assert!(slides.sliding(ms(600)));
        assert!(!slides.sliding(ms(651)));
        peek.snap(0.0);
        dock.snap(1.0);
        note_slides("w-slide-test", &dock, &peek, ms(700));
        assert!(!sidebar_sliding("w-slide-test"));
    }

    #[test]
    fn a_native_menu_holds_hover_in_every_window_until_it_closes() {
        set("w-hold-test", false);
        assert!(!hover_held("w-hold-test"));
        native_menu_opened();
        assert!(hover_held("w-hold-test"));
        native_menu_closed();
        assert!(!hover_held("w-hold-test"));
        set("w-hold-test", true);
        assert!(hover_held("w-hold-test"));
        set("w-hold-test", false);
    }
}
