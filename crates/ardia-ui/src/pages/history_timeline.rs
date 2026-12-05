mod feedback;
mod snapshot;
mod visit_list;
pub(super) use snapshot::SnapshotAppearance;

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use ardia_state::{BrowserState, ProfileId, TabId, WindowId};
use chrono::{Local, TimeZone};
use gpui::{
    AnyElement, App, Entity, Focusable, FontWeight, IntoElement, ParentElement, Pixels, Point,
    ScrollHandle, SharedString, Styled, Window, div, point, prelude::*,
};

use super::history_model::{day_start, host_label, next_day_start};
use super::history_timeline_graph::{self, FolderKey, GraphState};
use super::history_timeline_model::{
    DAY_MS, MAX_WINDOW, SearchHit, Timeline, TimelineSlice, Visit,
};
use super::links::{OpenMode, open_mode_for, open_url};
use crate::host::UiHost;
use crate::look::{Look, Palette};
use crate::primitives::a11y::{Accessible, Role};
use crate::primitives::controls::{IconButton, MenuRow, PushButton, popover, tooltip};
use crate::primitives::controls::{keyboard_focus, keyboard_only};
use crate::primitives::favicon::{
    Favicon, favicon_of, for_surface, render_favicon, resolve_favicon, resolve_page_favicon,
    tab_favicon_of,
};
use crate::primitives::icons::Icon;
use crate::primitives::list::ListRow;
use crate::primitives::text_input::TextInput;
use crate::primitives::tokens::{space, type_size};
use crate::primitives::virtual_list::{VirtualItem, owned_scroll_handle, virtual_list};
use crate::scale::px;

struct TimelineUi {
    history: Option<Arc<ardia_state::history::History>>,
    closed: Arc<ardia_state::closed::ClosedLists>,
    profiles: Arc<ardia_state::state::ProfileMap>,
    live_icons: Rc<LiveIcons>,
    summary: String,
    profile: ProfileId,
    model: Rc<Timeline>,
    graph_slice: Option<Rc<TimelineSlice>>,
    slice: Option<Rc<TimelineSlice>>,
    viewport: Option<(i64, i64)>,
    dates: Rc<Vec<i64>>,
    playhead: i64,
    clock_at: i64,
    clock: Option<gpui::Task<()>>,
    selected: Option<String>,
    query: String,
    hits: Rc<Vec<SearchHit>>,
    search_scroll: ScrollHandle,
    first_result_focus: gpui::FocusHandle,
    return_to_search: bool,
    snapshot_window: Option<String>,
    restored_tabs: HashMap<(WindowId, String, i64), (TabId, u64)>,
    feedback: Option<Entity<feedback::Feedback>>,
    show_snapshot: bool,
    date_menu: Option<Point<Pixels>>,
    graph: Entity<GraphState>,
}

impl TimelineUi {
    fn reload(
        &mut self,
        state: &BrowserState,
        profile: &ProfileId,
        window: &WindowId,
        cx: &mut App,
    ) {
        let new_profile = &self.profile != profile;
        self.history = state.history_of(profile).cloned();
        self.closed = state.closed.clone();
        self.profiles = state.profiles.clone();
        self.profile = profile.clone();
        self.clock_at = ardia_state::store::now_ms();
        self.model = Rc::new(Timeline::build(state, profile, window, self.clock_at));
        self.dates = Rc::new(self.model.days.clone());
        self.hits = Rc::new(self.model.search(&self.query));
        self.graph_slice = None;
        self.slice = None;
        if new_profile || self.dates.is_empty() {
            self.graph.update(cx, |graph, _| *graph = GraphState::new());
        }
        if new_profile {
            self.viewport = None;
            self.selected = None;
            self.return_to_search = false;
            self.search_scroll = ScrollHandle::new();
            self.snapshot_window = None;
            self.restored_tabs.clear();
            self.feedback = None;
        }
        let Some(&oldest) = self.dates.last() else {
            self.viewport = None;
            self.selected = None;
            return;
        };
        let now = self.clock_at;
        let lower = self.model.activity.first().copied().unwrap_or(oldest);
        let last_day = self.dates[0];
        let end = if last_day == day_start(now) {
            now
        } else {
            self.model
                .activity
                .last()
                .copied()
                .unwrap_or_else(|| next_day_start(last_day) - 1)
        };
        self.graph.update(cx, |graph, _| {
            graph.set_history(lower, now, self.model.activity.clone());
            if self.viewport.is_none() {
                graph.set_centered_window(end, DAY_MS);
            }
        });
        self.sync_viewport(cx);
    }

    fn sync_viewport(&mut self, cx: &App) {
        let graph = self.graph.read(cx);
        if let (Some(visible), Some(center)) = (graph.viewport(), graph.playhead())
            && (self.viewport != Some(visible) || self.playhead != center || self.slice.is_none())
        {
            self.update_viewport(visible, center);
        }
    }

    fn update_viewport(&mut self, visible: (i64, i64), center: i64) {
        let (start, end) = visible;
        if self
            .graph_slice
            .as_ref()
            .is_none_or(|slice| end.min(self.clock_at) > slice.observed_until)
        {
            let earliest = self.model.activity.first().copied().unwrap_or(start);
            self.graph_slice = Some(Rc::new(self.model.slice(
                earliest,
                self.clock_at,
                self.clock_at,
            )));
        }
        self.playhead = center;
        if self.viewport != Some(visible) || self.slice.is_none() {
            self.summary = summary(self.model.counts(start, end));
        }
        if self
            .slice
            .as_ref()
            .is_none_or(|slice| start < slice.start || end.min(self.clock_at) > slice.end)
        {
            let margin = ((end - start) / 2).clamp(60 * 60_000, DAY_MS / 2);
            let slice = self.model.slice(
                start.saturating_sub(margin),
                end.saturating_add(margin).min(self.clock_at),
                self.clock_at,
            );
            if self
                .selected
                .as_ref()
                .is_some_and(|id| !slice.lanes.iter().any(|lane| &lane.id == id))
            {
                self.selected = None;
            }
            self.slice = Some(Rc::new(slice));
        }
        self.viewport = Some(visible);
    }

    fn set_query(&mut self, query: &str) {
        self.query = query.to_owned();
        self.hits = Rc::new(self.model.search(query));
        self.search_scroll = ScrollHandle::new();
        self.selected = None;
        self.return_to_search = false;
    }

    fn open_search_hit(&mut self, hit: SearchHit, cx: &mut gpui::Context<Self>) {
        let id = self.model.search_lane(hit);
        self.graph.update(cx, |graph, cx| {
            graph.reveal_time(hit.at);
            cx.notify();
        });
        self.sync_viewport(cx);
        if let Some(day) = &self.slice {
            self.graph
                .update(cx, |graph, _| graph.focus_snapshot(day, id.clone(), hit.at));
        }
        self.selected = Some(id);
        self.return_to_search = true;
        cx.notify();
    }

    fn seek(&mut self, at: i64, cx: &mut gpui::Context<Self>) {
        self.graph.update(cx, |graph, _| graph.reveal_time(at));
        self.sync_viewport(cx);
        cx.notify();
    }

    fn reset_range(&mut self, start: i64, end: i64, cx: &mut gpui::Context<Self>) {
        self.graph
            .update(cx, |graph, _| graph.set_range(start, end));
        self.date_menu = None;
        self.sync_viewport(cx);
        cx.notify();
    }
}

#[derive(Clone)]
struct TimelineView {
    ui: Entity<TimelineUi>,
    host: Arc<dyn UiHost>,
    profile: ProfileId,
    tab: TabId,
    window: WindowId,
    p: Palette,
    glass: bool,
    live_icons: Rc<LiveIcons>,
    search: Entity<TextInput>,
}

struct LiveIcons {
    tabs: std::sync::Weak<ardia_state::state::TabMap>,
    profile: ProfileId,
    by_url: HashMap<String, Arc<ardia_state::tabs::Tab>>,
}

impl LiveIcons {
    fn from(state: &BrowserState, profile: &ProfileId) -> Self {
        let mut by_url = HashMap::<String, Arc<ardia_state::tabs::Tab>>::new();
        for tab in state.tabs.values().filter(|tab| {
            &tab.profile_id == profile
                && (tab.favicon.is_some() || tab.custom_icon.is_some())
                && !tab.url.is_empty()
        }) {
            let score = |tab: &ardia_state::tabs::Tab| {
                (
                    tab.favicon.is_some(),
                    tab.live.engine_tab_id.is_some(),
                    tab.last_active_at,
                )
            };
            if by_url
                .get(&tab.url)
                .is_none_or(|previous| score(tab) > score(previous))
            {
                by_url.insert(tab.url.clone(), tab.clone());
            }
        }
        Self {
            tabs: Arc::downgrade(&state.tabs),
            profile: profile.clone(),
            by_url,
        }
    }
}

fn date_label(ms: i64, format: &str) -> String {
    Local
        .timestamp_millis_opt(ms)
        .earliest()
        .map_or_else(String::new, |at| at.format(format).to_string())
}

fn time_label(at: i64) -> String {
    date_label(at, "%H:%M")
}

fn range_label(start: i64, end: i64) -> String {
    if day_start(start) == day_start(end) {
        date_label(start, "%a, %b %-d")
    } else {
        let suffix = if date_label(start, "%Y-%m") == date_label(end, "%Y-%m") {
            "%-d"
        } else {
            "%b %-d"
        };
        format!(
            "{}–{}",
            date_label(start, "%b %-d"),
            date_label(end, suffix)
        )
    }
}

fn span_label(ms: i64) -> String {
    let hours = ms as f64 / 3_600_000.;
    if ms < 60_000 {
        format!("{} s", (ms / 1000).max(1))
    } else if hours < 1. {
        format!("{} min", (ms / 60_000).max(1))
    } else if ms == MAX_WINDOW {
        "7 d".into()
    } else if hours.fract() < 0.05 {
        format!("{hours:.0} h")
    } else {
        format!("{hours:.1} h")
    }
}

fn clock_button(id: &'static str, glyph: Icon, label: &'static str, p: &Palette) -> IconButton {
    IconButton::new(id, glyph, p)
        .square(25., 5.)
        .glyph(13.)
        .tooltip(label, p)
}

#[derive(Clone)]
pub(crate) struct TimelineSession(Entity<TimelineUi>);

impl TimelineSession {
    pub(crate) fn prepare(
        state: &BrowserState,
        tab: &TabId,
        profile: &ProfileId,
        owner: &WindowId,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let ui = window.use_keyed_state(
            gpui::ElementId::Name(SharedString::from(format!("history-timeline:{tab}"))),
            cx,
            |_, cx| {
                let graph = cx.new(|_| GraphState::new());
                cx.observe(&graph, |_, _, cx| cx.notify()).detach();
                let mut ui = TimelineUi {
                    history: state.history_of(profile).cloned(),
                    closed: state.closed.clone(),
                    profiles: state.profiles.clone(),
                    live_icons: Rc::new(LiveIcons::from(state, profile)),
                    summary: String::new(),
                    profile: profile.clone(),
                    model: Rc::default(),
                    graph_slice: None,
                    slice: None,
                    viewport: None,
                    dates: Rc::default(),
                    playhead: 0,
                    clock_at: ardia_state::store::now_ms(),
                    clock: None,
                    selected: None,
                    query: String::new(),
                    hits: Rc::default(),
                    search_scroll: ScrollHandle::new(),
                    first_result_focus: cx.focus_handle().tab_stop(true),
                    return_to_search: false,
                    snapshot_window: None,
                    restored_tabs: HashMap::new(),
                    feedback: None,
                    show_snapshot: true,
                    date_menu: None,
                    graph,
                };
                ui.reload(state, profile, owner, cx);
                ardia_telemetry::counts::count("history_time_machine_viewed");
                ui
            },
        );
        let saved = ui.read(cx);
        if &saved.profile != profile
            || saved.history.as_ref().map(Arc::as_ptr) != state.history_of(profile).map(Arc::as_ptr)
            || !Arc::ptr_eq(&saved.profiles, &state.profiles)
            || !Arc::ptr_eq(&saved.closed, &state.closed)
        {
            ui.update(cx, |ui, cx| ui.reload(state, profile, owner, cx));
        }
        Self(ui)
    }

    pub(crate) fn shows_snapshot(&self, cx: &App) -> bool {
        let ui = self.0.read(cx);
        ui.show_snapshot && ui.slice.is_some()
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render(
    session: TimelineSession,
    state: &BrowserState,
    host: Arc<dyn UiHost>,
    profile: &ProfileId,
    tab: &TabId,
    owner: &WindowId,
    tools: AnyElement,
    search: Entity<TextInput>,
    appearance: &SnapshotAppearance,
    p: Palette,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let ui = session.0;
    let now = ardia_state::store::now_ms();
    let current = ui.read(cx);
    let at_present = current
        .viewport
        .is_some_and(|(_, end)| end >= current.clock_at);
    if !current.dates.is_empty() && current.clock_at / 60_000 != now / 60_000 {
        ui.update(cx, |ui, cx| {
            ui.clock_at = now;
            let oldest = ui.model.activity.first().copied().unwrap_or(now);
            ui.graph.update(cx, |graph, _| {
                graph.set_history(oldest, now, ui.model.activity.clone());
            });
            if at_present {
                ui.slice = None;
            }
        });
    }
    if !ui.read(cx).dates.is_empty() && ui.read(cx).clock.is_none() {
        ui.update(cx, |ui, cx| {
            let wait = std::time::Duration::from_millis((60_000 - now.rem_euclid(60_000)) as u64);
            ui.clock = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |ui, cx| {
                    ui.clock = None;
                    cx.notify();
                });
            }));
        });
    }
    let graph = ui.read(cx).graph.clone();
    let reduce_motion = cx.reduce_motion();
    graph.update(cx, |graph, _| graph.advance_focus(window, reduce_motion));
    if !ui.read(cx).dates.is_empty() {
        ui.update(cx, |ui, cx| ui.sync_viewport(cx));
    }
    let query = search.read(cx).text().trim();
    if ui.read(cx).query != query {
        let query = query.to_owned();
        ui.update(cx, |ui, _| ui.set_query(&query));
    }
    let icons = &ui.read(cx).live_icons;
    if icons.tabs.as_ptr() != Arc::as_ptr(&state.tabs) || &icons.profile != profile {
        ui.update(cx, |ui, _| {
            ui.live_icons = Rc::new(LiveIcons::from(state, profile))
        });
    }
    let live_icons = ui.read(cx).live_icons.clone();
    let view = TimelineView {
        ui,
        host,
        profile: profile.clone(),
        tab: tab.clone(),
        window: owner.clone(),
        p,
        glass: appearance.look.glass,
        live_icons,
        search,
    };
    let ui = view.ui.read(cx);
    let slot = appearance.slot;
    let toolbar_gap = (appearance.toolbar_gap > 0.)
        .then(|| div().flex_none().h(px(appearance.toolbar_gap)).w_full());
    let Some(day) = ui.slice.clone() else {
        return div()
            .size_full()
            .flex()
            .flex_col()
            .children(toolbar_gap)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .bg(p.card)
                    .rounded_t(px(slot.top))
                    .rounded_b(px(slot.bottom))
                    .child(history_heading(None, tools, &p))
                    .child(super::shell::empty_state(
                        Icon::History,
                        "Your browsing history appears here",
                        &p,
                    ))
                    .when(!ui.query.is_empty(), |s| {
                        s.child(search_drawer(&view, window, cx))
                    }),
            )
            .into_any_element();
    };
    let playhead = ui.playhead;
    let selected = ui.selected.clone();
    let search_open = !ui.query.is_empty();
    let show_snapshot = ui.show_snapshot;
    let menu_at = ui.date_menu;
    let graph_slice = ui.graph_slice.clone().unwrap_or_else(|| day.clone());
    let graph = ui.graph.clone();
    let seek_ui = view.ui.clone();
    let seek = Rc::new(move |at: i64, cx: &mut App| {
        seek_ui.update(cx, |ui, cx| ui.seek(at, cx));
    });
    let inspect_view = view.clone();
    let inspect = Rc::new(move |id: String, cx: &mut App| inspect_view.inspect(id, cx));
    let visible = ui.viewport.unwrap_or((day.start, day.end));
    let look = appearance.look.surface();
    let toolbar = toolbar(&view, look, visible, playhead, &graph, cx);
    let (mut snapshot, caption) = if show_snapshot {
        let (rail, caption) = snapshot::render(
            &view,
            &day,
            playhead,
            selected.as_deref(),
            appearance,
            window,
            cx,
        );
        (Some(rail), caption)
    } else {
        (None, None)
    };
    let heading = history_heading(
        Some((
            &view,
            view.ui.read(cx).summary.as_str(),
            show_snapshot,
            crate::content::toolbar::tabs_toggle_icon(state, owner.as_str()),
        )),
        tools,
        &p,
    );
    let docked = show_snapshot && !appearance.floating;
    let content_corners = if docked {
        appearance.content_corners()
    } else if show_snapshot {
        gpui::Corners::all(Pixels::ZERO)
    } else {
        slot.native()
    };
    let details = selected
        .as_deref()
        .and_then(|id| day.lanes.iter().position(|lane| lane.id == id))
        .map(|index| details(&view, look, day.clone(), index, window, cx))
        .or_else(|| search_open.then(|| search_drawer(&view, window, cx)));
    let keys = view.clone();
    let dismiss = view.ui.clone();
    let timeline = history_timeline_graph::render(
        &graph_slice,
        playhead,
        selected.as_deref(),
        &graph,
        &p,
        seek,
        inspect,
        &|visit| view.icon(visit, &p),
        &|row, color, open| appearance.folder(&format!("timeline:{row}"), color, open),
        {
            let view = view.clone();
            Rc::new(move |id, url, _| view.open_page(id, url))
        },
        window,
        cx,
    );

    div()
        .id("history-time-machine")
        .debug_selector(|| "history-time-machine".into())
        .capture_key_down(move |event, window, cx| {
            if keys.search.read(cx).focus_handle(cx).is_focused(window)
                && matches!(event.keystroke.key.as_str(), "down" | "enter")
                && let Some(hit) = keys.ui.read(cx).hits.first().copied()
            {
                if event.keystroke.key == "enter" {
                    keys.ui.update(cx, |ui, cx| ui.open_search_hit(hit, cx));
                } else {
                    keys.ui.update(cx, |ui, cx| {
                        ui.selected = None;
                        ui.return_to_search = false;
                        ui.search_scroll
                            .set_offset(point(Pixels::ZERO, Pixels::ZERO));
                        cx.notify();
                    });
                    let focus = keys.ui.read(cx).first_result_focus.clone();
                    window.focus(&focus, cx);
                }
                cx.stop_propagation();
                return;
            }
            if event.keystroke.key == "escape" {
                let dismissed = dismiss.update(cx, |ui, cx| {
                    let removed = if ui.date_menu.take().is_some() {
                        true
                    } else {
                        if ui.selected.take().is_some() {
                            ui.return_to_search = false;
                            true
                        } else if !ui.query.is_empty() {
                            keys.search
                                .update(cx, |field, cx| field.set_text("", false, cx));
                            ui.set_query("");
                            true
                        } else {
                            false
                        }
                    };
                    if removed {
                        cx.notify();
                    }
                    removed
                });
                if dismissed {
                    cx.stop_propagation();
                }
            }
        })
        .relative()
        .size_full()
        .min_w_0()
        .min_h_0()
        .flex()
        .overflow_hidden()
        .text_color(p.text)
        .when(show_snapshot && appearance.floating, |root| {
            root.bg(p.card)
                .rounded_t(px(slot.top))
                .rounded_b(px(slot.bottom))
        })
        .when(appearance.top, |this| this.flex_col())
        .when(!appearance.trailing || appearance.top, |this| {
            this.children(snapshot.take())
        })
        .children(toolbar_gap)
        .child(
            div()
                .id("history-timeline-content")
                .debug_selector(|| "history-timeline-content".into())
                .relative()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .rounded_tl(content_corners.top_left)
                .rounded_tr(content_corners.top_right)
                .rounded_bl(content_corners.bottom_left)
                .rounded_br(content_corners.bottom_right)
                .when(docked || !show_snapshot, |page| page.bg(p.card))
                .children(caption)
                .child(heading)
                .child(toolbar)
                .child(timeline)
                .children(details)
                .when(docked, |page| {
                    page.child(crate::content::web_slot::backdrop_corner_cutout(
                        content_corners,
                    ))
                }),
        )
        .children(snapshot)
        .children(
            view.ui
                .read(cx)
                .feedback
                .clone()
                .filter(|feedback| feedback.read(cx).in_layout(state)),
        )
        .children(menu_at.map(|at| {
            day_menu(
                &view,
                view.ui.read(cx).dates.clone(),
                day_start(playhead),
                at,
            )
        }))
        .into_any_element()
}

impl TimelineView {
    fn folder_open(&self, key: &FolderKey, cx: &App) -> bool {
        self.ui.read(cx).graph.read(cx).folder_open(key)
    }

    fn toggle_folder(
        &self,
        key: FolderKey,
    ) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + use<> {
        let ui = self.ui.clone();
        move |_, _, cx| {
            let current = ui.read(cx);
            let Some(day) = current.slice.clone() else {
                return;
            };
            let at = current.playhead;
            let graph = current.graph.clone();
            graph.update(cx, |graph, cx| {
                graph.toggle_snapshot_folder(&key, &day, at);
                cx.notify();
            });
            cx.stop_propagation();
        }
    }

    fn inspect_snapshot(&self, id: String, cx: &mut App) {
        let ui = self.ui.read(cx);
        let at = ui.playhead;
        if let Some(day) = ui.slice.clone() {
            ui.graph.clone().update(cx, |graph, cx| {
                graph.focus_snapshot(&day, id.clone(), at);
                cx.notify();
            });
        }
        self.inspect(id, cx);
    }

    fn inspect(&self, id: String, cx: &mut App) {
        self.ui.update(cx, |ui, cx| {
            ui.graph.update(cx, |graph, cx| {
                if graph.clear_folder_selection() {
                    cx.notify();
                }
            });
            if ui.selected.as_ref() != Some(&id) {
                ui.selected = Some(id);
                ui.return_to_search = false;
                ardia_telemetry::counts::count("history_time_machine_tab_inspected");
                cx.notify();
            }
        });
    }

    fn open_page(&self, lane: &str, url: &str) {
        if url.is_empty() || ardia_state::omnibox::url::is_javascript_url(url) {
            return;
        }
        if let Some((id, generation)) = lane.strip_prefix("tab:").and_then(|s| s.rsplit_once(':')) {
            let state = self.host.store().snapshot();
            if let Some(tab) = state.tab(id)
                && Some(tab.profile_generation) == generation.parse::<u64>().ok()
                && tab.profile_id == self.profile
                && tab.url == url
            {
                crate::switch_tab::switch_to_tab(self.host.as_ref(), tab.id.clone());
                return;
            }
        }
        open_url(
            &self.host,
            &self.window,
            &self.tab,
            url,
            OpenMode::Foreground,
        );
    }

    fn close_drawer(&self, cx: &mut App) {
        self.search
            .update(cx, |field, cx| field.set_text("", false, cx));
        self.ui.update(cx, |ui, cx| {
            ui.set_query("");
            cx.notify();
        });
    }

    fn jump(&self, date: i64, cx: &mut App) {
        self.ui.update(cx, |ui, cx| {
            let stop = next_day_start(date).min(ui.clock_at);
            let points = &ui.model.activity;
            let first = points.partition_point(|&at| at < date);
            let last = points.partition_point(|&at| at < stop);
            let anchor = if first < last {
                points[first + (last - first) / 2]
            } else {
                date + (stop - date) / 2
            };
            let span = ui.viewport.map_or(DAY_MS, |(start, end)| end - start);
            if span == DAY_MS {
                ui.reset_range(date, next_day_start(date), cx);
            } else {
                ui.date_menu = None;
                ui.seek(anchor, cx);
            }
        });
    }

    fn icon(&self, visit: &Visit, palette: &Palette) -> Favicon {
        if visit.url.is_empty() {
            return Favicon::Glyph(Icon::Clock);
        }
        let recorded = favicon_of(&visit.url, visit.favicon.as_deref(), None, &visit.title);
        let host = self.host.as_ref();
        let mut resolved = resolve_page_favicon(recorded, &visit.url, host, &self.profile);
        if matches!(
            resolved,
            Favicon::Site(_) | Favicon::Letter(_) | Favicon::Glyph(_)
        ) && let Some(tab) = self.live_icons.by_url.get(&visit.url)
            && (tab.custom_icon.is_some() || tab.favicon != visit.favicon)
        {
            resolved = resolve_favicon(tab_favicon_of(tab), host, &self.profile);
        }
        for_surface(resolved, palette.dark, self.glass)
    }

    fn favicon(&self, visit: &Visit, size: f32, palette: &Palette) -> AnyElement {
        render_favicon(&self.icon(visit, palette), size, palette)
    }
}

fn summary((count, visits): (usize, usize)) -> String {
    let visit_word = if visits == 1 { "visit" } else { "visits" };
    if count == 0 {
        format!("{visits} {visit_word}")
    } else {
        format!(
            "{count} {} · {visits} {visit_word}",
            if count == 1 {
                "tab history"
            } else {
                "tab histories"
            }
        )
    }
}

const TIMELINE_LEADING: f32 = space::XXL;

fn history_heading(
    data: Option<(&TimelineView, &str, bool, Icon)>,
    tools: AnyElement,
    p: &Palette,
) -> AnyElement {
    let title = div()
        .flex()
        .items_center()
        .min_w_0()
        .gap(px(space::ML))
        .when_some(data, |title, (view, _, shown, icon)| {
            let ui = view.ui.clone();
            title.child(
                IconButton::new("timeline-snapshot", icon, p)
                    .selector("timeline-snapshot")
                    .square(TIMELINE_LEADING, 4.)
                    .glyph(13.)
                    .tooltip(
                        if shown {
                            "Hide tab snapshot"
                        } else {
                            "Show tab snapshot"
                        },
                        p,
                    )
                    .on_click(move |_, _, cx| {
                        ui.update(cx, |ui, cx| {
                            ui.show_snapshot = !ui.show_snapshot;
                            cx.notify();
                        })
                    }),
            )
        })
        .child(
            super::shell::page_title("Time machine", p)
                .min_w_0()
                .truncate(),
        );
    super::shell::page_toolbar()
        .pl(px(TIMELINE_LEADING))
        .justify_between()
        .child(
            div()
                .min_w_0()
                .child(title)
                .when_some(data, |heading, (_, summary, _, _)| {
                    heading.child(
                        div()
                            .mt(px(space::XXS))
                            .truncate()
                            .text_size(px(type_size::small()))
                            .text_color(p.text_secondary)
                            .child(summary.to_owned()),
                    )
                }),
        )
        .child(tools)
        .into_any_element()
}

fn toolbar(
    view: &TimelineView,
    look: &Look,
    visible: (i64, i64),
    playhead: i64,
    graph: &Entity<GraphState>,
    cx: &App,
) -> AnyElement {
    let p = &view.p;
    let ui = view.ui.read(cx);
    let events = &ui.model.activity;
    let previous = events
        .partition_point(|&event| event < playhead)
        .checked_sub(1)
        .map(|i| events[i]);
    let next = events
        .get(events.partition_point(|&event| event <= playhead))
        .copied();
    let previous_day = events
        .first()
        .copied()
        .map(|oldest| (playhead - DAY_MS).max(oldest))
        .filter(|&at| at < playhead);
    let next_day = (playhead + DAY_MS).min(ui.clock_at);
    let next_day = (next_day > playhead).then_some(next_day);
    let step = |id, glyph, label, target: Option<i64>| {
        let ui = view.ui.clone();
        clock_button(id, glyph, label, p)
            .disabled(target.is_none())
            .on_click(move |_, _, cx| {
                if let Some(at) = target {
                    ui.update(cx, |ui, cx| ui.seek(at, cx));
                }
            })
    };
    let zoom = |direction, id, glyph, label| {
        let graph = graph.clone();
        clock_button(id, glyph, label, p)
            .disabled(direction < 0 && visible.1 - visible.0 >= MAX_WINDOW)
            .on_click(move |_, _, cx| {
                graph.update(cx, |graph, cx| {
                    graph.zoom(direction);
                    ardia_telemetry::counts::count("history_time_machine_zoomed");
                    cx.notify();
                });
            })
    };
    let reset = |id: &'static str, label: &'static str, span: i64| {
        let ui = view.ui.clone();
        PushButton::new(id, label, p)
            .height(26.)
            .glass(look)
            .on_click(move |_, _, cx| {
                ui.update(cx, |ui, cx| {
                    let now = ardia_state::store::now_ms();
                    let oldest = ui.model.activity.first().copied().unwrap_or(now);
                    ui.clock_at = now;
                    ui.graph.update(cx, |graph, _| {
                        graph.set_history(oldest, now, ui.model.activity.clone())
                    });
                    ui.reset_range(now - span, now, cx);
                    if span == MAX_WINDOW {
                        ardia_telemetry::counts::count("history_time_machine_week_viewed");
                    }
                });
            })
    };
    let open = view.ui.clone();
    div()
        .flex()
        .flex_none()
        .flex_wrap()
        .items_center()
        .gap(px(8.))
        .pl(px(TIMELINE_LEADING))
        .pr(px(super::shell::PAGE_TOOLBAR_PAD_X))
        .pb(px(10.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(3.))
                .child(step(
                    "timeline-prev-day",
                    Icon::ChevronLeftDouble,
                    "Back 24 hours",
                    previous_day,
                ))
                .child(step(
                    "timeline-prev-event",
                    Icon::ChevronLeft,
                    "Previous event",
                    previous,
                ))
                .child(div().size(px(6.)).rounded_full().bg(p.destructive))
                .child(
                    div()
                        .mx(px(3.))
                        .text_size(px(type_size::small()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(if day_start(visible.0) != day_start(visible.1) {
                            date_label(playhead, "%a %H:%M")
                        } else {
                            time_label(playhead)
                        }),
                )
                .child(step(
                    "timeline-next-event",
                    Icon::ChevronRight,
                    "Next event",
                    next,
                ))
                .child(step(
                    "timeline-next-day",
                    Icon::ChevronRightDouble,
                    "Forward 24 hours",
                    next_day,
                )),
        )
        .child(div().flex_1())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(
                    PushButton::new("timeline-date", range_label(visible.0, visible.1), p)
                        .height(26.)
                        .glass(look)
                        .icon(Icon::ChevronDown)
                        .on_click(move |event, _, cx| {
                            open.update(cx, |ui, cx| {
                                ui.date_menu = ui
                                    .date_menu
                                    .is_none()
                                    .then(|| event.position() + point(px(-60.), px(16.)));
                                cx.notify();
                            });
                        }),
                )
                .child(reset("timeline-today", "Today", DAY_MS))
                .child(reset("timeline-this-week", "This week", MAX_WINDOW)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(2.))
                .child(zoom(-1, "timeline-zoom-out", Icon::Minus, "Zoom out"))
                .child(
                    div()
                        .min_w(px(39.))
                        .text_center()
                        .text_size(px(type_size::small()))
                        .text_color(p.text_secondary)
                        .child(span_label(visible.1 - visible.0)),
                )
                .child(zoom(1, "timeline-zoom-in", Icon::Plus, "Zoom in")),
        )
        .into_any_element()
}

fn day_menu(view: &TimelineView, dates: Rc<Vec<i64>>, date: i64, at: Point<Pixels>) -> AnyElement {
    let p = view.p;
    let rows = view.clone();
    let row_height = ardia_theme::layout::panel::ROW_HEIGHT;
    let height = dates.len().clamp(1, 9) as f32 * row_height;
    let key = SharedString::from(format!("timeline-day-choices:{}", view.tab));
    let scroll = owned_scroll_handle(key.clone(), view.window.as_str());
    let items = virtual_list(key.clone(), &scroll)
        .items(
            dates
                .iter()
                .map(|date| VirtualItem::new(date.to_string(), row_height)),
        )
        .scope(view.window.to_string())
        .viewport_hint(height)
        .render(|i, _| {
            let day = dates[i];
            let click = rows.clone();
            div()
                .h(px(row_height))
                .child(
                    MenuRow::new(
                        SharedString::from(format!("timeline-day-{day}")),
                        date_label(day, "%a, %b %-d, %Y"),
                        &p,
                    )
                    .checked(day == date)
                    .on_click(move |_, _, cx| click.jump(day, cx)),
                )
                .into_any_element()
        });
    let choices = div()
        .id(key)
        .h(px(height))
        .w_full()
        .overflow_y_scroll()
        .track_scroll(&scroll)
        .child(items);
    let panel = popover(
        "timeline-date-menu",
        crate::look::liquid_glass_available(),
        205.,
        &p,
    )
    .occlude()
    .child(choices);
    popup_layer(view, at, panel.into_any_element())
}

fn popup_layer(view: &TimelineView, at: Point<Pixels>, panel: AnyElement) -> AnyElement {
    let dismiss = view.ui.clone();
    super::shell::page_menu_layer("timeline-dismiss-menu", at, panel, move |cx| {
        dismiss.update(cx, |ui, cx| {
            ui.date_menu = None;
            cx.notify();
        });
        cx.stop_propagation();
    })
    .into_any_element()
}

fn drawer(view: &TimelineView, heading: AnyElement, content: AnyElement) -> AnyElement {
    let close = view.clone();
    div()
        .flex_none()
        .flex()
        .flex_col()
        .max_h(px(216.))
        .border_t(px(1.))
        .border_color(view.p.hairline)
        .px(px(space::L))
        .py(px(space::M))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(space::M))
                .child(div().flex_1().min_w_0().child(heading))
                .child(
                    clock_button(
                        "timeline-details-close",
                        Icon::XMark,
                        "Close drawer",
                        &view.p,
                    )
                    .on_click(move |_, _, cx| close.close_drawer(cx)),
                ),
        )
        .child(content)
        .into_any_element()
}

fn details(
    view: &TimelineView,
    look: &Look,
    slice: Rc<TimelineSlice>,
    index: usize,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let ui = view.ui.read(cx);
    let playhead = ui.playhead;
    let from_search = ui.return_to_search;
    let model = ui.model.clone();
    let lane = &slice.lanes[index];
    let p = &view.p;
    let visit = lane.visits.partition_point(|v| v.at <= playhead);
    let title = visit
        .checked_sub(1)
        .and_then(|i| lane.visits.get(i))
        .or_else(|| lane.visits.first())
        .map_or("Tab history", |v| v.title.as_str());
    let start = date_label(lane.start, "%b %-d, %H:%M");
    let timing = match lane.end {
        Some(end) if end == lane.start => start,
        Some(end) if day_start(end) == day_start(lane.start) => {
            format!("{start} – {}", time_label(end))
        }
        Some(end) => format!("{start} – {}", date_label(end, "%b %-d, %H:%M")),
        None => format!("{start} – now"),
    };
    let back = view.ui.clone();
    let header = div()
        .flex()
        .min_w_0()
        .items_center()
        .gap(px(space::M))
        .when(from_search, |s| {
            s.child(
                PushButton::new("timeline-back-to-search", "Back to search", p)
                    .icon(Icon::ChevronLeft)
                    .height(24.)
                    .glass(look)
                    .on_click(move |_, _, cx| {
                        back.update(cx, |ui, cx| {
                            ui.selected = None;
                            ui.return_to_search = false;
                            cx.notify();
                        });
                    }),
            )
        })
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .child(title.to_owned()),
        )
        .child(
            div()
                .id("history-timeline-details-range")
                .when(
                    !lane.opening_recorded || (lane.end.is_some() && lane.outcome.is_none()),
                    |el| {
                        el.tooltip(tooltip(
                            "Times reflect the available history for this tab".into(),
                            p,
                        ))
                    },
                )
                .min_w_0()
                .truncate()
                .text_size(px(type_size::small()))
                .text_color(p.text_secondary)
                .child(timing),
        );
    drawer(
        view,
        header.into_any_element(),
        visit_list::visit_list(view, model, slice, index, window, cx),
    )
}

fn search_drawer(view: &TimelineView, window: &mut Window, cx: &mut App) -> AnyElement {
    let ui = view.ui.read(cx);
    let hits = ui.hits.clone();
    let count = hits.len();
    let header = div().font_weight(FontWeight::SEMIBOLD).child(match count {
        0 => "No results".into(),
        1 => "1 result".into(),
        n => format!("{n} results"),
    });
    let content = if count == 0 {
        div().into_any_element()
    } else {
        let model = ui.model.clone();
        visit_list::dated_rows(
            view,
            visit_list::DatedRows {
                id: format!("history-timeline-search-results:{}", view.tab).into(),
                count,
                max_rows: 6,
                scroll: ui.search_scroll.clone(),
            },
            |i| hits[i].at,
            |i, window, cx| {
                let hit = hits[i];
                visit_line(view, &model.search_visit(hit), i, Some(hit), window, cx)
            },
            window,
            cx,
        )
    };
    drawer(view, header.into_any_element(), content)
}

fn detail_visit(
    view: &TimelineView,
    visit: &Visit,
    i: usize,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    visit_line(view, visit, i, None, window, cx)
}

fn visit_line(
    view: &TimelineView,
    visit: &Visit,
    i: usize,
    hit: Option<SearchHit>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let p = &view.p;
    let view = view.clone();
    let url = visit.url.clone();
    let can_open = !url.is_empty() && !ardia_state::omnibox::url::is_javascript_url(&url);
    let site = host_label(&url);
    let page = super::history::visit_label(
        view.favicon(visit, 16., p),
        visit.title.clone().into(),
        site.into(),
        p,
    );
    let row = ListRow::new(("history-timeline-visit-content", i), p)
        .height(29.)
        .child(
            div()
                .w(px(43.))
                .flex_none()
                .text_color(p.text_secondary)
                .text_size(px(type_size::small()))
                .child(time_label(visit.at)),
        )
        .child(page)
        .when_some(visit.duration_ms.filter(|&ms| ms > 0), |this, ms| {
            let elapsed = if ms < 1000 {
                "<1 s".to_owned()
            } else if ms < 60_000 {
                format!("{} s", ms / 1000)
            } else if ms < 3_600_000 {
                format!("{} min", ms / 60_000)
            } else {
                format!("{} h {} min", ms / 3_600_000, ms / 60_000 % 60)
            };
            this.child(
                div()
                    .id(("timeline-duration", i))
                    .flex_none()
                    .text_size(px(type_size::caption()))
                    .text_color(p.text_secondary)
                    .tooltip(tooltip("Recorded visit duration".into(), p))
                    .child(elapsed),
            )
        });
    if !can_open && hit.is_none() {
        return row.into_any_element();
    }
    let id = gpui::ElementId::from((
        if hit.is_some() {
            "history-search-result"
        } else {
            "history-timeline-visit"
        },
        i,
    ));
    let focus = if hit.is_some() && i == 0 {
        view.ui.read(cx).first_result_focus.clone()
    } else {
        keyboard_focus(&id, true, window, cx)
    };
    let source = hit.map(|hit| (hit, view.ui.read(cx).hits.clone()));
    keyboard_only(div().id(id), &focus)
        .a11y(
            if hit.is_some() {
                Role::Button
            } else {
                Role::Link
            },
            if visit.inferred_tab {
                format!("{}, inferred tab", visit.title)
            } else {
                visit.title.clone()
            },
        )
        .cursor_pointer()
        .on_click(move |event, _, cx| {
            if let Some((hit, source)) = &source {
                if Rc::ptr_eq(source, &view.ui.read(cx).hits) {
                    view.ui.update(cx, |ui, cx| ui.open_search_hit(*hit, cx));
                }
                return;
            }
            let m = event.modifiers();
            open_url(
                &view.host,
                &view.window,
                &view.tab,
                &url,
                open_mode_for(m.platform, m.shift, m.alt, false),
            );
        })
        .when(focus.is_focused(window), |el| el.bg(p.row_hover))
        .child(row)
        .into_any_element()
}
