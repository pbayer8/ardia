use std::cell::RefCell;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use ardia_state::TabId;
use ardia_theme::layout::sidebar;
use ardia_theme::motion::CubicBezier;
use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, Hsla, InspectorElementId,
    IntoElement, LayoutId, ParentElement, Pixels, Point, SharedString, Styled, Window, canvas, div,
    point, prelude::*,
};

use crate::primitives::fade_label::fade_label;
use crate::primitives::favicon::{Favicon, render_favicon};
use crate::primitives::icons::{Icon, icon};
use crate::scale::px;
use crate::sidebar::motion_clock;

pub const SLIDE_MS: u64 = 140;
pub const CLOSE_FADE_MS: u64 = 100;
pub const APPEAR_MS: u64 = 140;
pub const MAX_APPEARING: usize = 4;

#[derive(Clone, Debug)]
pub struct RowSnap {
    pub title: SharedString,
    pub favicon: Favicon,
    pub indent: f32,
    pub hovered: bool,
    pub ink: Hsla,
    pub hover: Hsla,
    pub icon_size: f32,
    pub title_size: f32,
    pub icon_ink: Hsla,
    pub palette: crate::look::Palette,
}

#[derive(Clone, Debug)]
struct Ghost {
    snap: RowSnap,
    top: f32,
    left: f32,
    width: f32,
    since: Instant,
}

#[derive(Clone, Copy, Debug, Default)]
struct RowPlace {
    frame: u64,
    rel: f32,
    top: f32,
    left: f32,
    width: f32,
    slide_from: f32,
    since: Option<Instant>,
    pass: u64,
}

type OriginMark = (f32, f32, u64);

thread_local! {
    static SNAPS: RefCell<HashMap<(String, TabId), RowSnap>> = RefCell::new(HashMap::new());
    static GHOSTS: RefCell<HashMap<String, Vec<Ghost>>> = RefCell::new(HashMap::new());
    static PLACES: RefCell<HashMap<(String, TabId), RowPlace>> = RefCell::new(HashMap::new());
    static ORIGINS: RefCell<HashMap<(String, String), OriginMark>> = RefCell::new(HashMap::new());
    static PASSES: RefCell<HashMap<String, u64>> = RefCell::new(HashMap::new());
    static SECTION_EDGES: RefCell<HashMap<(String, String, SectionEdge), f32>> = RefCell::new(HashMap::new());
    static APPEARS: RefCell<HashMap<(String, TabId), Instant>> = RefCell::new(HashMap::new());
    static LIST_CHANGES: RefCell<HashMap<String, ListChange>> = RefCell::new(HashMap::new());
    static EMERGING: RefCell<HashMap<(String, TabId), Instant>> = RefCell::new(HashMap::new());
    static JUMPS: RefCell<HashMap<(String, TabId), Instant>> = RefCell::new(HashMap::new());
}

pub(crate) fn forget_window(window: &str) {
    SNAPS.with(|m| crate::window::forget::drop_window_pairs(&mut m.borrow_mut(), window));
    PLACES.with(|m| crate::window::forget::drop_window_pairs(&mut m.borrow_mut(), window));
    APPEARS.with(|m| crate::window::forget::drop_window_pairs(&mut m.borrow_mut(), window));
    EMERGING.with(|m| crate::window::forget::drop_window_pairs(&mut m.borrow_mut(), window));
    JUMPS.with(|m| crate::window::forget::drop_window_pairs(&mut m.borrow_mut(), window));
    ORIGINS.with(|m| crate::window::forget::drop_window_pairs(&mut m.borrow_mut(), window));
    GHOSTS.with(|m| crate::window::forget::drop_window_keys(&mut m.borrow_mut(), window));
    PASSES.with(|m| crate::window::forget::drop_window_keys(&mut m.borrow_mut(), window));
    LIST_CHANGES.with(|m| crate::window::forget::drop_window_keys(&mut m.borrow_mut(), window));
    SECTION_EDGES.with(|m| m.borrow_mut().retain(|(owner, _, _), _| owner != window));
}

#[cfg(test)]
pub(crate) fn kept_for(window: &str) -> Vec<(&'static str, usize)> {
    vec![
        (
            "list_motion::SNAPS",
            SNAPS.with(|m| crate::window::forget::count_window_pairs(&m.borrow(), window)),
        ),
        (
            "list_motion::PLACES",
            PLACES.with(|m| crate::window::forget::count_window_pairs(&m.borrow(), window)),
        ),
        (
            "list_motion::APPEARS",
            APPEARS.with(|m| crate::window::forget::count_window_pairs(&m.borrow(), window)),
        ),
        (
            "list_motion::EMERGING",
            EMERGING.with(|m| crate::window::forget::count_window_pairs(&m.borrow(), window)),
        ),
        (
            "list_motion::JUMPS",
            JUMPS.with(|m| crate::window::forget::count_window_pairs(&m.borrow(), window)),
        ),
        (
            "list_motion::ORIGINS",
            ORIGINS.with(|m| crate::window::forget::count_window_pairs(&m.borrow(), window)),
        ),
        (
            "list_motion::GHOSTS",
            GHOSTS.with(|m| crate::window::forget::count_window_keys(&m.borrow(), window)),
        ),
        (
            "list_motion::PASSES",
            PASSES.with(|m| crate::window::forget::count_window_keys(&m.borrow(), window)),
        ),
        (
            "list_motion::LIST_CHANGES",
            LIST_CHANGES.with(|m| crate::window::forget::count_window_keys(&m.borrow(), window)),
        ),
        (
            "list_motion::SECTION_EDGES",
            SECTION_EDGES.with(|m| {
                m.borrow()
                    .keys()
                    .filter(|(owner, _, _)| owner == window)
                    .count()
            }),
        ),
    ]
}

pub fn note_jumps(window: &str, jumped: &[TabId]) {
    let now = motion_clock::now();
    let reach = Duration::from_millis(SLIDE_MS + EMERGE_SLACK_MS);
    JUMPS.with(|j| {
        let mut j = j.borrow_mut();
        j.retain(|(w, _), at| w != window && motion_clock::since(*at) < reach);
        for id in jumped {
            j.insert((window.to_owned(), id.clone()), now);
        }
    });
}

fn jumping(key: &(String, TabId)) -> bool {
    let reach = Duration::from_millis(SLIDE_MS + EMERGE_SLACK_MS);
    JUMPS.with(|j| {
        j.borrow()
            .get(key)
            .is_some_and(|at| motion_clock::since(*at) < reach)
    })
}

pub struct Revealing {
    key: (String, TabId),
    child: AnyElement,
}

pub fn revealing(window: &str, tab: &TabId, child: AnyElement) -> Revealing {
    Revealing {
        key: (window.to_owned(), tab.clone()),
        child,
    }
}

pub const REVEAL_MASK_REACH: f32 = 10_000.0;

impl Element for Revealing {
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
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if !jumping(&self.key) {
            self.child.paint(window, cx);
            return;
        }
        let push = push_above(
            &self.key.0,
            f32::from(bounds.left()),
            f32::from(bounds.right()),
            f32::from(bounds.bottom()),
        );
        if push >= 0.0 {
            self.child.paint(window, cx);
            return;
        }
        window.request_animation_frame();
        let shown = f32::from(bounds.size.height) + push;
        if shown < 1.0 {
            return;
        }
        let reach = Pixels::from(REVEAL_MASK_REACH);
        let mask = Bounds::new(
            point(bounds.origin.x - reach, bounds.origin.y - reach),
            gpui::size(bounds.size.width + reach * 2.0, Pixels::from(shown) + reach),
        );
        window.with_content_mask(Some(gpui::ContentMask { bounds: mask }), |window| {
            crate::window::parts::paint_under_moving_clip(|| self.child.paint(window, cx))
        });
    }
}

pub fn pass_probe(window: &str) -> AnyElement {
    let window = window.to_owned();
    canvas(
        move |_, _, _| {
            PASSES.with(|passes| *passes.borrow_mut().entry(window.clone()).or_insert(0) += 1);
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_0()
    .into_any_element()
}

pub fn pass(window: &str) -> u64 {
    PASSES.with(|passes| passes.borrow().get(window).copied().unwrap_or(0))
}

pub fn origin_probe(window: &str, profile: &str) -> AnyElement {
    let key = (window.to_owned(), profile.to_owned());
    canvas(
        move |bounds, _, _| {
            let left = f32::from(bounds.origin.x);
            let top = f32::from(bounds.origin.y);
            ORIGINS.with(|o| {
                let mut o = o.borrow_mut();
                let entry = o.entry(key.clone()).or_insert((left, top, 0));
                *entry = (left, top, entry.2 + 1);
            });
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_0()
    .into_any_element()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SectionEdge {
    PinnedTail,
    ListTop,
}

pub fn section_edge_probe(window: &str, profile: &str, edge: SectionEdge) -> AnyElement {
    let key = (window.to_owned(), profile.to_owned(), edge);
    canvas(
        move |bounds, _, _| {
            let top = f32::from(bounds.origin.y);
            SECTION_EDGES.with(|e| e.borrow_mut().insert(key.clone(), top));
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_0()
    .into_any_element()
}

pub fn section_edge(window: &str, profile: &str, edge: SectionEdge) -> Option<f32> {
    SECTION_EDGES.with(|e| {
        e.borrow()
            .get(&(window.to_owned(), profile.to_owned(), edge))
            .copied()
    })
}

fn origin(window: &str, profile: &str) -> Option<(f32, u64)> {
    ORIGINS.with(|o| {
        o.borrow()
            .get(&(window.to_owned(), profile.to_owned()))
            .map(|&(_, top, frame)| (top, frame))
    })
}

pub fn origin_point(window: &str, profile: &str) -> Option<(f32, f32)> {
    ORIGINS.with(|o| {
        o.borrow()
            .get(&(window.to_owned(), profile.to_owned()))
            .map(|&(left, top, _)| (left, top))
    })
}

pub fn origin_key(profile: &str, group: Option<&str>) -> String {
    match group {
        Some(group) => format!("group:{group}"),
        None => profile.to_owned(),
    }
}

pub fn painted_last_frame(place_frame: u64, frame: u64) -> bool {
    place_frame != 0 && place_frame + 1 == frame
}

pub fn jumped_rows(before: &[TabId], after: &[TabId]) -> Vec<TabId> {
    let at: HashMap<&TabId, usize> = before.iter().enumerate().map(|(i, id)| (id, i)).collect();
    let kept: Vec<(&TabId, usize)> = after
        .iter()
        .filter_map(|id| at.get(id).map(|i| (id, *i)))
        .collect();
    let mut tails: Vec<usize> = Vec::new();
    let mut back: Vec<Option<usize>> = vec![None; kept.len()];
    for (k, (_, i)) in kept.iter().enumerate() {
        let slot = tails.partition_point(|t| kept[*t].1 < *i);
        back[k] = slot.checked_sub(1).map(|s| tails[s]);
        if slot == tails.len() {
            tails.push(k);
        } else {
            tails[slot] = k;
        }
    }
    let mut stays = vec![false; kept.len()];
    let mut walk = tails.last().copied();
    while let Some(k) = walk {
        stays[k] = true;
        walk = back[k];
    }
    let jumped: Vec<TabId> = kept
        .iter()
        .zip(stays)
        .filter(|(_, stay)| !stay)
        .map(|((id, _), _)| (*id).clone())
        .collect();
    if jumped.len() > MAX_APPEARING {
        return Vec::new();
    }
    jumped
}

pub fn opened_rows(before: &[TabId], after: &[TabId]) -> Vec<TabId> {
    if before.is_empty() {
        return Vec::new();
    }
    let had: std::collections::HashSet<&TabId> = before.iter().collect();
    let opened: Vec<TabId> = after
        .iter()
        .filter(|id| !had.contains(id))
        .cloned()
        .collect();
    let kept = after.iter().any(|id| had.contains(id));
    if !kept || opened.len() > MAX_APPEARING {
        return Vec::new();
    }
    opened
}

pub const LIST_CHANGE_REACH_MS: u64 = 150;

pub const LIST_CHANGE_REACH_PASSES: u64 = 2;

#[derive(Clone, Copy, Debug)]
struct ListChange {
    at: Instant,
    pass: u64,
}

pub fn note_list_change(window: &str) {
    if in_slide(window) {
        ardia_telemetry::counts::count("sidebar_tab_motion_interrupts");
    }
    let noted_in = pass(window);
    LIST_CHANGES.with(|c| {
        c.borrow_mut().insert(
            window.to_owned(),
            ListChange {
                at: motion_clock::now(),
                pass: noted_in,
            },
        )
    });
}

fn list_changed(window: &str) -> bool {
    let now_in = pass(window);
    LIST_CHANGES.with(|c| {
        c.borrow().get(window).is_some_and(|change| {
            motion_clock::since(change.at) < Duration::from_millis(LIST_CHANGE_REACH_MS)
                && now_in <= change.pass + LIST_CHANGE_REACH_PASSES
        })
    })
}

pub fn order_changed<T: PartialEq>(before: (&[TabId], &T), after: (&[TabId], &T)) -> bool {
    before.0 != after.0 || before.1 != after.1
}

pub fn note_opens(window: &str, opened: &[TabId], order: &[TabId]) {
    if opened.is_empty() {
        return;
    }
    ardia_telemetry::counts::add("sidebar_tab_open_motions", opened.len() as u64);
    let now = motion_clock::now();
    APPEARS.with(|a| {
        let mut a = a.borrow_mut();
        a.retain(|_, at| motion_clock::since(*at) < Duration::from_millis(APPEAR_MS));
        for id in opened {
            a.insert((window.to_owned(), id.clone()), now);
        }
    });
    let reach = Duration::from_millis(SLIDE_MS + EMERGE_SLACK_MS);
    EMERGING.with(|e| {
        let mut e = e.borrow_mut();
        e.retain(|_, at| motion_clock::since(*at) < reach);
        for id in emerging_rows(order, opened) {
            e.insert((window.to_owned(), id), now);
        }
    });
}

pub const EMERGE_SLACK_MS: u64 = 50;

pub fn tail_key() -> TabId {
    TabId::from(crate::sidebar::tab_row::NEW_TAB_ROW_KEY)
}

pub fn emerging_rows(order: &[TabId], opened: &[TabId]) -> Vec<TabId> {
    let fresh: std::collections::HashSet<&TabId> = opened.iter().collect();
    let mut out: Vec<TabId> = order
        .iter()
        .enumerate()
        .filter(|(_, id)| fresh.contains(id))
        .filter_map(|(ix, _)| match order.get(ix + 1) {
            None => Some(tail_key()),
            Some(next) if fresh.contains(next) => None,
            Some(next) => Some(next.clone()),
        })
        .collect();
    out.dedup();
    out
}

pub fn emerging(window: &str, tab: &TabId) -> bool {
    let started = EMERGING.with(|e| e.borrow().get(&(window.to_owned(), tab.clone())).copied());
    started.is_some_and(|at| {
        motion_clock::since(at) < Duration::from_millis(SLIDE_MS + EMERGE_SLACK_MS)
    })
}

pub fn appear_progress(elapsed: Duration) -> f32 {
    let t = elapsed.as_secs_f64() / Duration::from_millis(APPEAR_MS).as_secs_f64();
    CubicBezier::EASE_OUT.ease(t.clamp(0.0, 1.0)) as f32
}

pub fn appearing(window: &str, tab: &TabId) -> Option<f32> {
    APPEARS.with(|a| {
        let at = *a.borrow().get(&(window.to_owned(), tab.clone()))?;
        let elapsed = motion_clock::since(at);
        (elapsed < Duration::from_millis(APPEAR_MS)).then(|| appear_progress(elapsed))
    })
}

pub fn slide_from(current: f32, delta: f32) -> f32 {
    current + delta
}

pub fn slide_progress(elapsed: Duration) -> f32 {
    let t = elapsed.as_secs_f64() / Duration::from_millis(SLIDE_MS).as_secs_f64();
    CubicBezier::CORE_ANIMATION_DEFAULT.ease(t.clamp(0.0, 1.0)) as f32
}

fn fresh(window: &str, place: &RowPlace) -> bool {
    place.pass != 0 && place.pass == pass(window)
}

pub fn row_top(window: &str, tab: &TabId) -> Option<f32> {
    PLACES.with(|places| {
        let places = places.borrow();
        let place = places.get(&(window.to_owned(), tab.clone()))?;
        if !fresh(window, place) {
            return None;
        }
        Some(place.top)
    })
}

pub fn row_rect(window: &str, tab: &TabId) -> Option<(f32, f32, f32)> {
    let now_pass = pass(window);
    PLACES.with(|places| {
        let places = places.borrow();
        let place = places.get(&(window.to_owned(), tab.clone()))?;
        if place.pass == 0 || place.pass + 1 < now_pass {
            return None;
        }
        Some((
            place.top + offset_of(place).unwrap_or(0.0),
            place.left,
            place.width,
        ))
    })
}

pub fn row_origin_since(window: &str, tab: &TabId, pass: u64) -> Option<Point<f32>> {
    PLACES.with(|places| {
        let places = places.borrow();
        let place = places.get(&(window.to_owned(), tab.clone()))?;
        (fresh(window, place) && place.pass > pass).then(|| point(place.left, place.top))
    })
}

pub fn row_frames(window: &str) -> Vec<(TabId, f32, f32, f32)> {
    PLACES.with(|places| {
        places
            .borrow()
            .iter()
            .filter(|((w, _), p)| w == window && fresh(window, p))
            .map(|((_, id), p)| (id.clone(), p.top, p.left, p.width))
            .collect()
    })
}

pub fn push_above(window: &str, left: f32, right: f32, bottom: f32) -> f32 {
    PLACES.with(|places| {
        places
            .borrow()
            .iter()
            .filter(|((w, _), p)| {
                w == window
                    && fresh(window, p)
                    && p.left >= left - 0.5
                    && p.left < right
                    && p.top >= bottom - 0.5
            })
            .min_by(|a, b| a.1.top.total_cmp(&b.1.top))
            .and_then(|(_, p)| offset_of(p))
            .map_or(0.0, |offset| offset.min(0.0))
    })
}

fn offset_of(place: &RowPlace) -> Option<f32> {
    let since = place.since?;
    let elapsed = motion_clock::since(since);
    if elapsed >= Duration::from_millis(SLIDE_MS) {
        return None;
    }
    Some(place.slide_from * (1.0 - slide_progress(elapsed)))
}

fn in_slide(window: &str) -> bool {
    PLACES.with(|places| {
        places.borrow().iter().any(|((w, _), p)| {
            w == window
                && p.since
                    .is_some_and(|at| motion_clock::since(at) < Duration::from_millis(SLIDE_MS))
        })
    })
}

pub fn in_motion(window: &str) -> bool {
    let within = |since: Instant, ms: u64| motion_clock::since(since) < Duration::from_millis(ms);
    let sliding = PLACES.with(|places| {
        places
            .borrow()
            .iter()
            .any(|((w, _), p)| w == window && p.since.is_some_and(|at| within(at, SLIDE_MS)))
    });
    let appearing = APPEARS.with(|appears| {
        appears
            .borrow()
            .iter()
            .any(|((w, _), at)| w == window && within(*at, APPEAR_MS))
    });
    let fading = GHOSTS.with(|ghosts| {
        ghosts
            .borrow()
            .get(window)
            .is_some_and(|list| list.iter().any(|g| within(g.since, CLOSE_FADE_MS)))
    });
    sliding || appearing || fading
}

pub fn offset(window: &str, tab: &TabId) -> Option<f32> {
    PLACES.with(|places| {
        let places = places.borrow();
        let place = places.get(&(window.to_owned(), tab.clone()))?;
        let since = place.since?;
        let elapsed = motion_clock::since(since);
        if elapsed >= Duration::from_millis(SLIDE_MS) {
            return None;
        }
        Some(place.slide_from * (1.0 - slide_progress(elapsed)))
    })
}

fn observe(
    key: &(String, TabId),
    profile: &str,
    bounds: Bounds<Pixels>,
    animate: bool,
    still: bool,
) -> Option<f32> {
    let top = f32::from(bounds.origin.y);
    let left = f32::from(bounds.origin.x);
    let (base, frame) = origin(&key.0, profile).unwrap_or((0.0, 0));
    let rel = top - base;
    let busy = crate::sidebar::drag_motion::busy(&key.0);
    PLACES.with(|places| {
        let mut places = places.borrow_mut();
        let fresh_place = places
            .get(key)
            .is_some_and(|p| painted_last_frame(p.frame, frame));
        let place = places.entry(key.clone()).or_insert(RowPlace {
            rel,
            top,
            left,
            ..RowPlace::default()
        });
        let delta = place.rel - rel;
        let moved = delta.abs() > 0.5 && (place.left - left).abs() < 0.5 && fresh_place;
        let current = offset_of(place).unwrap_or(0.0);
        place.rel = rel;
        place.top = top;
        place.left = left;
        place.width = f32::from(bounds.size.width);
        place.pass = pass(&key.0);
        place.frame = frame;
        if busy || still {
            place.since = None;
        }
        if !busy && animate && moved && list_changed(&key.0) && !jumping(key) {
            if still {
                ardia_telemetry::counts::count("reduced_motion_still_rows");
            } else {
                place.slide_from = slide_from(current, delta);
                place.since = Some(motion_clock::now());
            }
        }
        offset_of(place)
    })
}

fn touch(key: &(String, TabId), profile: &str) {
    let frame = origin(&key.0, profile).map_or(0, |(_, frame)| frame);
    PLACES.with(|places| {
        if let Some(place) = places.borrow_mut().get_mut(key) {
            place.pass = pass(&key.0);
            place.frame = frame;
        }
    });
}

pub struct Sliding {
    key: (String, TabId),
    profile: String,
    animate: bool,
    child: AnyElement,
}

pub fn sliding(
    window: &str,
    tab: &TabId,
    profile: &str,
    animate: bool,
    child: AnyElement,
) -> Sliding {
    Sliding {
        key: (window.to_owned(), tab.clone()),
        profile: profile.to_owned(),
        animate,
        child,
    }
}

impl Element for Sliding {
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
        (self.child.request_layout(window, cx), ())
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
        let still = cx.reduce_motion();
        let shift = observe(&self.key, &self.profile, bounds, self.animate, still);
        crate::window::parts::on_reuse(|| {
            let key = self.key.clone();
            let profile = self.profile.clone();
            std::rc::Rc::new(move |_, _| touch(&key, &profile))
        });
        match shift {
            Some(dy) => {
                window.request_animation_frame();
                window.with_element_offset(point(Pixels::ZERO, Pixels::from(dy)), |window| {
                    self.child.prepaint(window, cx)
                });
            }
            None => {
                self.child.prepaint(window, cx);
            }
        }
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
        self.child.paint(window, cx);
    }
}

pub fn note_row(window: &str, tab: &TabId, snap: RowSnap) {
    SNAPS.with(|snaps| {
        snaps
            .borrow_mut()
            .insert((window.to_owned(), tab.clone()), snap)
    });
}

pub fn closed_rows(
    before: &[TabId],
    after: &[TabId],
    still_open: impl Fn(&TabId) -> bool,
) -> Vec<TabId> {
    let kept: std::collections::HashSet<&TabId> = after.iter().collect();
    before
        .iter()
        .filter(|id| !kept.contains(id) && !still_open(id))
        .cloned()
        .collect()
}

pub fn note_closes(window: &str, closed: &[TabId]) {
    if closed.is_empty() {
        return;
    }
    crate::sidebar::tab_badge_motion::forget_tabs(window, closed);
    if closed.len() > 1 {
        SNAPS.with(|snaps| {
            let mut snaps = snaps.borrow_mut();
            for tab in closed {
                snaps.remove(&(window.to_owned(), tab.clone()));
            }
        });
        PLACES.with(|places| {
            let mut places = places.borrow_mut();
            for tab in closed {
                places.remove(&(window.to_owned(), tab.clone()));
            }
        });
        GHOSTS.with(|ghosts| ghosts.borrow_mut().remove(window));
        ardia_telemetry::counts::count("sidebar_bulk_closes_without_ghosts");
        return;
    }
    let now = motion_clock::now();
    let found: Vec<Ghost> = closed
        .iter()
        .filter_map(|tab| {
            let key = (window.to_owned(), tab.clone());
            let snap = SNAPS.with(|snaps| snaps.borrow_mut().remove(&key))?;
            let place = PLACES.with(|places| {
                let mut places = places.borrow_mut();
                let place = places.get(&key).copied()?;
                let fresh = fresh(window, &place);
                places.remove(&key);
                fresh.then_some(place)
            })?;
            Some(Ghost {
                snap,
                top: place.top,
                left: place.left,
                width: place.width,
                since: now,
            })
        })
        .collect();
    if found.is_empty() {
        return;
    }
    ardia_telemetry::counts::add("sidebar_tab_close_motions", found.len() as u64);
    GHOSTS.with(|ghosts| {
        ghosts
            .borrow_mut()
            .entry(window.to_owned())
            .or_default()
            .extend(found)
    });
}

pub fn close_fade(elapsed: Duration) -> f32 {
    let t = elapsed.as_secs_f64() / Duration::from_millis(CLOSE_FADE_MS).as_secs_f64();
    1.0 - CubicBezier::EASE_OUT.ease(t.clamp(0.0, 1.0)) as f32
}

pub fn ghosts_under(window: &str, anchor: &TabId) -> Option<AnyElement> {
    let (top, left) = PLACES.with(|places| {
        places
            .borrow()
            .get(&(window.to_owned(), anchor.clone()))
            .map(|p| (p.top + offset_of(p).unwrap_or(0.0), p.left))
    })?;
    let live: Vec<Ghost> = GHOSTS.with(|ghosts| {
        let mut ghosts = ghosts.borrow_mut();
        let list = ghosts.entry(window.to_owned()).or_default();
        list.retain(|g| motion_clock::since(g.since) < Duration::from_millis(CLOSE_FADE_MS));
        list.clone()
    });
    if live.is_empty() {
        return None;
    }
    let row_height = sidebar::row_height();
    Some(
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_0()
            .child(crate::sidebar::tab_row::frame_pump())
            .children(live.into_iter().map(|ghost| {
                let snap = ghost.snap;
                let fade = close_fade(motion_clock::since(ghost.since));
                div()
                    .absolute()
                    .top(Pixels::from(ghost.top - top))
                    .left(Pixels::from(ghost.left - left))
                    .w(Pixels::from(ghost.width))
                    .h(px(row_height))
                    .opacity(fade)
                    .scale(0.96 + 0.04 * fade)
                    .rounded(px(sidebar::row_radius(row_height)))
                    .when(snap.hovered, |d| d.bg(snap.hover))
                    .pl(px(sidebar::ROW_CONTENT_LEFT + snap.indent))
                    .pr(px(sidebar::ROW_TRAILING))
                    .flex()
                    .items_center()
                    .gap(px(crate::sidebar::tab_row::TITLE_GAP))
                    .child(render_favicon(&snap.favicon, snap.icon_size, &snap.palette))
                    .child(fade_label(snap.title.clone(), snap.ink, snap.title_size))
                    .when(snap.hovered, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .size(px(22.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon(Icon::XMark, 13., snap.icon_ink)),
                        )
                    })
                    .into_any_element()
            }))
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {

    #[test]
    fn only_the_row_that_jumps_past_the_others_counts_as_jumped() {
        let ids = |v: &[&str]| v.iter().map(|s| TabId::from(*s)).collect::<Vec<_>>();
        assert_eq!(
            jumped_rows(
                &ids(&["a", "b", "c", "d", "e"]),
                &ids(&["d", "a", "b", "c", "e"])
            ),
            ids(&["d"])
        );
        assert!(jumped_rows(&ids(&["a", "b", "c"]), &ids(&["a", "b", "c"])).is_empty());
        assert_eq!(
            jumped_rows(&ids(&["a", "b", "c"]), &ids(&["a", "c"])),
            Vec::<TabId>::new()
        );
    }

    use super::*;

    #[test]
    fn only_rows_painted_in_the_frame_before_slide() {
        assert!(painted_last_frame(4, 5));
        assert!(!painted_last_frame(3, 5));
        assert!(!painted_last_frame(0, 1));
    }

    #[test]
    fn only_a_reorder_or_regroup_counts_as_a_list_change() {
        let id = |s: &str| TabId::from(s);
        let a = vec![id("a"), id("b")];
        let b = vec![id("b"), id("a")];
        assert!(!order_changed((&a, &1), (&a, &1)));
        assert!(order_changed((&a, &1), (&b, &1)));
        assert!(order_changed((&a, &1), (&a, &2)));
        assert!(!list_changed("nobody"));
        note_list_change("w");
        assert!(list_changed("w"));
    }

    #[test]
    fn a_slide_restarts_from_where_the_row_is_drawn() {
        assert_eq!(slide_from(0.0, 74.0), 74.0);
        assert_eq!(slide_from(-12.0, 37.0), 25.0);
    }

    #[test]
    fn new_rows_fade_in_only_for_a_few_fresh_tabs() {
        let id = |s: &str| TabId::from(s);
        assert!(opened_rows(&[], &[id("a")]).is_empty());
        assert_eq!(opened_rows(&[id("a")], &[id("a"), id("b")]), vec![id("b")]);
        assert!(opened_rows(&[id("a")], &[id("x"), id("y")]).is_empty());
        let many: Vec<TabId> = (0..6)
            .map(|i| id(&format!("n{i}")))
            .chain([id("a")])
            .collect();
        assert!(opened_rows(&[id("a")], &many).is_empty());
        assert_eq!(appear_progress(Duration::ZERO), 0.0);
        assert!((appear_progress(Duration::from_millis(APPEAR_MS)) - 1.0).abs() < 1e-4);
    }

    #[test]
    fn rows_placed_in_one_slow_paint_pass_all_stay_in_the_snapshot() {
        let window = "slow-pass";
        let bounds = |y: f32| Bounds::new(point(px(0.), px(y)), gpui::size(px(200.), px(30.)));
        PASSES.with(|passes| passes.borrow_mut().insert(window.to_owned(), 7));
        observe(
            &(window.to_owned(), TabId::from("first")),
            "p",
            bounds(0.),
            false,
            false,
        );
        std::thread::sleep(Duration::from_millis(80));
        observe(
            &(window.to_owned(), TabId::from("last")),
            "p",
            bounds(30.),
            false,
            false,
        );
        let mut rows: Vec<TabId> = row_frames(window).into_iter().map(|r| r.0).collect();
        rows.sort();
        assert_eq!(rows, vec![TabId::from("first"), TabId::from("last")]);
        PASSES.with(|passes| passes.borrow_mut().insert(window.to_owned(), 8));
        observe(
            &(window.to_owned(), TabId::from("last")),
            "p",
            bounds(30.),
            false,
            false,
        );
        let rows: Vec<TabId> = row_frames(window).into_iter().map(|r| r.0).collect();
        assert_eq!(
            rows,
            vec![TabId::from("last")],
            "a row left unpainted drops out"
        );
        assert_eq!(row_top(window, &TabId::from("first")), None);
    }

    #[test]
    fn opened_rows_and_a_list_change_landing_mid_slide_are_counted() {
        let sharing = crate::tests::sharing::on("list-motion-counts");
        let window = "list-motion-counts";
        let id = |s: &str| TabId::from(s);
        note_opens(window, &[id("a"), id("b")], &[id("a"), id("b"), id("c")]);
        note_opens(window, &[], &[id("a"), id("b"), id("c")]);
        note_list_change(window);
        PLACES.with(|places| {
            places.borrow_mut().insert(
                (window.to_owned(), id("c")),
                RowPlace {
                    since: Some(motion_clock::now()),
                    ..RowPlace::default()
                },
            )
        });
        note_list_change(window);
        PLACES.with(|places| places.borrow_mut().retain(|(w, _), _| w != window));
        note_list_change(window);
        let counts = ardia_telemetry::counts::take(sharing.on.as_ref());
        let field = |name: &str| {
            counts
                .get(name)
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0)
        };
        assert_eq!(field("sidebar_tab_open_motions"), 2, "{counts:?}");
        assert_eq!(field("sidebar_tab_motion_interrupts"), 1, "{counts:?}");
    }

    #[test]
    fn the_slide_eases_to_rest_in_140_ms() {
        assert_eq!(slide_progress(Duration::ZERO), 0.0);
        assert!((slide_progress(Duration::from_millis(140)) - 1.0).abs() < 1e-4);
        assert!(slide_progress(Duration::from_millis(70)) > 0.5);
    }
}
