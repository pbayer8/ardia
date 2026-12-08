use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use crate::scale::px;
use ardia_state::settings::{TabSwitcherOrder, TabSwitcherView};
use ardia_state::shortcuts::Modifiers;
use ardia_state::tabs::Tab;
use ardia_state::windows::BrowserWindow;
use ardia_state::{Action, BrowserState, Millis, TabId};
use gpui::{
    AnyElement, App, Bounds, Element, ElementId, FontWeight, GlobalElementId, Hsla,
    InspectorElementId, IntoElement, LayoutId, MouseButton, MouseMoveEvent, ParentElement, Pixels,
    ScrollEvent, SharedString, Styled, Window, div, prelude::*, rgba,
};

use crate::msg::{Emit, Msg};
use crate::primitives::icons::{Icon, icon};
use crate::window::chrome::Chrome;

pub const COMMIT_ID: &str = "tabSwitcherCommit";
pub const CLOSE_ROW_ID: &str = "tabSwitcherCloseRow";
pub const KEY_ID: &str = "tabSwitcherKey";
pub const MOUNT_AFTER: Duration = Duration::from_millis(70);
pub const SHOW_AFTER: Duration = Duration::from_millis(140);
pub const CARD: f32 = 168.0;
pub const SHOT_ASPECT: f32 = 1.6;
pub const GAP: f32 = 4.0;
pub const PAD: f32 = 8.0;
pub const LABEL: f32 = 30.0;
pub const LABEL_GAP: f32 = 6.0;
pub const LABEL_INSET: f32 = 2.0;
pub const CARD_INSET: f32 = 4.0;
pub const WINDOW_MARGIN: f32 = 80.0;
pub const MAX_CARDS: usize = 7;
pub const PANEL_RADIUS: f32 = 18.0;
pub const CARD_RADIUS: f32 = 12.0;
pub const PREVIEW_RADIUS: f32 = 8.0;
pub const RING_FOCUSED: f32 = 2.0;
pub const RING_REST: f32 = 1.0;
pub const ICON_PREVIEW: f32 = 30.0;
pub const ICON_LABEL: f32 = 13.0;
pub const ICON_GLOBE: f32 = 12.0;
pub const PANE_GAP: f32 = 2.0;
pub const PANE_RADIUS: f32 = 4.0;
pub const PANE_LABEL_GAP: f32 = 10.0;
pub fn title_size() -> f32 {
    crate::primitives::tokens::type_size::small()
}
pub const LIST_WIDTH: f32 = 380.0;
pub const LIST_ROW: f32 = 40.0;
pub const LIST_MAX_ROWS: usize = 8;
pub const LIST_ICON: f32 = 16.0;
pub const LIST_GAP: f32 = 10.0;
pub const LIST_INSET: f32 = 10.0;
pub const LIST_LINE_GAP: f32 = 1.0;
pub const STALE_AFTER_MS: Millis = 12 * 60 * 60 * 1000;
pub const PICTURE_LOOK_AHEAD: usize = 2;
pub const MAX_ASKED_CARDS: usize = MAX_CARDS + 1 + 2 * PICTURE_LOOK_AHEAD;

pub fn keys_held(binding: Modifiers, control: bool, command: bool, option: bool) -> bool {
    (binding.control && control) || (binding.command && command) || (binding.option && option)
}

pub fn keys_held_in(
    platform: ardia_state::shortcuts::Platform,
    binding: Modifiers,
    pressed: &gpui::Modifiers,
) -> bool {
    let pressed = crate::keybindings::pressed_modifiers_on(platform, pressed);
    keys_held(binding, pressed.control, pressed.command, pressed.option)
}

pub fn shot_height() -> f32 {
    (CARD / SHOT_ASPECT).round()
}

pub fn row_height() -> f32 {
    shot_height() + LABEL + 2.0 * CARD_INSET
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PanelSize {
    pub count: usize,
    pub viewport: f32,
    pub width: f32,
    pub height: f32,
}

pub fn panel_size(list: bool, items: usize, window_width: f32, window_height: f32) -> PanelSize {
    let fits = if list {
        ((window_height - WINDOW_MARGIN - 2.0 * PAD) / LIST_ROW)
            .floor()
            .max(1.0) as usize
    } else {
        ((window_width - WINDOW_MARGIN - 2.0 * PAD + GAP) / (CARD + GAP))
            .floor()
            .max(1.0) as usize
    };
    let count = fits
        .min(if list { LIST_MAX_ROWS } else { MAX_CARDS })
        .min(items)
        .max(1);
    let viewport = if list {
        count as f32 * LIST_ROW
    } else {
        count as f32 * CARD + (count as f32 - 1.0) * GAP
    };
    let width = if list {
        LIST_WIDTH.min(window_width - WINDOW_MARGIN)
    } else {
        2.0 * PAD + viewport
    };
    let height = 2.0 * PAD + if list { viewport } else { row_height() };
    PanelSize {
        count,
        viewport,
        width,
        height,
    }
}

pub fn revealed_offset(index: usize, offset: f32, viewport: f32, size: f32, stride: f32) -> f32 {
    let left = index as f32 * stride;
    let right = left + size;
    if left < offset {
        left
    } else if right > offset + viewport {
        right - viewport
    } else {
        offset
    }
}

pub fn is_light(color: [f32; 3]) -> bool {
    ardia_theme::RgbaColor::new(color[0], color[1], color[2], 1.0).is_light()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SwitcherColors {
    pub fill: u32,
    pub focus_fill: u32,
    pub rest_ring: u32,
    pub blank_fill: u32,
    pub on_panel: u32,
    pub on_page: u32,
    pub on_dark: u32,
    pub title: u32,
}

pub fn switcher_colors(dark: bool) -> SwitcherColors {
    if dark {
        SwitcherColors {
            fill: 0x1C1C1EF2,
            focus_fill: 0xFFFFFF24,
            rest_ring: 0xFFFFFF1F,
            blank_fill: 0x3A3A3CFF,
            on_panel: 0xFFFFFFB3,
            on_page: 0x000000A6,
            on_dark: 0xFFFFFFB3,
            title: 0xFFFFFFFF,
        }
    } else {
        SwitcherColors {
            fill: 0xF2F2F7F2,
            focus_fill: 0x0000002E,
            rest_ring: 0x0000001A,
            blank_fill: 0xD1D1D6FF,
            on_panel: 0x000000A6,
            on_page: 0x000000A6,
            on_dark: 0xFFFFFFB3,
            title: 0x000000D9,
        }
    }
}

fn switchable(state: &BrowserState, window: &BrowserWindow, tab: &Tab) -> bool {
    tab.window_id == window.id
        && tab.profile_id == window.profile_id
        && !tab.page.is_asleep()
        && !ardia_state::pin_share::is_unloaded_pin(state, &tab.id)
        && super::model::has_sidebar_row(state, tab)
}

fn append<'a>(
    root: &'a Tab,
    available: &HashMap<&TabId, &'a Tab>,
    children: &HashMap<TabId, Vec<&'a Tab>>,
    ordered: &mut Vec<&'a Tab>,
    seen: &mut HashSet<TabId>,
) {
    let mut stack = vec![root];
    while let Some(t) = stack.pop() {
        let Some(own) = available.get(&t.id).copied() else {
            continue;
        };
        if !seen.insert(own.id.clone()) {
            continue;
        }
        ordered.push(own);
        if let Some(next) = children.get(&own.id) {
            for child in next.iter().rev() {
                stack.push(child);
            }
        }
    }
}

pub fn recent_tab_ids(state: &BrowserState, window: &str, now: Millis) -> Vec<TabId> {
    let Some(owner) = state.window(window) else {
        return Vec::new();
    };
    let current = state.active_tab(window).map(|t| t.id.clone());
    let open: Vec<&Tab> = state
        .view_tabs(window, None)
        .into_iter()
        .map(|t| t.as_ref())
        .filter(|t| switchable(state, owner, t))
        .collect();
    let place: HashMap<&TabId, usize> = open
        .iter()
        .copied()
        .enumerate()
        .map(|(i, t)| (&t.id, i))
        .collect();
    let newer = |a: &&Tab, b: &&Tab| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| place[&b.id].cmp(&place[&a.id]))
    };
    let available: HashMap<&TabId, &Tab> = open.iter().copied().map(|t| (&t.id, t)).collect();
    let mut children: HashMap<TabId, Vec<&Tab>> = HashMap::new();
    let mut loose: Vec<&Tab> = Vec::new();
    for t in &open {
        if Some(&t.id) == current.as_ref() || !t.unseen {
            continue;
        }
        let parent = [t.opener_id.as_ref(), t.link_opener_id.as_ref()]
            .into_iter()
            .flatten()
            .filter(|o| **o != t.id)
            .find_map(|o| available.get(o));
        match parent {
            Some(parent) => children.entry(parent.id.clone()).or_default().push(t),
            None => loose.push(t),
        }
    }
    for list in children.values_mut() {
        list.sort_by(newer);
    }
    loose.sort_by(newer);
    let mut recent: Vec<&Tab> = open
        .iter()
        .copied()
        .filter(|t| Some(&t.id) != current.as_ref() && !t.unseen)
        .collect();
    recent.sort_by(|a, b| {
        b.last_active_at
            .cmp(&a.last_active_at)
            .then_with(|| newer(a, b))
    });
    let mut ordered: Vec<&Tab> = Vec::new();
    let mut seen: HashSet<TabId> = HashSet::new();
    if let Some(active) = current.as_ref().and_then(|c| available.get(c)) {
        append(active, &available, &children, &mut ordered, &mut seen);
    }
    for t in &recent {
        append(t, &available, &children, &mut ordered, &mut seen);
    }
    for t in &loose {
        append(t, &available, &children, &mut ordered, &mut seen);
    }
    let mut all = open.clone();
    all.sort_by(newer);
    for t in all {
        append(t, &available, &children, &mut ordered, &mut seen);
    }
    let ids: Vec<TabId> = ordered.iter().map(|t| t.id.clone()).collect();
    one_entry_per_split(state, owner, ids, current.as_ref())
        .into_iter()
        .enumerate()
        .filter(|(i, id)| {
            *i < 2
                || available
                    .get(id)
                    .is_some_and(|t| now - t.last_active_at < STALE_AFTER_MS)
        })
        .map(|(_, id)| id)
        .collect()
}

fn one_entry_per_split(
    state: &BrowserState,
    owner: &BrowserWindow,
    ids: Vec<TabId>,
    focused: Option<&TabId>,
) -> Vec<TabId> {
    if state.splits.is_empty() {
        return ids;
    }
    let mut splits_seen = HashSet::new();
    let mut entries = Vec::with_capacity(ids.len());
    for id in &ids {
        let Some(split) = state.split_of(id.as_str()) else {
            entries.push(id.clone());
            continue;
        };
        if !splits_seen.insert(split.id.clone()) {
            continue;
        }
        entries.push(
            split_entry(state, owner, &split.tab_ids(), focused).unwrap_or_else(|| id.clone()),
        );
    }
    entries
}

fn split_entry(
    state: &BrowserState,
    owner: &BrowserWindow,
    panes: &[TabId],
    focused: Option<&TabId>,
) -> Option<TabId> {
    let candidates: Vec<&Tab> = panes
        .iter()
        .filter_map(|pane| state.tab(pane.as_str()))
        .map(|tab| tab.as_ref())
        .filter(|tab| switchable(state, owner, tab))
        .collect();
    focused
        .filter(|f| candidates.iter().any(|tab| tab.id == **f))
        .cloned()
        .or_else(|| {
            candidates
                .iter()
                .max_by_key(|tab| {
                    (
                        !tab.unseen,
                        tab.last_active_at,
                        tab.created_at,
                        owner.tab_ids.iter().position(|id| *id == tab.id),
                    )
                })
                .map(|tab| tab.id.clone())
        })
}

fn surviving_split_entry(
    state: &BrowserState,
    owner: &BrowserWindow,
    entry: &SplitEntry,
    shown: &HashSet<&TabId>,
) -> Option<TabId> {
    let live: Vec<TabId> = match state.splits.get(&entry.split) {
        Some(split) => split.tab_ids(),
        None => entry
            .panes
            .iter()
            .filter(|pane| state.split_of(pane.as_str()).is_none())
            .cloned()
            .collect(),
    };
    let free: Vec<TabId> = live
        .into_iter()
        .filter(|pane| !shown.contains(pane))
        .collect();
    split_entry(state, owner, &free, None)
}

pub fn entry_panes(state: &BrowserState, window: &str, entry: &TabId) -> Vec<TabId> {
    let lone = || vec![entry.clone()];
    let Some(owner) = state.window(window) else {
        return lone();
    };
    let Some(split) = state.split_of(entry.as_str()) else {
        return lone();
    };
    let panes: Vec<TabId> = split
        .tab_ids()
        .into_iter()
        .filter(|pane| {
            state
                .tab(pane.as_str())
                .is_some_and(|tab| tab.window_id == owner.id && tab.profile_id == owner.profile_id)
        })
        .collect();
    if panes.len() > 1 && panes.contains(entry) {
        panes
    } else {
        lone()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SplitEntry {
    pub split: ardia_state::SplitId,
    pub panes: Vec<TabId>,
}

fn split_entries_of(state: &BrowserState, ids: &[TabId]) -> HashMap<TabId, SplitEntry> {
    ids.iter()
        .filter_map(|id| {
            state.split_of(id.as_str()).map(|split| {
                (
                    id.clone(),
                    SplitEntry {
                        split: split.id.clone(),
                        panes: split.tab_ids(),
                    },
                )
            })
        })
        .collect()
}

pub fn session_tab_ids(
    state: &BrowserState,
    window: &str,
    session_start: Millis,
    now: Millis,
) -> Vec<TabId> {
    let active = state.active_tab(window).map(|t| t.id.clone());
    let recent = recent_tab_ids_unfiltered(state, window);
    let started = |id: &TabId| {
        state
            .tab(id.as_str())
            .is_some_and(|t| t.last_active_at >= session_start || t.created_at >= session_start)
    };
    let from_session: Vec<TabId> = recent
        .iter()
        .filter(|id| Some(*id) == active.as_ref() || started(id))
        .cloned()
        .collect();
    if from_session.len() >= 2 {
        return from_session;
    }
    recent
        .into_iter()
        .enumerate()
        .filter(|(i, id)| {
            *i < 2
                || state
                    .tab(id.as_str())
                    .is_some_and(|t| now - t.last_active_at < STALE_AFTER_MS)
        })
        .map(|(_, id)| id)
        .collect()
}

fn recent_tab_ids_unfiltered(state: &BrowserState, window: &str) -> Vec<TabId> {
    recent_tab_ids(state, window, Millis::MIN / 4)
}

pub fn in_order_tab_ids(state: &BrowserState, window: &str) -> Vec<TabId> {
    let Some(owner) = state.window(window) else {
        return Vec::new();
    };
    let active = state.active_tab(window).map(|t| t.id.clone());
    let sections = crate::sidebar::model::shared_sections(state, window);
    let mut innermost: HashMap<&str, (usize, &ardia_state::groups::TabGroup)> = HashMap::new();
    for group in state.groups.values() {
        let depth = ardia_state::groups::ancestors(&state.groups, group.id.as_str()).len();
        for tab in &group.tab_ids {
            let deeper = innermost
                .get(tab.as_str())
                .is_none_or(|(best, _)| depth > *best);
            if deeper {
                innermost.insert(tab.as_str(), (depth, group.as_ref()));
            }
        }
    }
    let mut stops: Vec<TabId> = Vec::new();
    let mut stops_seen: HashSet<TabId> = HashSet::new();
    let mut groups_seen: HashSet<ardia_state::GroupId> = HashSet::new();
    for id in sections.ordered_tabs() {
        let Some(tab) = state.tab(id.as_str()) else {
            continue;
        };
        if !switchable(state, owner, tab) {
            continue;
        }
        if stops_seen.contains(&id) {
            continue;
        }
        let group = innermost
            .get(id.as_str())
            .map(|(_, g)| *g)
            .filter(|g| g.collapsed);
        let Some(group) = group else {
            stops_seen.insert(id.clone());
            stops.push(id);
            continue;
        };
        if !groups_seen.insert(group.id.clone()) {
            continue;
        }
        let members: Vec<&Tab> = group
            .tab_ids
            .iter()
            .filter_map(|t| state.tab(t.as_str()).map(|t| t.as_ref()))
            .filter(|t| switchable(state, owner, t))
            .collect();
        let stop = if active
            .as_ref()
            .is_some_and(|a| members.iter().any(|m| m.id == *a))
        {
            active.clone()
        } else {
            members
                .iter()
                .max_by_key(|t| t.last_active_at)
                .map(|t| t.id.clone())
        };
        if let Some(stop) = stop
            && stops_seen.insert(stop.clone())
        {
            stops.push(stop);
        }
    }
    one_entry_per_split(state, owner, stops, active.as_ref())
}

pub fn step_from(ids: &[TabId], from: Option<&TabId>, delta: i32) -> usize {
    let at = from.and_then(|f| ids.iter().position(|id| id == f));
    crate::primitives::list::wrapped_step(at, ids.len(), delta).unwrap_or(0)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Switcher {
    pub ids: Vec<TabId>,
    pub index: usize,
    pub view: TabSwitcherView,
    pub opened: Instant,
    pub offset: f32,
    pub drawn: bool,
    pub revealed: Option<(usize, f32)>,
    pub wheeled: bool,
    pub pictured: Option<HashSet<TabId>>,
    pub asked_at_show: HashSet<TabId>,
    pub late: HashSet<TabId>,
    pub split_entries: HashMap<TabId, SplitEntry>,
}

pub fn shown_field(view: TabSwitcherView) -> Option<&'static str> {
    match view {
        TabSwitcherView::Thumbnails => Some("tab_switcher_shown_thumbnails"),
        TabSwitcherView::CompactList => Some("tab_switcher_shown_compact_list"),
        TabSwitcherView::None => None,
    }
}

impl Switcher {
    pub fn visible(&self, now: Instant) -> bool {
        self.view != TabSwitcherView::None
            && now.saturating_duration_since(self.opened) >= SHOW_AFTER
    }

    pub fn chosen(&self) -> Option<&TabId> {
        self.ids.get(self.index)
    }

    pub fn content(&self) -> f32 {
        let n = self.ids.len() as f32;
        if self.view == TabSwitcherView::CompactList {
            n * LIST_ROW
        } else {
            n * CARD + (n - 1.0).max(0.0) * GAP
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SwitcherSlice {
    pub range: std::ops::Range<usize>,
    pub leading: f32,
    pub trailing: f32,
}

pub fn visible_slice(
    count: usize,
    offset: f32,
    viewport: f32,
    stride: f32,
    gap: f32,
) -> SwitcherSlice {
    let range = pictured_range(count, offset, viewport, stride);
    let leading = if range.start > 0 {
        (range.start as f32 * stride - gap).max(0.0)
    } else {
        0.0
    };
    let trailing = if range.end < count {
        ((count - range.end) as f32 * stride - gap).max(0.0)
    } else {
        0.0
    };
    SwitcherSlice {
        range,
        leading,
        trailing,
    }
}

pub fn pictured_range(
    count: usize,
    offset: f32,
    viewport: f32,
    stride: f32,
) -> std::ops::Range<usize> {
    if count == 0 || stride <= 0.0 {
        return 0..0;
    }
    let offset = if offset.is_finite() {
        offset.max(0.0)
    } else {
        0.0
    };
    let first = ((offset / stride).floor() as usize).min(count);
    let end = (((offset + viewport.max(0.0)) / stride).ceil() as usize).max(first + 1);
    first.saturating_sub(PICTURE_LOOK_AHEAD)..(end + PICTURE_LOOK_AHEAD).min(count)
}

fn pictures_for(c: &Chrome, ids: &[TabId]) -> HashMap<TabId, std::sync::Arc<gpui::RenderImage>> {
    ids.iter()
        .filter_map(|id| c.host.tab_picture(id).map(|picture| (id.clone(), picture)))
        .collect()
}

fn retired_picture_sweep(c: &Chrome) -> Option<AnyElement> {
    if !c.host.has_retired_tab_pictures() {
        return None;
    }
    let host = std::sync::Arc::clone(c.host);
    Some(
        gpui::canvas(
            move |_, window, cx| {
                for image in host.take_retired_tab_pictures() {
                    cx.drop_image(image, Some(window));
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_0()
        .into_any_element(),
    )
}

pub fn scrolled_offset(offset: f32, delta: f32, content: f32, viewport: f32) -> f32 {
    (offset + delta).clamp(0.0, (content - viewport).max(0.0))
}

struct SwitcherKeys {
    _intercept: gpui::Subscription,
}

impl gpui::Global for SwitcherKeys {}

fn listen_for_keys(cx: &mut App) {
    if cx.has_global::<SwitcherKeys>() {
        return;
    }
    let intercept = cx.intercept_keystrokes(|event, window, cx| {
        let target = KEY_TARGETS.with(|targets| {
            targets
                .borrow()
                .get(&window.window_handle().window_id())
                .cloned()
        });
        let Some((key, emit)) = target.filter(|(key, _)| is_open(key)) else {
            return;
        };
        let keystroke = &event.keystroke;
        match keystroke.key.as_str() {
            "escape" => {
                cx.stop_propagation();
                cancel(&key);
                window.refresh();
            }
            "enter" => {
                cx.stop_propagation();
                emit.send(Msg::command(COMMIT_ID), window, cx);
            }
            "right" | "left" => {
                cx.stop_propagation();
                move_focus(&key, if keystroke.key == "right" { 1 } else { -1 });
                window.refresh();
            }
            "w" if keystroke.modifiers.control || keystroke.modifiers.platform => {
                cx.stop_propagation();
                if take_close_press(&key) {
                    emit.send(Msg::command(CLOSE_ROW_ID), window, cx);
                }
            }
            _ => {}
        }
    });
    cx.set_global(SwitcherKeys {
        _intercept: intercept,
    });
}

pub fn take_close_press(window: &str) -> bool {
    CLOSE_KEY_DOWN.with(|down| down.borrow_mut().insert(window.to_owned()))
}

pub fn close_key_up(window: &str) {
    CLOSE_KEY_DOWN.with(|down| down.borrow_mut().remove(window));
}

pub fn row_to_close(window: &str) -> Option<TabId> {
    SWITCHERS.with(|s| {
        let s = s.borrow();
        let open = s.get(window)?;
        if !open.drawn {
            return None;
        }
        open.chosen().cloned()
    })
}

pub fn note_row_closed(state: &BrowserState, window: &str, tab: &TabId) {
    sync_tabs(state, window);
    let still_listed = SWITCHERS.with(|s| {
        s.borrow()
            .get(window)
            .is_some_and(|open| open.ids.contains(tab))
    });
    if still_listed {
        CLOSING_ROWS.with(|rows| {
            rows.borrow_mut()
                .entry(window.to_owned())
                .or_default()
                .insert(tab.clone());
        });
    } else {
        ardia_telemetry::counts::count("tab_switcher_row_closes");
    }
}

pub fn note_closed_after_asking(state: &BrowserState, window: &str) {
    CLOSING_ROWS.with(|rows| {
        let mut rows = rows.borrow_mut();
        let Some(waiting) = rows.get_mut(window) else {
            return;
        };
        let before = waiting.len();
        waiting.retain(|tab| state.tab(tab.as_str()).is_some_and(|t| !t.page.is_asleep()));
        for _ in waiting.len()..before {
            ardia_telemetry::counts::count("tab_switcher_row_closes");
        }
        if waiting.is_empty() {
            rows.remove(window);
        }
    });
}

pub fn late_pictures(
    at_show: &HashSet<TabId>,
    asked_at_show: &HashSet<TabId>,
    already_late: &HashSet<TabId>,
    pictured: &HashSet<TabId>,
) -> Vec<TabId> {
    pictured
        .iter()
        .filter(|id| {
            asked_at_show.contains(*id) && !at_show.contains(*id) && !already_late.contains(*id)
        })
        .cloned()
        .collect()
}

pub fn note_late_pictures(window: &str, asked: &[TabId], pictured: impl Iterator<Item = TabId>) {
    SWITCHERS.with(|s| {
        let mut s = s.borrow_mut();
        let Some(open) = s.get_mut(window) else {
            return;
        };
        let pictured: HashSet<TabId> = pictured.collect();
        let Some(at_show) = open.pictured.as_ref() else {
            open.pictured = Some(pictured);
            open.asked_at_show = asked.iter().cloned().collect();
            return;
        };
        for id in late_pictures(at_show, &open.asked_at_show, &open.late, &pictured) {
            ardia_telemetry::counts::count("tab_switcher_pictures_late");
            open.late.insert(id);
        }
    });
}

pub const PICTURE_SETTLE: Duration = Duration::from_millis(1500);

type Watched = (Option<(TabId, String, bool)>, u64);

thread_local! {
    static PICTURE_WATCH: RefCell<HashMap<String, Watched>> = RefCell::new(HashMap::new());
    static CLOSE_KEY_DOWN: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
    static CLOSING_ROWS: RefCell<HashMap<String, HashSet<TabId>>> = RefCell::new(HashMap::new());
    static KEY_TARGETS: RefCell<HashMap<gpui::WindowId, (String, Emit)>> = RefCell::new(HashMap::new());
    static SWITCHERS: RefCell<HashMap<String, Switcher>> = RefCell::new(HashMap::new());
    static SESSION_START: Millis = ardia_state::store::now_ms();
}

#[cfg(test)]
pub(crate) fn peek(window: &str) -> Option<Switcher> {
    SWITCHERS.with(|s| s.borrow().get(window).cloned())
}

pub fn is_open(window: &str) -> bool {
    SWITCHERS.with(|s| s.borrow().contains_key(window))
}

fn panel_drawn(window: &str) -> bool {
    SWITCHERS.with(|s| s.borrow().get(window).is_some_and(|open| open.drawn))
}

pub fn press_catcher(window: &str) -> AnyElement {
    let key = window.to_owned();
    gpui::canvas(
        |_, _, _| {},
        move |_, _, window: &mut Window, _: &mut App| {
            window.on_mouse_event(move |_: &gpui::MouseDownEvent, phase, window, _| {
                if phase == gpui::DispatchPhase::Capture && is_open(&key) && !panel_drawn(&key) {
                    cancel(&key);
                    ardia_telemetry::counts::count("tab_switcher_dismissed_by_click");
                    window.refresh();
                }
            });
        },
    )
    .absolute()
    .size_0()
    .into_any_element()
}

pub enum Step {
    Activate(TabId),
    Opened,
    Moved,
    Nothing,
}

pub fn move_focus(window: &str, delta: i32) -> bool {
    SWITCHERS.with(|s| {
        let mut s = s.borrow_mut();
        let Some(open) = s.get_mut(window) else {
            return false;
        };
        let n = open.ids.len().max(1) as i64;
        open.index = (open.index as i64 + i64::from(delta)).rem_euclid(n) as usize;
        true
    })
}

pub fn step(state: &BrowserState, window: &str, backward: bool, now: Instant) -> Step {
    let delta = if backward { -1 } else { 1 };
    if move_focus(window, delta) {
        return Step::Moved;
    }
    let order = state.settings.tab_switcher_order;
    let view = state.settings.tab_switcher_view;
    ardia_telemetry::counts::count(if order == TabSwitcherOrder::Recent {
        "tab_switcher_uses_recent"
    } else {
        "tab_switcher_uses_in_order"
    });
    ardia_telemetry::counts::count(match view {
        TabSwitcherView::Thumbnails => "tab_switcher_uses_thumbnails",
        TabSwitcherView::CompactList => "tab_switcher_uses_compact_list",
        TabSwitcherView::None => "tab_switcher_uses_no_view",
    });
    let active = state.active_tab(window).map(|t| t.id.clone());
    if order == TabSwitcherOrder::InOrder && view == TabSwitcherView::None {
        let ids = in_order_tab_ids(state, window);
        let next = ids.get(step_from(&ids, active.as_ref(), delta)).cloned();
        return match next.filter(|n| Some(n) != active.as_ref()) {
            Some(next) => Step::Activate(next),
            None => Step::Nothing,
        };
    }
    let wall = ardia_state::store::now_ms();
    let ids = if order == TabSwitcherOrder::Recent {
        session_tab_ids(state, window, SESSION_START.with(|s| *s), wall)
    } else {
        in_order_tab_ids(state, window)
    };
    if ids.len() == 1
        && order == TabSwitcherOrder::Recent
        && view != TabSwitcherView::None
        && state
            .view_tabs(window, None)
            .iter()
            .any(|tab| state.hidden_empty_card(tab))
    {
        ardia_telemetry::counts::count("tab_switcher_hidden_empty_left_out");
    }
    if ids.is_empty() || (ids.len() == 1 && Some(&ids[0]) == active.as_ref()) {
        return Step::Nothing;
    }
    let view = if ids.len() == 1 {
        TabSwitcherView::None
    } else {
        view
    };
    note_opened(state, window, &ids);
    CLOSING_ROWS.with(|rows| rows.borrow_mut().remove(window));
    let index = step_from(&ids, active.as_ref(), delta);
    let split_entries = split_entries_of(state, &ids);
    SWITCHERS.with(|s| {
        s.borrow_mut().insert(
            window.to_owned(),
            Switcher {
                ids,
                index,
                view,
                opened: now,
                offset: f32::NAN,
                drawn: false,
                revealed: None,
                wheeled: false,
                pictured: None,
                asked_at_show: HashSet::new(),
                late: HashSet::new(),
                split_entries,
            },
        )
    });
    Step::Opened
}

fn note_opened(state: &BrowserState, window: &str, ids: &[TabId]) {
    let closed_left_out = state.window(window).map_or(0, |w| {
        w.tab_ids
            .iter()
            .filter_map(|id| state.tab(id.as_str()))
            .filter(|tab| tab.profile_id == w.profile_id && tab.page.is_asleep())
            .count()
    });
    let unseen_last = ids
        .iter()
        .take(2)
        .filter(|id| state.tab(id.as_str()).is_some_and(|tab| tab.unseen))
        .count();
    ardia_telemetry::counts::count("tab_switcher_opens");
    if state.active_tab(window).is_some_and(|tab| {
        ardia_state::engines::tab_engine(state, tab.id.as_str())
            == ardia_state::model::PageEngine::Webkit
    }) {
        ardia_telemetry::counts::count("tab_switcher_opens_in_webkit");
    }
    ardia_telemetry::counts::add("tab_switcher_closed_left_out", closed_left_out as u64);
    ardia_telemetry::counts::add("tab_switcher_unseen_last", unseen_last as u64);
}

pub fn commit(state: &BrowserState, window: &str, index: Option<usize>) -> Option<TabId> {
    let open = SWITCHERS.with(|s| s.borrow_mut().remove(window))?;
    close_key_up(window);
    if !open.drawn && open.view != TabSwitcherView::None {
        ardia_telemetry::counts::count("tab_switcher_quick_switches");
    }
    let id = match index {
        Some(i) => open.ids.get(i).cloned(),
        None => open.chosen().cloned(),
    }?;
    let owner = state.window(window)?;
    let active = state.active_tab(window).map(|t| t.id.clone());
    let present = state
        .view_tabs(window, None)
        .iter()
        .any(|t| t.id == id && switchable(state, owner, t));
    (present && Some(&id) != active.as_ref()).then_some(id)
}

pub fn cancel(window: &str) {
    SWITCHERS.with(|s| s.borrow_mut().remove(window));
    close_key_up(window);
}

pub fn forget_window(window: &str) {
    cancel(window);
    CLOSING_ROWS.with(|rows| rows.borrow_mut().remove(window));
    KEY_TARGETS.with(|targets| targets.borrow_mut().retain(|_, (key, _)| key != window));
    PICTURE_WATCH.with(|m| m.borrow_mut().remove(window));
}

pub fn settle_target(state: &BrowserState, window: &str) -> Option<(u64, TabId)> {
    let tab = state.active_tab(window)?;
    let loading = tab.live.loading;
    let seen = (tab.id.clone(), tab.url.clone(), loading);
    PICTURE_WATCH.with(|m| {
        let mut m = m.borrow_mut();
        let entry = m.entry(window.to_owned()).or_insert((None, 0));
        if entry.0.as_ref() == Some(&seen) {
            return None;
        }
        entry.0 = Some(seen);
        entry.1 += 1;
        (!loading).then(|| (entry.1, tab.id.clone()))
    })
}

pub fn settle_current(window: &str, generation: u64) -> bool {
    PICTURE_WATCH.with(|m| m.borrow().get(window).is_some_and(|w| w.1 == generation))
}

#[cfg(test)]
pub(crate) fn kept_for(window: &str) -> Vec<(&'static str, usize)> {
    vec![
        ("tab_switcher::SWITCHERS", usize::from(is_open(window))),
        (
            "tab_switcher::PICTURE_WATCH",
            PICTURE_WATCH.with(|m| usize::from(m.borrow().contains_key(window))),
        ),
        (
            "tab_switcher::KEY_TARGETS",
            KEY_TARGETS.with(|m| m.borrow().values().filter(|(key, _)| key == window).count()),
        ),
        (
            "tab_switcher::CLOSING_ROWS",
            CLOSING_ROWS.with(|m| usize::from(m.borrow().contains_key(window))),
        ),
        (
            "tab_switcher::CLOSE_KEY_DOWN",
            CLOSE_KEY_DOWN.with(|m| usize::from(m.borrow().contains(window))),
        ),
    ]
}

fn sync_tabs(state: &BrowserState, window: &str) {
    SWITCHERS.with(|s| {
        let mut s = s.borrow_mut();
        let Some(open) = s.get_mut(window) else {
            return;
        };
        let Some(owner) = state.window(window) else {
            s.remove(window);
            return;
        };
        let present: HashSet<TabId> = state
            .view_tabs(window, None)
            .into_iter()
            .filter(|t| switchable(state, owner, t))
            .map(|t| t.id.clone())
            .collect();
        let live_split = |id: &TabId| state.split_of(id.as_str()).map(|split| split.id.clone());
        let mut splits_listed = HashSet::new();
        let unchanged = open.ids.iter().all(|id| present.contains(id))
            && open.ids.iter().all(|id| match state.split_of(id.as_str()) {
                None => true,
                Some(live) => {
                    splits_listed.insert(live.id.clone())
                        && open.split_entries.get(id).is_some_and(|entry| {
                            entry.split == live.id && entry.panes == live.tab_ids()
                        })
                }
            });
        if unchanged {
            return;
        }
        let mut kept: Vec<TabId> = Vec::with_capacity(open.ids.len());
        let mut listed: HashSet<TabId> = HashSet::new();
        let mut split_rows: HashMap<ardia_state::SplitId, usize> = HashMap::new();
        let mut split_entries: HashMap<TabId, SplitEntry> = HashMap::new();
        let mut index = None;
        let shown: HashSet<&TabId> = open.ids.iter().collect();
        for (at, id) in open.ids.iter().enumerate() {
            let split = open.split_entries.get(id);
            let entry = if present.contains(id) {
                Some(id.clone())
            } else {
                split.and_then(|split| surviving_split_entry(state, owner, split, &shown))
            };
            let Some(entry) = entry.filter(|entry| listed.insert(entry.clone())) else {
                continue;
            };
            let joined = live_split(&entry);
            if let Some(row) = joined.as_ref().and_then(|live| split_rows.get(live)) {
                if at == open.index {
                    index = Some(*row);
                }
                continue;
            }
            if at == open.index {
                index = Some(kept.len());
            }
            match (joined, state.split_of(entry.as_str())) {
                (Some(live), Some(now)) => {
                    split_rows.insert(live.clone(), kept.len());
                    split_entries.insert(
                        entry.clone(),
                        SplitEntry {
                            split: live,
                            panes: now.tab_ids(),
                        },
                    );
                }
                _ => {
                    if let Some(split) = split {
                        split_entries.insert(entry.clone(), split.clone());
                    }
                }
            }
            kept.push(entry);
        }
        if kept.is_empty() {
            s.remove(window);
            return;
        }
        open.index = index.unwrap_or_else(|| open.index.min(kept.len() - 1));
        open.ids = kept;
        open.split_entries = split_entries;
    });
}

struct Watcher {
    window: String,
    emit: Emit,
    animate: bool,
}

impl Element for Watcher {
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
        let style = gpui::Style {
            position: gpui::Position::Absolute,
            ..gpui::Style::default()
        };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        _cx: &mut App,
    ) -> Self::PrepaintState {
        if self.animate {
            window.request_animation_frame();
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
        _cx: &mut App,
    ) {
        KEY_TARGETS.with(|targets| {
            targets.borrow_mut().insert(
                window.window_handle().window_id(),
                (self.window.clone(), self.emit.clone()),
            )
        });
        listen_for_keys(_cx);
    }
}

pub fn commit_message(state: &BrowserState, window: &str, index: Option<usize>) -> Option<Msg> {
    commit(state, window, index).map(|tab| Msg::Store(Action::ActivateTab { tab }))
}

fn backdrop(tab: &Tab, colors: &SwitcherColors) -> (Hsla, Hsla) {
    let theme = tab.live.theme_color.filter(|_| !tab.url.is_empty());
    match theme {
        Some(color) => {
            let fill = crate::primitives::theme_bridge::hsla(color).opacity(1.0);
            let rgb = gpui::Rgba::from(fill);
            let icon = if is_light([rgb.r, rgb.g, rgb.b]) {
                colors.on_page
            } else {
                colors.on_dark
            };
            (fill, rgba(icon).into())
        }
        None => {
            let fill: Hsla = rgba(colors.blank_fill).into();
            let rgb = gpui::Rgba::from(fill);
            let icon = if is_light([rgb.r, rgb.g, rgb.b]) {
                colors.on_page
            } else {
                colors.on_dark
            };
            (fill, rgba(icon).into())
        }
    }
}

fn tab_glyph(c: &Chrome, tab: &Tab, side: f32, color: Hsla) -> AnyElement {
    if tab.url.is_empty() && tab.custom_icon.is_none() {
        return div()
            .size(px(side))
            .flex()
            .items_center()
            .justify_center()
            .child(icon(Icon::Globe, ICON_GLOBE, color))
            .into_any_element();
    }
    crate::primitives::favicon::render_favicon(&c.favicon(tab), side, c.p)
}

fn highlight_on_move(
    window_key: String,
    tab: TabId,
) -> impl Fn(&MouseMoveEvent, &mut Window, &mut App) + 'static {
    move |event, window, cx| {
        if event.pressed_button.is_some() || cx.has_active_drag() {
            return;
        }
        let changed = SWITCHERS.with(|s| {
            let mut switchers = s.borrow_mut();
            let Some(open) = switchers.get_mut(&window_key) else {
                return false;
            };
            let Some(index) = open
                .ids
                .iter()
                .position(|id| *id == tab)
                .filter(|index| *index != open.index)
            else {
                return false;
            };
            open.index = index;
            open.revealed = open.revealed.map(|(_, viewport)| (index, viewport));
            true
        });
        if changed {
            window.refresh();
        }
    }
}

fn pick_on_click(
    window_key: String,
    tab: TabId,
    overflows: bool,
    emit: Emit,
) -> impl Fn(&gpui::MouseDownEvent, &mut Window, &mut App) + 'static {
    move |_, window, cx| {
        cx.stop_propagation();
        let listed = SWITCHERS.with(|s| {
            let mut switchers = s.borrow_mut();
            let Some(open) = switchers.get_mut(&window_key) else {
                return false;
            };
            let Some(index) = open.ids.iter().position(|id| *id == tab) else {
                return false;
            };
            open.index = index;
            true
        });
        if !listed {
            return;
        }
        note_pick(overflows);
        emit.send(Msg::command(COMMIT_ID), window, cx);
    }
}

#[derive(Clone, Copy)]
struct Pick {
    focused: bool,
    overflows: bool,
}

fn note_pick(overflows: bool) {
    if overflows {
        ardia_telemetry::counts::count("tab_switcher_overflow_clicks");
    }
}

fn wheel(
    key: String,
    list: bool,
    content: f32,
    viewport: f32,
) -> impl Fn(&ScrollEvent, &mut Window, &mut App) + 'static {
    move |event, window, cx| {
        let delta = event.delta.pixel_delta(px(LIST_ROW));
        let along = if list {
            delta.y
        } else if delta.x != gpui::Pixels::ZERO {
            delta.x
        } else {
            delta.y
        };
        let moved = -crate::scale::points(along);
        if moved == 0.0 {
            return;
        }
        cx.stop_propagation();
        let now = Instant::now();
        let first = SWITCHERS.with(|s| {
            let mut s = s.borrow_mut();
            let open = s.get_mut(&key)?;
            let start = if open.offset.is_nan() {
                0.0
            } else {
                open.offset
            };
            open.offset = scrolled_offset(start, moved, content, viewport);
            open.revealed = Some((open.index, viewport));
            let first = open.visible(now) && !open.wheeled;
            open.wheeled |= first;
            Some(first)
        });
        if first == Some(true) {
            ardia_telemetry::counts::count("tab_switcher_wheel_scrolls");
        }
        window.refresh();
    }
}

fn pane_shot(
    c: &Chrome,
    tab: &Tab,
    colors: &SwitcherColors,
    picture: Option<std::sync::Arc<gpui::RenderImage>>,
    radius: f32,
) -> gpui::Div {
    let (fill, glyph_color) = backdrop(tab, colors);
    div()
        .relative()
        .flex_1()
        .min_w_0()
        .h_full()
        .rounded(px(radius))
        .overflow_hidden()
        .bg(fill)
        .flex()
        .items_center()
        .justify_center()
        .map(|this| match picture {
            Some(picture) => this.child(
                gpui::img(gpui::ImageSource::Render(picture))
                    .absolute()
                    .inset_0()
                    .size_full()
                    .rounded(px(radius))
                    .object_fit(gpui::ObjectFit::Cover),
            ),
            None => this.child(tab_glyph(c, tab, ICON_PREVIEW, glyph_color)),
        })
}

fn pane_ink(tab: &Tab, entry: &TabId, colors: &SwitcherColors) -> Hsla {
    rgba(if tab.id == *entry {
        colors.title
    } else {
        colors.on_panel
    })
    .into()
}

fn pictured_panes(state: &BrowserState, window: &str, entry: &TabId) -> Vec<TabId> {
    entry_panes(state, window, entry)
        .into_iter()
        .filter(|pane| {
            state
                .tab(pane.as_str())
                .is_some_and(|tab| !tab.page.is_asleep())
        })
        .collect()
}

fn pane_label(c: &Chrome, tab: &Tab, ink: Hsla, colors: &SwitcherColors) -> AnyElement {
    let debug_id = tab.id.clone();
    div()
        .debug_selector(move || format!("switcher-pane-label:{debug_id}"))
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(LABEL_GAP))
        .child(tab_glyph(c, tab, ICON_LABEL, rgba(colors.on_panel).into()))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(title_size()))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(ink)
                .child(SharedString::from(crate::window::chrome::display_title(
                    tab,
                ))),
        )
        .into_any_element()
}

fn card(
    c: &Chrome,
    panes: &[&Tab],
    entry: &TabId,
    pick: Pick,
    colors: &SwitcherColors,
    pictures: &HashMap<TabId, std::sync::Arc<gpui::RenderImage>>,
) -> AnyElement {
    let Pick { focused, overflows } = pick;
    let ring = if focused {
        c.p.accent
    } else {
        rgba(colors.rest_ring).into()
    };
    let split = panes.len() > 1;
    let emit = c.emit.clone();
    let key = c.window.id.as_str().to_owned();
    let debug_id = entry.clone();
    let shots = panes.iter().map(|pane| {
        let picture = pictures.get(&pane.id).cloned();
        let radius = if split { PANE_RADIUS } else { PREVIEW_RADIUS };
        let pane_id = pane.id.clone();
        pane_shot(c, pane, colors, picture, radius)
            .when(split, |this| {
                this.debug_selector(move || format!("switcher-pane:{pane_id}"))
            })
            .into_any_element()
    });
    div()
        .id(SharedString::from(format!("switcher-card:{entry}")))
        .debug_selector(move || format!("switcher-card:{debug_id}"))
        .flex_none()
        .w(px(CARD))
        .p(px(CARD_INSET))
        .rounded(px(CARD_RADIUS))
        .when(focused, |this| this.bg(rgba(colors.focus_fill)))
        .on_mouse_move(highlight_on_move(key.clone(), entry.clone()))
        .on_mouse_down(
            MouseButton::Left,
            pick_on_click(key, entry.clone(), overflows, emit),
        )
        .child(
            div()
                .relative()
                .w(px(CARD - 2.0 * CARD_INSET))
                .h(px(shot_height()))
                .rounded(px(PREVIEW_RADIUS))
                .overflow_hidden()
                .flex()
                .flex_row()
                .gap(px(PANE_GAP))
                .children(shots)
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(px(PREVIEW_RADIUS))
                        .border(px(if focused { RING_FOCUSED } else { RING_REST }))
                        .border_color(ring),
                ),
        )
        .child(
            div()
                .h(px(LABEL))
                .px(px(LABEL_INSET))
                .flex()
                .items_center()
                .gap(px(if split { PANE_LABEL_GAP } else { LABEL_GAP }))
                .children(
                    panes
                        .iter()
                        .map(|pane| pane_label(c, pane, pane_ink(pane, entry, colors), colors)),
                ),
        )
        .into_any_element()
}

fn list_pane(
    c: &Chrome,
    tab: &Tab,
    focused: bool,
    ink: Hsla,
    colors: &SwitcherColors,
) -> AnyElement {
    let site = if tab.url.is_empty() {
        String::new()
    } else {
        ardia_state::omnibox::url::breadcrumb_host(&tab.url)
    };
    let debug_id = tab.id.clone();
    div()
        .debug_selector(move || format!("switcher-pane-label:{debug_id}"))
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(LIST_GAP))
        .child(tab_glyph(c, tab, LIST_ICON, rgba(colors.on_panel).into()))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(LIST_LINE_GAP))
                .child(
                    div()
                        .truncate()
                        .text_size(px(title_size()))
                        .font_weight(if focused {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(ink)
                        .child(SharedString::from(crate::window::chrome::display_title(
                            tab,
                        ))),
                )
                .when(!site.is_empty(), |this| {
                    this.child(
                        div()
                            .truncate()
                            .text_size(px(crate::primitives::tokens::type_size::caption()))
                            .text_color(rgba(colors.on_panel))
                            .child(SharedString::from(site)),
                    )
                }),
        )
        .into_any_element()
}

fn list_row(
    c: &Chrome,
    panes: &[&Tab],
    entry: &TabId,
    pick: Pick,
    colors: &SwitcherColors,
) -> AnyElement {
    let Pick { focused, overflows } = pick;
    let emit = c.emit.clone();
    let key = c.window.id.as_str().to_owned();
    let debug_id = entry.clone();
    div()
        .id(SharedString::from(format!("switcher-row:{entry}")))
        .debug_selector(move || format!("switcher-row:{debug_id}"))
        .h(px(LIST_ROW))
        .px(px(LIST_INSET))
        .rounded(px(CARD_RADIUS))
        .flex()
        .items_center()
        .gap(px(LIST_GAP))
        .when(focused, |this| this.bg(rgba(colors.focus_fill)))
        .on_mouse_move(highlight_on_move(key.clone(), entry.clone()))
        .on_mouse_down(
            MouseButton::Left,
            pick_on_click(key, entry.clone(), overflows, emit),
        )
        .children(
            panes
                .iter()
                .map(|pane| list_pane(c, pane, focused, pane_ink(pane, entry, colors), colors)),
        )
        .into_any_element()
}

pub fn overlay(c: &Chrome) -> Option<AnyElement> {
    let key = c.window.id.as_str().to_owned();
    sync_tabs(c.state, &key);
    let sweep = retired_picture_sweep(c);
    let now = Instant::now();
    let Some(open) = SWITCHERS.with(|s| s.borrow().get(&key).cloned()) else {
        return sweep;
    };
    let visible = open.visible(now);
    let watcher = Watcher {
        window: key.clone(),
        emit: c.emit.clone(),
        animate: !visible && open.view != TabSwitcherView::None,
    };
    let list = open.view == TabSwitcherView::CompactList;
    let (width, height) = (c.layout.width, c.layout.height);
    let size = panel_size(list, open.ids.len(), width, height);
    if !visible {
        if open.view == TabSwitcherView::Thumbnails {
            let start = if open.offset.is_nan() {
                0.0
            } else {
                open.offset
            };
            let offset = revealed_offset(open.index, start, size.viewport, CARD, CARD + GAP);
            let early = pictured_range(open.ids.len(), offset, size.viewport, CARD + GAP);
            let early: Vec<TabId> = open.ids[early]
                .iter()
                .flat_map(|id| pictured_panes(c.state, &key, id))
                .collect();
            pictures_for(c, &early);
        }
        return Some(div().child(watcher).children(sweep).into_any_element());
    }
    let overflows = size.count < open.ids.len();
    if !open.drawn {
        SWITCHERS.with(|s| {
            if let Some(shown) = s.borrow_mut().get_mut(&key) {
                shown.drawn = true;
            }
        });
        if let Some(field) = shown_field(open.view) {
            ardia_telemetry::counts::count(field);
        }
        if overflows {
            ardia_telemetry::counts::count("tab_switcher_overflow_opens");
        }
    }
    let colors = switcher_colors(c.look.dark);
    let stride = if list { LIST_ROW } else { CARD + GAP };
    let item = if list { LIST_ROW } else { CARD };
    let start = if open.offset.is_nan() {
        0.0
    } else {
        open.offset
    };
    let content = open.content();
    let shown = Some((open.index, size.viewport));
    let offset = if open.revealed == shown {
        scrolled_offset(start, 0.0, content, size.viewport)
    } else {
        revealed_offset(open.index, start, size.viewport, item, stride)
    };
    if (offset - start).abs() > f32::EPSILON || open.offset.is_nan() || open.revealed != shown {
        SWITCHERS.with(|s| {
            if let Some(o) = s.borrow_mut().get_mut(&key) {
                o.offset = offset;
                o.revealed = Some((o.index, size.viewport));
            }
        });
    }
    let slice = visible_slice(
        open.ids.len(),
        offset,
        size.viewport,
        stride,
        if list { 0.0 } else { GAP },
    );
    let shown_panes: Vec<Vec<TabId>> = open.ids[slice.range.clone()]
        .iter()
        .map(|id| entry_panes(c.state, &key, id))
        .collect();
    let asked: Vec<TabId> = if list {
        Vec::new()
    } else {
        open.ids[slice.range.clone()]
            .iter()
            .flat_map(|id| pictured_panes(c.state, &key, id))
            .collect()
    };
    let pictures = pictures_for(c, &asked);
    note_late_pictures(&key, &asked, pictures.keys().cloned());
    let mut items: Vec<AnyElement> = Vec::with_capacity(slice.range.len() + 2);
    if slice.leading > 0.0 {
        items.push(
            div()
                .flex_none()
                .when(list, |this| this.h(px(slice.leading)))
                .when(!list, |this| this.w(px(slice.leading)))
                .into_any_element(),
        );
    }
    for (i, panes) in slice.range.clone().zip(&shown_panes) {
        let id = &open.ids[i];
        let tabs: Vec<&Tab> = panes
            .iter()
            .filter_map(|pane| c.state.tab(pane.as_str()).map(|tab| tab.as_ref()))
            .collect();
        if tabs.is_empty() {
            continue;
        }
        let focused = i == open.index;
        let pick = Pick { focused, overflows };
        items.push(if list {
            list_row(c, &tabs, id, pick, &colors)
        } else {
            card(c, &tabs, id, pick, &colors, &pictures)
        });
    }
    if slice.trailing > 0.0 {
        items.push(
            div()
                .flex_none()
                .when(list, |this| this.h(px(slice.trailing)))
                .when(!list, |this| this.w(px(slice.trailing)))
                .into_any_element(),
        );
    }
    let strip = div()
        .absolute()
        .when(list, |this| this.left_0().right_0().top(px(-offset)))
        .when(!list, |this| this.top_0().bottom_0().left(px(-offset)))
        .flex()
        .when(list, |this| this.flex_col())
        .when(!list, |this| this.flex_row().gap(px(GAP)))
        .children(items);
    Some(
        crate::primitives::controls::glass_panel("tab-switcher", c.p.glass, PANEL_RADIUS, c.p)
            .debug_selector(|| "tab-switcher".into())
            .absolute()
            .left(px((width - size.width) / 2.0))
            .top(px((height - size.height) / 2.0))
            .w(px(size.width))
            .h(px(size.height))
            .when(!c.p.glass, |this| this.bg(rgba(colors.fill)))
            .occlude()
            .on_mouse_down_out({
                let key = key.clone();
                move |_, window, _| {
                    if is_open(&key) {
                        cancel(&key);
                        ardia_telemetry::counts::count("tab_switcher_dismissed_by_click");
                        window.refresh();
                    }
                }
            })
            .child(watcher)
            .children(sweep)
            .child(
                div()
                    .absolute()
                    .left(px(PAD))
                    .top(px(PAD))
                    .w(px(if list {
                        size.width - 2.0 * PAD
                    } else {
                        size.viewport
                    }))
                    .h(px(if list { size.viewport } else { row_height() }))
                    .overflow_hidden()
                    .when(overflows, |this| {
                        this.on_scroll(wheel(key.clone(), list, content, size.viewport))
                    })
                    .child(strip),
            )
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_ctrl_tab_switcher_stays_held_through_shift_on_windows_and_linux() {
        use ardia_state::shortcuts::Platform;
        let binding = Modifiers {
            command: true,
            ..Modifiers::NONE
        };
        let ctrl_shift = gpui::Modifiers {
            control: true,
            shift: true,
            ..gpui::Modifiers::none()
        };
        for platform in [Platform::Windows, Platform::Linux] {
            assert!(keys_held_in(platform, binding, &ctrl_shift), "{platform:?}");
            assert!(!keys_held_in(platform, binding, &gpui::Modifiers::shift()));
            assert!(!keys_held_in(
                platform,
                binding,
                &gpui::Modifiers::command()
            ));
        }
        let mac_control = Modifiers {
            control: true,
            ..Modifiers::NONE
        };
        assert!(keys_held_in(Platform::Mac, mac_control, &ctrl_shift));
        assert!(!keys_held_in(Platform::Mac, binding, &ctrl_shift));
    }

    use super::*;
    use ardia_state::actions::NewTab;
    use ardia_state::ids::{IdGen, WindowId};
    use ardia_state::store::BrowserStore;
    use ardia_state::windows::WindowKind;

    #[test]
    fn cards_fit_the_window_up_to_seven() {
        let size = panel_size(false, 20, 1512.0, 900.0);
        assert_eq!(size.count, 7);
        assert_eq!(size.viewport, 7.0 * 168.0 + 6.0 * 4.0);
        assert_eq!(size.width, 16.0 + size.viewport);
        assert_eq!(size.height, 16.0 + row_height());
        assert_eq!(row_height(), 105.0 + 30.0 + 8.0);
        assert_eq!(panel_size(false, 3, 1512.0, 900.0).count, 3);
        assert_eq!(panel_size(false, 9, 500.0, 900.0).count, 2);
    }

    #[test]
    fn the_compact_list_fits_eight_rows() {
        let size = panel_size(true, 20, 1512.0, 900.0);
        assert_eq!(size.count, 8);
        assert_eq!(size.width, 380.0);
        assert_eq!(size.height, 16.0 + 320.0);
        assert_eq!(panel_size(true, 20, 1512.0, 300.0).count, 5);
    }

    #[test]
    fn the_focused_card_scrolls_into_view() {
        assert_eq!(revealed_offset(0, 50.0, 300.0, 168.0, 172.0), 0.0);
        assert_eq!(
            revealed_offset(3, 0.0, 512.0, 168.0, 172.0),
            3.0 * 172.0 + 168.0 - 512.0
        );
        assert_eq!(revealed_offset(1, 0.0, 512.0, 168.0, 172.0), 0.0);
    }

    #[test]
    fn a_shown_switcher_counts_its_view_by_the_old_apps_names() {
        assert_eq!(
            shown_field(TabSwitcherView::Thumbnails),
            Some("tab_switcher_shown_thumbnails")
        );
        assert_eq!(
            shown_field(TabSwitcherView::CompactList),
            Some("tab_switcher_shown_compact_list")
        );
        assert_eq!(shown_field(TabSwitcherView::None), None);
    }

    #[test]
    fn only_cards_asked_for_at_open_count_as_late() {
        let id = |name: &str| TabId::new(name);
        let set = |names: &[&str]| names.iter().map(|name| id(name)).collect::<HashSet<_>>();
        let at_show = set(&["a"]);
        let asked_at_show = set(&["a", "b"]);
        let pictured = set(&["a", "b", "far"]);
        assert_eq!(
            late_pictures(&at_show, &asked_at_show, &HashSet::new(), &pictured),
            vec![id("b")],
            "a card revealed later by scrolling isn't late"
        );
        assert!(late_pictures(&at_show, &asked_at_show, &set(&["b"]), &pictured).is_empty());
    }

    #[test]
    fn pictures_are_asked_for_the_shown_cards_and_two_either_side() {
        let stride = CARD + GAP;
        let viewport = 7.0 * CARD + 6.0 * GAP;
        assert_eq!(pictured_range(30, 0.0, viewport, stride), 0..9);
        assert_eq!(pictured_range(30, 10.0 * stride, viewport, stride), 8..19);
        assert_eq!(pictured_range(30, 23.0 * stride, viewport, stride), 21..30);
        assert_eq!(pictured_range(4, 0.0, viewport, stride), 0..4);
        assert_eq!(pictured_range(0, 0.0, viewport, stride), 0..0);
        assert_eq!(pictured_range(30, f32::NAN, viewport, stride), 0..9);
    }

    #[test]
    fn visible_slice_spacers_preserve_exact_item_positions_and_content_size() {
        let count = 400usize;
        let card_stride = CARD + GAP;
        let card_viewport = 7.0 * CARD + 6.0 * GAP;
        let card_total = count as f32 * CARD + (count - 1) as f32 * GAP;
        for offset in [
            0.0,
            card_stride * 1.5,
            card_stride * 100.0,
            card_stride * 200.0 + 37.0,
            card_total - card_viewport,
        ] {
            let s = visible_slice(count, offset, card_viewport, card_stride, GAP);
            assert!(s.range.len() <= MAX_CARDS + 2 * PICTURE_LOOK_AHEAD + 2);
            let first_x = if s.leading > 0.0 {
                s.leading + GAP
            } else {
                0.0
            };
            assert!((first_x - s.range.start as f32 * card_stride).abs() < 1e-3);
            let rendered_span =
                s.range.len() as f32 * CARD + s.range.len().saturating_sub(1) as f32 * GAP;
            let total = first_x
                + rendered_span
                + if s.trailing > 0.0 {
                    GAP + s.trailing
                } else {
                    0.0
                };
            assert!((total - card_total).abs() < 1e-2);
        }

        let list_viewport = LIST_MAX_ROWS as f32 * LIST_ROW;
        let list_total = count as f32 * LIST_ROW;
        for offset in [0.0, LIST_ROW * 50.0 + 13.0, list_total - list_viewport] {
            let s = visible_slice(count, offset, list_viewport, LIST_ROW, 0.0);
            assert!(s.range.len() <= LIST_MAX_ROWS + 2 * PICTURE_LOOK_AHEAD + 2);
            assert!((s.leading - s.range.start as f32 * LIST_ROW).abs() < 1e-3);
            let total = s.leading + s.range.len() as f32 * LIST_ROW + s.trailing;
            assert!((total - list_total).abs() < 1e-2);
        }

        let small = visible_slice(4, 0.0, card_viewport, card_stride, GAP);
        assert_eq!(small.range, 0..4);
        assert_eq!(small.leading, 0.0);
        assert_eq!(small.trailing, 0.0);

        let empty = visible_slice(0, 0.0, card_viewport, card_stride, GAP);
        assert_eq!(empty.range, 0..0);
        assert_eq!(empty.leading, 0.0);
        assert_eq!(empty.trailing, 0.0);
    }

    #[test]
    fn steps_wrap_around() {
        let ids: Vec<TabId> = ["a", "b", "c"].into_iter().map(TabId::new).collect();
        assert_eq!(step_from(&ids, Some(&ids[2]), 1), 0);
        assert_eq!(step_from(&ids, Some(&ids[0]), -1), 2);
        assert_eq!(step_from(&ids, None, 1), 0);
        assert_eq!(step_from(&ids, None, -1), 2);
    }

    #[test]
    fn light_theme_colours_get_dark_icons() {
        assert!(is_light([1.0, 1.0, 1.0]));
        assert!(is_light([0.5, 0.5, 0.5]));
        assert!(!is_light([0.1, 0.1, 0.1]));
    }

    struct Session {
        store: BrowserStore,
        window: WindowId,
        now: Millis,
    }

    impl Session {
        fn new() -> Self {
            let store = BrowserStore::in_memory(BrowserState::default(), IdGen::with_launch("sw"));
            let now = 1_000_000;
            store
                .dispatch_at(
                    Action::OpenWindow {
                        kind: WindowKind::Main,
                        profile: None,
                        url: Some("https://x.test/".into()),
                        frame: None,
                    },
                    now,
                )
                .expect("a window");
            let window = store
                .read(|s| s.windows.keys().next().cloned())
                .expect("a window");
            Self { store, window, now }
        }

        fn tick(&mut self) -> Millis {
            self.now += 1_000;
            self.now
        }

        fn first_tab(&self) -> TabId {
            self.store
                .read(|s| s.windows[&self.window].tab_ids.first().cloned())
                .expect("the window's first tab")
        }

        fn open(&mut self, url: &str, opener: Option<&TabId>, background: bool) -> TabId {
            let now = self.tick();
            self.store
                .dispatch_at(
                    Action::NewTab {
                        window: self.window.clone(),
                        tab: NewTab {
                            url: Some(format!("https://{url}.test/")),
                            opener: opener.cloned(),
                            background,
                            ..NewTab::default()
                        },
                    },
                    now,
                )
                .expect("a tab")
                .tab
                .expect("the new tab")
        }

        fn show(&mut self, tab: &TabId) {
            let now = self.tick();
            self.store
                .dispatch_at(Action::ActivateTab { tab: tab.clone() }, now)
                .expect("the tab shows");
        }

        fn close(&mut self, tab: &TabId) {
            let now = self.tick();
            self.store
                .dispatch_at(
                    Action::CloseTabs {
                        tabs: vec![tab.clone()],
                        last_closes_window: false,
                    },
                    now,
                )
                .expect("the tab closes");
        }

        fn split(&mut self, panes: &[&TabId]) {
            let now = self.tick();
            self.store
                .dispatch_at(
                    Action::SplitTabs {
                        tabs: panes.iter().map(|pane| (*pane).clone()).collect(),
                        orientation: ardia_state::model::Orientation::Horizontal,
                    },
                    now,
                )
                .expect("the tabs split");
        }

        fn order(&self) -> Vec<String> {
            let state = self.store.snapshot();
            self.names(recent_tab_ids(&state, self.window.as_str(), self.now))
        }

        fn in_order(&self) -> Vec<String> {
            let state = self.store.snapshot();
            self.names(in_order_tab_ids(&state, self.window.as_str()))
        }

        fn session_order(&self) -> Vec<String> {
            let state = self.store.snapshot();
            self.names(session_tab_ids(&state, self.window.as_str(), 0, self.now))
        }

        fn names(&self, ids: Vec<TabId>) -> Vec<String> {
            let state = self.store.snapshot();
            ids.iter()
                .map(|id| {
                    let url = &state.tab(id.as_str()).expect("an open tab").url;
                    url.trim_start_matches("https://")
                        .trim_end_matches(".test/")
                        .to_owned()
                })
                .collect()
        }
    }

    fn link_behind_a(session: &mut Session) -> (TabId, TabId, TabId) {
        let x = session.first_tab();
        let b = session.open("b", None, false);
        session.show(&x);
        let a = session.open("a", Some(&x), false);
        let link = session.open("link", Some(&a), true);
        assert_eq!(session.order(), ["a", "link", "x", "b"]);
        (a, b, link)
    }

    #[test]
    fn a_link_opened_behind_stays_after_its_source_once_you_leave_that_tab() {
        let mut session = Session::new();
        let (_a, b, link) = link_behind_a(&mut session);
        session.show(&b);
        assert!(
            session
                .store
                .read(|s| s.tab(link.as_str()).and_then(|t| t.opener_id.clone()))
                .is_none(),
            "leaving the tab forgets the opener"
        );
        assert_eq!(session.order(), ["b", "a", "link", "x"]);
    }

    #[test]
    fn a_link_opened_behind_stays_after_its_source_once_a_foreground_link_opens_from_it() {
        let mut session = Session::new();
        let (a, _b, link) = link_behind_a(&mut session);
        session.open("c", Some(&a), false);
        assert!(
            session
                .store
                .read(|s| s.tab(link.as_str()).and_then(|t| t.opener_id.clone()))
                .is_none(),
            "a foreground link forgets the opener"
        );
        session.show(&a);
        assert_eq!(session.order(), ["a", "link", "c", "x", "b"]);
    }

    #[test]
    fn a_link_whose_source_tab_closed_goes_after_the_tabs_used_before() {
        let mut session = Session::new();
        let (a, b, _link) = link_behind_a(&mut session);
        session.show(&b);
        session.close(&a);
        assert_eq!(session.order(), ["b", "x", "link"]);
    }

    fn x_then_a_beside_b(session: &mut Session) -> (TabId, TabId, TabId) {
        let x = session.first_tab();
        let a = session.open("a", None, false);
        let b = session.open("b", None, false);
        session.split(&[&a, &b]);
        session.show(&x);
        session.show(&a);
        session.show(&b);
        (x, a, b)
    }

    #[test]
    fn a_split_is_one_recent_entry_shown_as_its_focused_pane() {
        let mut session = Session::new();
        let (x, a, b) = x_then_a_beside_b(&mut session);
        assert_eq!(session.order(), ["b", "x"]);
        assert_eq!(session.session_order(), ["b", "x"]);
        session.show(&a);
        assert_eq!(session.order(), ["a", "x"]);
        session.show(&x);
        assert_eq!(session.order(), ["x", "a"]);
        session.show(&b);
        session.show(&x);
        assert_eq!(session.order(), ["x", "b"]);
    }

    #[test]
    fn a_split_is_one_in_order_stop_shown_as_its_focused_pane() {
        let mut session = Session::new();
        let (x, a, _b) = x_then_a_beside_b(&mut session);
        assert_eq!(session.in_order(), ["x", "b"]);
        session.show(&a);
        assert_eq!(session.in_order(), ["x", "a"]);
        session.show(&x);
        assert_eq!(session.in_order(), ["x", "a"]);
    }

    #[test]
    fn a_split_entry_is_its_latest_pane_even_when_the_list_left_that_pane_out() {
        let mut session = Session::new();
        let (x, a, b) = x_then_a_beside_b(&mut session);
        session.show(&x);
        let state = session.store.snapshot();
        let owner = state.window(session.window.as_str()).expect("the window");
        assert_eq!(
            one_entry_per_split(&state, owner, vec![x.clone(), a], Some(&x)),
            [x, b]
        );
    }

    #[test]
    fn a_split_entry_prefers_a_focused_pane_over_a_newer_one_never_shown() {
        let mut session = Session::new();
        let x = session.first_tab();
        let a = session.open("a", None, false);
        let b = session.open("b", None, false);
        session.show(&x);
        let fresh = session.open("fresh", None, true);
        session.split(&[&a, &b, &fresh]);
        assert!(
            session
                .store
                .read(|s| s.tab(fresh.as_str()).is_some_and(|t| t.unseen))
        );
        assert_eq!(session.order(), ["x", "b"]);
        assert_eq!(session.in_order(), ["x", "b"]);
    }

    #[test]
    fn panes_focused_at_the_same_moment_break_the_tie_as_the_recent_list_does() {
        let mut session = Session::new();
        let x = session.first_tab();
        let a = session.open("a", None, false);
        let b = session.open("b", None, false);
        session.split(&[&b, &a]);
        let now = session.tick();
        for tab in [&a, &b] {
            session
                .store
                .dispatch_at(Action::ActivateTab { tab: tab.clone() }, now)
                .expect("the tab shows");
        }
        session.show(&x);
        assert_eq!(session.order(), ["x", "b"]);
        assert_eq!(session.in_order(), ["x", "b"]);
    }

    #[test]
    fn a_split_entry_draws_every_pane_in_split_order_and_a_lone_tab_only_itself() {
        let mut session = Session::new();
        let x = session.first_tab();
        let a = session.open("a", None, false);
        let b = session.open("b", None, false);
        let c = session.open("c", None, false);
        session.split(&[&a, &b, &c]);
        let panes = |session: &Session, id: &TabId| {
            let state = session.store.snapshot();
            session.names(entry_panes(&state, session.window.as_str(), id))
        };
        for pane in [&a, &b, &c] {
            assert_eq!(panes(&session, pane), ["a", "b", "c"]);
        }
        assert_eq!(panes(&session, &x), ["x"]);
        session.close(&c);
        assert_eq!(panes(&session, &a), ["a", "b"]);
        assert_eq!(panes(&session, &b), ["a", "b"]);
        session.close(&b);
        assert_eq!(panes(&session, &a), ["a"]);
    }

    #[test]
    fn tabs_outside_a_split_keep_their_own_entries() {
        let mut session = Session::new();
        let x = session.first_tab();
        let a = session.open("a", None, false);
        let b = session.open("b", None, false);
        session.show(&x);
        session.show(&a);
        session.show(&b);
        assert_eq!(session.order(), ["b", "a", "x"]);
        assert_eq!(session.in_order(), ["x", "a", "b"]);
    }
}
