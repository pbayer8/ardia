mod layouts;
#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use ardia_state::history::{History, HistoryEntry, HistoryGroup, HistoryTileFolder};
use ardia_state::omnibox::suggest::page_key;
use ardia_state::{BrowserState, ProfileId, TabId, WindowId};

use super::history_model::{day_start, next_day_start, query_words, search_text};

pub const DAY_MS: i64 = 86_400_000;
pub const MAX_WINDOW: i64 = 7 * DAY_MS;

#[derive(Clone, Debug)]
struct LooseVisit {
    at: i64,
    entry: usize,
    duration: Option<i64>,
    latest_end: i64,
}

#[derive(Clone, Copy)]
pub struct SearchHit {
    pub at: i64,
    source: HitSource,
}

#[derive(Clone, Copy)]
enum HitSource {
    Trace(usize, usize),
    Loose(usize),
}

#[derive(Clone, Debug, Default)]
pub struct Timeline {
    pub days: Vec<i64>,
    pub activity: Rc<Vec<i64>>,
    visit_times: Vec<i64>,
    opened: Vec<i64>,
    ended: Vec<i64>,
    loose: Vec<LooseVisit>,
    history: Option<Arc<History>>,
    traces: Vec<Trace>,
    placements: Vec<Vec<(i64, Option<Snapshot>)>>,
}

#[derive(Clone, Debug)]
pub struct TimelineSlice {
    pub start: i64,
    pub end: i64,
    pub observed_until: i64,
    pub lanes: Vec<Lane>,
}

#[derive(Clone, Debug)]
pub struct Lane {
    trace: Option<usize>,
    observed_until: i64,
    pub id: String,
    pub parent: Option<String>,
    pub start: i64,
    pub end: Option<i64>,
    pub outcome: Option<&'static str>,
    pub attributed: bool,
    pub reconstructed: bool,
    pub opening_recorded: bool,
    snapshots: Vec<(i64, Option<Snapshot>)>,
    pub sleeping: Vec<(i64, i64)>,
    pub unknown: Vec<(i64, i64)>,
    pub inferred: Vec<(i64, i64)>,
    pub visits: Vec<Visit>,
}

#[derive(Clone, Debug)]
pub struct Visit {
    pub observation: bool,
    pub inferred_tab: bool,
    pub at: i64,
    pub url: String,
    pub title: String,
    pub favicon: Option<String>,
    pub duration_ms: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub window: String,
    pub active: Option<bool>,
    pub in_window: bool,
    pub pinned: bool,
    pub tile: bool,
    pub tile_folder: Option<HistoryTileFolder>,
    pub groups: Vec<HistoryGroup>,
    pub grouped_at_visit: Option<bool>,
    pub order: Option<usize>,
    pub asleep: Option<bool>,
    pub inferred: bool,
}

fn loose_id(url: &str, at: i64) -> String {
    format!("visit:{}:{at}", page_key(url))
}

impl LooseVisit {
    fn page(&self, entry: &HistoryEntry) -> Visit {
        Visit {
            observation: false,
            inferred_tab: false,
            at: self.at,
            url: entry.url.clone(),
            title: title(&entry.title, &entry.url),
            favicon: entry.favicon.clone(),
            duration_ms: self.duration,
        }
    }
}

impl Lane {
    pub fn placements(&self) -> &[(i64, Option<Snapshot>)] {
        &self.snapshots
    }

    pub fn snapshot_at(&self, at: i64) -> Option<&Snapshot> {
        if at < self.start
            || at > self.observed_until
            || self.end.is_some_and(|end| {
                if self.outcome.is_some() {
                    at >= end
                } else {
                    at > end
                }
            })
        {
            return None;
        }
        let stop = self.snapshots.partition_point(|(since, _)| *since <= at);
        self.snapshots.get(stop.checked_sub(1)?)?.1.as_ref()
    }
}

#[derive(Clone, Debug)]
struct TraceVisit {
    page: Visit,
    chromium_navigation: bool,
    saved_chromium_page: bool,
    snapshot: Option<Snapshot>,
}

#[derive(Clone, Debug)]
struct Trace {
    id: String,
    parent: Option<String>,
    opened: i64,
    end: Option<i64>,
    outcome: Option<&'static str>,
    reconstructed: bool,
    opening_recorded: bool,
    visits: Vec<TraceVisit>,
    moves: Vec<(i64, Option<Snapshot>)>,
}

fn snapshot(placement: &ardia_state::history::TabPlacement, window: &WindowId) -> Snapshot {
    Snapshot {
        window: placement.window.to_string(),
        active: placement.active,
        asleep: placement.asleep,
        inferred: false,
        in_window: &placement.window == window,
        pinned: placement.pinned,
        tile: placement.tile,
        tile_folder: placement.tile_folder.clone(),
        groups: placement.groups.clone(),
        grouped_at_visit: None,
        order: placement.order,
    }
}

fn trace_id(tab: &TabId, generation: u64) -> String {
    format!("tab:{tab}:{generation}")
}

fn title(title: &str, url: &str) -> String {
    if title.trim().is_empty() {
        url.to_owned()
    } else {
        ardia_state::tabs::single_line(title)
    }
}

fn visit_times(entry: &HistoryEntry) -> impl Iterator<Item = i64> + '_ {
    entry
        .visit_times
        .iter()
        .copied()
        .chain((!entry.visit_times.contains(&entry.last_visit)).then_some(entry.last_visit))
}

fn index_day(days: &mut BTreeMap<i64, i64>, at: i64, now: i64) {
    if at <= 0 || at > now {
        return;
    }
    if let Some((_, end)) = days.range(..=at).next_back()
        && at < *end
    {
        return;
    }
    let date = day_start(at);
    days.insert(date, next_day_start(date));
}

impl Timeline {
    pub fn build(state: &BrowserState, profile: &ProfileId, window: &WindowId, now: i64) -> Self {
        let mut timeline = Self::default();
        if profile.is_incognito() {
            return timeline;
        }
        let Some(history) = state.history_of(profile) else {
            return timeline;
        };
        timeline.history = Some(Arc::clone(history));
        let mut days = BTreeMap::new();
        let mut attributed = HashMap::<String, HashSet<i64>>::new();
        let mut durations = HashMap::<(String, i64), i64>::new();
        for at in history.entries().flat_map(visit_times) {
            index_day(&mut days, at, now);
        }

        let mut traces: HashMap<(TabId, u64, Option<i64>), Trace> = HashMap::new();
        let mut latest_generation = HashMap::<TabId, u64>::new();
        for (page, visit) in history
            .tab_visits()
            .filter(|(_, v)| &v.profile == profile && v.at <= now)
        {
            if !visit.observation {
                attributed
                    .entry(page_key(&visit.url))
                    .or_default()
                    .insert(visit.at);
            }
            let latest = latest_generation.entry(visit.tab.clone()).or_default();
            *latest = (*latest).max(visit.generation);
            let archived_snapshot = visit
                .observation
                .then(|| visit.ended.map(|(end, _)| end))
                .flatten()
                .filter(|at| *at == visit.at);
            let trace = traces
                .entry((visit.tab.clone(), visit.generation, archived_snapshot))
                .or_insert_with(|| Trace {
                    id: archived_snapshot.map_or_else(
                        || trace_id(&visit.tab, visit.generation),
                        |at| format!("saved:{}:{at}", visit.tab),
                    ),
                    parent: visit
                        .opener
                        .as_ref()
                        .map(|(id, generation)| trace_id(id, *generation)),
                    reconstructed: false,
                    opening_recorded: (!visit.observation || page.is_some())
                        && visit.opening_recorded,
                    opened: if !visit.observation || page.is_some() {
                        visit.opened_at.min(visit.at)
                    } else {
                        visit.at
                    },
                    end: None,
                    outcome: None,
                    visits: Vec::new(),
                    moves: Vec::new(),
                });
            trace.visits.push(TraceVisit {
                saved_chromium_page: visit.observation
                    && page.is_some()
                    && visit.opening_recorded
                    && visit.engine == ardia_state::model::PageEngine::Chromium,
                chromium_navigation: !visit.observation
                    && visit.engine == ardia_state::model::PageEngine::Chromium,
                page: Visit {
                    observation: visit.observation,
                    inferred_tab: false,
                    at: visit.at,
                    url: visit.url.clone(),
                    title: title(&visit.title, &visit.url),
                    favicon: visit
                        .favicon
                        .clone()
                        .or_else(|| page.and_then(|p| p.favicon.clone())),
                    duration_ms: None,
                },
                snapshot: Some(snapshot(&visit.placement, window)),
            });
            trace
                .moves
                .extend(visit.moves.iter().enumerate().map(|(i, (at, placement))| {
                    let state = match placement {
                        Some(observed) => Some(snapshot(observed, window)),
                        None => visit.restart_placements(i).map(|(left, right)| {
                            layouts::between(&snapshot(left, window), &snapshot(right, window))
                        }),
                    };
                    (*at, state)
                }));
            if let Some((at, outcome)) = visit.ended {
                trace.end = Some(at);
                trace.outcome = outcome;
            }
        }

        let mut endings = HashMap::<TabId, (i64, &'static str)>::new();
        for (list, outcome) in [
            (&state.closed.tabs, "Closed"),
            (&state.closed.cleaned_tabs, "Archived"),
        ] {
            for entry in list
                .iter()
                .filter(|entry| &entry.tab.profile_id == profile && !entry.pinned_tile)
            {
                if let Some(id) = entry.tab_id.as_ref() {
                    keep_end(&mut endings, id, entry.closed_at, outcome);
                }
            }
        }
        for closed in &state.closed.windows {
            for tab in closed
                .tabs
                .iter()
                .filter(|tab| &tab.snapshot.profile_id == profile)
            {
                if let Some(id) = tab.tab_id.as_ref() {
                    keep_end(&mut endings, id, closed.closed_at, "Closed");
                }
            }
        }
        for group in state
            .closed
            .groups
            .iter()
            .chain(&state.closed.deleted_groups)
        {
            for (id, snapshot) in group.tab_ids.iter().flatten().zip(&group.tabs) {
                if &snapshot.profile_id == profile
                    && let Some((trace, _)) = latest_generation.get_key_value(id.as_str())
                {
                    keep_end(&mut endings, trace, group.closed_at, "Closed");
                }
            }
        }
        timeline.traces = traces
            .into_iter()
            .map(|((id, generation, _), mut trace)| {
                trace.visits.sort_by_key(|visit| visit.page.at);
                trace
                    .visits
                    .dedup_by(|a, b| a.page.at == b.page.at && a.page.url == b.page.url);
                let last_page = trace.visits.last().expect("a trace has a visit").page.at;
                let last = trace
                    .moves
                    .iter()
                    .filter(|(at, state)| *at <= now && state.as_ref().is_some_and(|s| !s.inferred))
                    .map(|(at, _)| *at)
                    .max()
                    .unwrap_or(last_page)
                    .max(last_page);
                let live = state.tab(id.as_str());
                if trace.end.is_none()
                    && !live.is_some_and(|tab| {
                        &tab.profile_id == profile && tab.profile_generation == generation
                    })
                {
                    let (end, outcome) = endings
                        .get(&id)
                        .filter(|(at, _)| {
                            live.is_none()
                                && latest_generation.get(&id) == Some(&generation)
                                && (last..=now).contains(at)
                        })
                        .map_or((last, None), |(at, outcome)| (*at, Some(*outcome)));
                    trace.end = Some(end);
                    trace.outcome = outcome;
                    index_day(&mut days, end, now);
                }
                trace
            })
            .collect();
        let owner = state.exclusive_timeline_history(profile).then_some(profile);
        let sources: HashMap<_, _> = history
            .chromium_visits(owner)
            .filter_map(|(_, v)| Some((v.id, (v.tab?, v.window, v.at))))
            .collect();
        let mut recorded = HashMap::<String, Vec<(i64, usize, usize)>>::new();
        for (lane, trace) in timeline.traces.iter().enumerate() {
            for (index, visit) in trace
                .visits
                .iter()
                .enumerate()
                .filter(|(_, v)| v.chromium_navigation)
            {
                recorded.entry(visit.page.url.clone()).or_default().push((
                    visit.page.at,
                    lane,
                    index,
                ));
            }
        }
        for visits in recorded.values_mut() {
            visits.sort_unstable();
        }
        let mut candidates = Vec::new();
        for (_, v) in history.chromium_visits(owner) {
            let Some(visits) = recorded.get(&v.url) else {
                continue;
            };
            let first = visits.partition_point(|(at, _, _)| *at < v.at.saturating_sub(1000));
            let last = visits.partition_point(|(at, _, _)| *at <= v.at.saturating_add(1000));
            if let [(at, lane, index)] = &visits[first..last] {
                candidates.push((
                    v.at.abs_diff(*at),
                    v.id,
                    *lane,
                    *index,
                    v.tab,
                    v.window,
                    v.duration,
                ));
            }
        }
        candidates.sort_unstable();
        let mut possible = HashMap::new();
        for (_, _, lane, index, tab, win, _) in &candidates {
            let key = (*tab, *win);
            let identity = possible.entry((*lane, *index)).or_insert(Some(key));
            if *identity != Some(key) {
                *identity = None;
            }
        }
        let mut matched_visits = HashSet::new();
        let mut matched_rows = HashSet::new();
        let mut bindings = HashMap::<(i64, Option<i64>), Option<usize>>::new();
        let mut anchors = HashMap::<(i64, Option<i64>), (i64, i64)>::new();
        for (_, row, lane, index, tab, win, duration) in candidates {
            if possible.get(&(lane, index)) != Some(&Some((tab, win)))
                || !matched_visits.insert((lane, index))
            {
                continue;
            }
            matched_rows.insert(row);
            timeline.traces[lane].visits[index].page.duration_ms =
                (duration > 0).then_some(duration);
            if let Some(tab) = tab {
                let at = sources[&row].2;
                let range = anchors.entry((tab, win)).or_insert((at, at));
                range.0 = range.0.min(at);
                range.1 = range.1.max(at);
                let target = bindings.entry((tab, win)).or_insert(Some(lane));
                if *target != Some(lane) {
                    *target = None;
                }
            }
        }
        let mut seeds: Vec<_> = timeline
            .traces
            .iter()
            .enumerate()
            .filter_map(|(index, lane)| {
                let saved = lane.visits.iter().find(|v| v.saved_chromium_page)?;
                Some((lane.opened, index, saved.page.at, saved.page.url.as_str()))
            })
            .collect();
        seeds.sort_unstable();
        if !seeds.is_empty() {
            let mut stored = HashMap::<_, Vec<_>>::new();
            for (_, v) in history.chromium_visits(owner) {
                if let Some(tab) = v.tab {
                    stored.entry((tab, v.window)).or_default().push(v);
                }
            }
            let mut choices = HashMap::<_, Vec<_>>::new();
            let mut seed_counts = HashMap::<usize, usize>::new();
            for (key, mut rows) in stored {
                if bindings.contains_key(&key) {
                    continue;
                }
                rows.sort_unstable_by_key(|v| (v.at, v.id));
                let first = rows[0].at;
                let before =
                    seeds.partition_point(|(opened, ..)| *opened < first.saturating_sub(1000));
                let after = seeds.partition_point(|(opened, ..)| *opened <= first);
                for &(_, index, observed, url) in &seeds[before..after] {
                    let count = rows.partition_point(|v| v.at <= observed);
                    if count > 0 && rows[count - 1].url == url {
                        choices
                            .entry(key)
                            .or_default()
                            .push((index, first, rows[count - 1].at));
                        *seed_counts.entry(index).or_default() += 1;
                    }
                }
            }
            for (key, lanes) in choices {
                if let [(index, first, last)] = lanes.as_slice()
                    && seed_counts.get(index) == Some(&1)
                {
                    bindings.insert(key, Some(*index));
                    anchors.insert(key, (*first, *last));
                }
            }
        }
        let gaps: Vec<_> = history
            .layout_snapshots(profile)
            .filter(|s| s.tabs.is_empty())
            .map(|s| s.at)
            .collect();
        anchors.retain(|key, (first, last)| {
            !gaps.iter().any(|at| *first < *at && *at <= *last)
                && bindings.get(key).copied().flatten().is_some_and(|i| {
                    !timeline.traces[i].moves.iter().any(|(at, p)| {
                        *first < *at && *at <= *last && p.as_ref().is_none_or(|s| s.inferred)
                    })
                })
        });
        let binding_at = |key: &(i64, Option<i64>), at: i64| {
            anchors
                .get(key)
                .filter(|(first, last)| (*first..=*last).contains(&at))
                .and_then(|_| bindings.get(key).copied().flatten())
        };
        let mut recovered = HashMap::<(i64, Option<i64>), Trace>::new();
        let first_native_snapshot: Vec<_> = timeline
            .traces
            .iter()
            .map(|trace| {
                trace
                    .visits
                    .iter()
                    .find(|v| v.snapshot.is_some())
                    .map(|v| v.page.at)
            })
            .collect();
        for (page, v) in history.chromium_visits(owner).filter(|(_, v)| v.at <= now) {
            if matched_rows.contains(&v.id) {
                attributed.entry(v.page.clone()).or_default().insert(v.at);
                continue;
            }
            let until = v.at.saturating_add(v.duration).min(now);
            let Some(tab) = v.tab else {
                if v.duration > 0 {
                    durations.insert((v.page.clone(), v.at), v.duration);
                }
                continue;
            };
            attributed.entry(v.page.clone()).or_default().insert(v.at);
            let mut recovered_page = Visit {
                observation: false,
                inferred_tab: false,
                at: v.at,
                url: v.url.clone(),
                title: title(&page.title, &v.url),
                favicon: page.favicon.clone(),
                duration_ms: (v.duration > 0).then_some(v.duration),
            };
            let recovered_snapshot = || Snapshot {
                window: format!("chromium:{}", v.window.unwrap_or(-1)),
                grouped_at_visit: v.grouped_at_visit,
                ..Default::default()
            };
            if let Some(index) = binding_at(&(tab, v.window), v.at) {
                let live = &mut timeline.traces[index];
                if live.opened <= v.at && live.end.is_none_or(|end| v.at <= end) {
                    recovered_page.inferred_tab = true;
                    live.visits.push(TraceVisit {
                        page: recovered_page,
                        snapshot: first_native_snapshot[index]
                            .is_none_or(|at| v.at < at)
                            .then(recovered_snapshot),
                        chromium_navigation: false,
                        saved_chromium_page: false,
                    });
                    continue;
                }
            }
            let id_for =
                |tab: i64, win: Option<i64>| format!("chromium:{}:{tab}", win.unwrap_or(-1));
            let trace = recovered.entry((tab, v.window)).or_insert_with(|| Trace {
                id: id_for(tab, v.window),
                parent: None,
                opened: v.at,
                end: Some(until),
                outcome: None,
                reconstructed: true,
                opening_recorded: false,
                visits: Vec::new(),
                moves: Vec::new(),
            });
            if v.at <= trace.opened {
                trace.opened = v.at;
                trace.parent = v
                    .opener
                    .and_then(|opener| sources.get(&opener))
                    .filter(|(other, win, at)| (*other, *win) != (tab, v.window) && *at <= v.at)
                    .map(|(other, win, at)| {
                        binding_at(&(*other, *win), *at).map_or_else(
                            || id_for(*other, *win),
                            |index| timeline.traces[index].id.clone(),
                        )
                    });
            }
            trace.visits.push(TraceVisit {
                page: recovered_page,
                chromium_navigation: false,
                saved_chromium_page: false,
                snapshot: Some(recovered_snapshot()),
            });
        }
        for trace in &mut timeline.traces {
            trace.visits.sort_by_key(|v| v.page.at);
            if trace
                .visits
                .first()
                .is_some_and(|first| first.page.observation && trace.opened < first.page.at)
            {
                trace.visits.insert(
                    0,
                    TraceVisit {
                        page: Visit {
                            observation: true,
                            inferred_tab: false,
                            at: trace.opened,
                            title: if trace.opening_recorded {
                                "Tab opened"
                            } else {
                                "Tab first seen"
                            }
                            .into(),
                            url: String::new(),
                            favicon: None,
                            duration_ms: None,
                        },
                        chromium_navigation: false,
                        saved_chromium_page: false,
                        snapshot: None,
                    },
                );
            }
        }
        for mut trace in recovered.into_values() {
            trace.visits.sort_by_key(|v| v.page.at);
            let last = &trace.visits.last().expect("a trace has a visit").page;
            trace.end = Some(
                last.at
                    .saturating_add(last.duration_ms.unwrap_or(0))
                    .min(now),
            );
            trace.moves.extend(
                gaps.iter()
                    .copied()
                    .filter(|&at| trace.opened < at && trace.end.is_some_and(|end| at <= end))
                    .map(|at| (at, None)),
            );
            timeline.traces.push(trace);
        }
        layouts::apply(&mut timeline, history, state, profile, window);
        let mut spans: Vec<_> = timeline
            .traces
            .iter()
            .map(|trace| (trace.opened, trace.end.unwrap_or(now)))
            .collect();
        spans.sort_unstable();
        let mut covered = 0;
        for (start, end) in spans {
            if end < covered {
                continue;
            }
            let mut date = day_start(start.max(covered));
            while date <= end {
                let next = next_day_start(date);
                if next <= date {
                    break;
                }
                days.insert(date, next);
                covered = next;
                date = next;
            }
        }
        timeline.days = days.into_keys().rev().collect();
        let mut activity = Vec::new();
        for trace in &mut timeline.traces {
            timeline.opened.push(trace.opened);
            activity.push(trace.opened);
            if let Some(end) = trace.end {
                timeline.ended.push(end);
                if trace.outcome.is_some() {
                    activity.push(end);
                }
            }
            let mut prior_page = None;
            let mut prior_placement = None;
            for visit in &trace.visits {
                let page = &visit.page;
                if !page.observation {
                    timeline.visit_times.push(page.at);
                }
                if !page.observation || prior_page != Some(&page.url) {
                    activity.push(page.at);
                }
                if let Some(s) = &visit.snapshot {
                    if prior_placement != Some(s) {
                        activity.push(page.at);
                    }
                    prior_placement = Some(s);
                }
                prior_page = Some(&page.url);
            }
            activity.extend(trace.moves.iter().filter_map(|(at, placement)| {
                placement.as_ref().filter(|p| !p.inferred).map(|_| *at)
            }));
            let mut placements = std::mem::take(&mut trace.moves);
            placements.extend(
                trace
                    .visits
                    .iter_mut()
                    .filter_map(|v| v.snapshot.take().map(|s| (v.page.at, Some(s)))),
            );
            placements.sort_by_key(|(at, state)| (*at, state.is_some()));
            placements.dedup_by(|later, earlier| later.1 == earlier.1);
            timeline.placements.push(placements);
        }
        timeline.opened.sort_unstable();
        timeline.ended.sort_unstable();
        if let Some(profile) = owner {
            for (page, at) in history.chromium_navigation_times(profile, now) {
                if !durations.contains_key(&(page.to_owned(), at)) {
                    attributed.entry(page.to_owned()).or_default().insert(at);
                }
            }
        }
        for (entry, page) in history.entries().enumerate() {
            let key = page_key(&page.url);
            let seen = attributed.get(&key);
            let mut times: Vec<_> = visit_times(page)
                .filter(|&at| at > 0 && at <= now && !seen.is_some_and(|s| s.contains(&at)))
                .collect();
            times.sort_unstable();
            times.dedup();
            for at in times {
                timeline.visit_times.push(at);
                activity.push(at);
                timeline.loose.push(LooseVisit {
                    at,
                    entry,
                    duration: durations.get(&(key.clone(), at)).copied(),
                    latest_end: at,
                });
            }
        }
        timeline.loose.sort_unstable_by_key(|v| v.at);
        let mut latest = i64::MIN;
        for v in &mut timeline.loose {
            latest = latest.max(v.at.saturating_add(v.duration.unwrap_or(0).max(0)));
            v.latest_end = latest;
        }
        timeline.visit_times.sort_unstable();
        activity.retain(|&at| at > 0 && at <= now);
        activity.sort_unstable();
        activity.dedup();
        timeline.activity = Rc::new(activity);
        timeline
    }

    pub fn search(&self, query: &str) -> Vec<SearchHit> {
        let words = query_words(query);
        if words.is_empty() {
            return Vec::new();
        }
        let matches = |title: &str, url: &str| {
            let text = search_text(&[title, url]);
            words.iter().all(|word| text.contains(word.as_str()))
        };
        let mut hits = Vec::new();
        for (i, trace) in self.traces.iter().enumerate() {
            let mut last = None;
            for (j, v) in trace.visits.iter().enumerate() {
                let page = &v.page;
                if page.url.is_empty() {
                    continue;
                }
                let same_page = last == Some((&page.url, &page.title));
                last = Some((&page.url, &page.title));
                if !(same_page && page.observation) && matches(&page.title, &page.url) {
                    hits.push(SearchHit {
                        at: page.at,
                        source: HitSource::Trace(i, j),
                    });
                }
            }
        }
        if let Some(history) = self.history.as_ref() {
            let matched: Vec<_> = history
                .entries()
                .map(|e| matches(&e.title, &e.url))
                .collect();
            for (i, v) in self.loose.iter().enumerate() {
                if matched[v.entry] {
                    hits.push(SearchHit {
                        at: v.at,
                        source: HitSource::Loose(i),
                    });
                }
            }
        }
        hits.sort_by_key(|v| std::cmp::Reverse(v.at));
        hits
    }

    pub fn search_visit(&self, hit: SearchHit) -> Cow<'_, Visit> {
        match hit.source {
            HitSource::Trace(i, j) => Cow::Borrowed(&self.traces[i].visits[j].page),
            HitSource::Loose(i) => {
                let loose = &self.loose[i];
                let entry = self
                    .history
                    .as_ref()
                    .and_then(|h| h.entry_at(loose.entry))
                    .expect("a loose visit belongs to the indexed history");
                Cow::Owned(loose.page(entry))
            }
        }
    }

    pub fn search_lane(&self, hit: SearchHit) -> String {
        match hit.source {
            HitSource::Trace(i, _) => self.traces[i].id.clone(),
            HitSource::Loose(_) => loose_id(&self.search_visit(hit).url, hit.at),
        }
    }

    pub fn counts(&self, start: i64, end: i64) -> (usize, usize) {
        let tabs = self
            .opened
            .partition_point(|&at| at <= end)
            .saturating_sub(self.ended.partition_point(|&at| at < start));
        let visits = self.visit_times.partition_point(|&at| at <= end)
            - self.visit_times.partition_point(|&at| at < start);
        (tabs, visits)
    }

    pub fn visit_count(&self, lane: &Lane) -> usize {
        lane.trace
            .map_or(lane.visits.len(), |i| self.traces[i].visits.len())
    }

    pub fn visit<'a>(&'a self, lane: &'a Lane, index: usize) -> &'a Visit {
        match lane.trace {
            Some(i) => &self.traces[i].visits[index].page,
            None => &lane.visits[index],
        }
    }

    pub fn slice(&self, start: i64, end: i64, now: i64) -> TimelineSlice {
        let observed_until = end.min(now);
        let limit = observed_until.saturating_add(1);
        let mut lanes = Vec::new();
        for (index, trace) in self.traces.iter().enumerate() {
            if trace.end.is_some_and(|at| at < start) || trace.opened >= limit {
                continue;
            }
            let first = trace.visits.partition_point(|visit| visit.page.at < start);
            let stop = trace.visits.partition_point(|visit| visit.page.at < limit);
            if stop == 0 {
                continue;
            }
            let from = if trace
                .visits
                .get(first)
                .is_some_and(|visit| visit.page.at == start)
            {
                first
            } else {
                first.saturating_sub(1)
            };
            let placements = &self.placements[index];
            let first_placement = placements.partition_point(|(at, _)| *at <= start);
            let last_placement = placements.partition_point(|(at, _)| *at < limit);
            let snapshots = placements[first_placement.saturating_sub(1)..last_placement].to_vec();
            lanes.push(Lane {
                trace: Some(index),
                observed_until,
                id: trace.id.clone(),
                parent: trace.parent.clone(),
                start: trace.opened,
                end: trace.end.filter(|end| *end <= now),
                outcome: trace
                    .outcome
                    .filter(|_| trace.end.is_some_and(|end| end <= now)),
                reconstructed: trace.reconstructed,
                opening_recorded: trace.opening_recorded,
                sleeping: state_ranges(
                    &snapshots,
                    start.max(trace.opened),
                    observed_until.min(trace.end.unwrap_or(now)),
                    |s| s.is_some_and(|s| s.asleep == Some(true)),
                ),
                unknown: state_ranges(
                    &snapshots,
                    start.max(trace.opened),
                    observed_until.min(trace.end.unwrap_or(now)),
                    |s| s.is_none(),
                ),
                inferred: state_ranges(
                    &snapshots,
                    trace.opened,
                    observed_until.min(trace.end.unwrap_or(now)),
                    |s| s.is_some_and(|s| s.inferred),
                ),
                snapshots,
                attributed: true,
                visits: trace.visits[from..stop]
                    .iter()
                    .map(|visit| visit.page.clone())
                    .collect(),
            });
        }
        lanes.sort_by(|a, b| a.start.cmp(&b.start).then(a.id.cmp(&b.id)));

        if let Some(history) = &self.history {
            let first = self.loose.partition_point(|v| v.latest_end < start);
            let stop = self.loose.partition_point(|v| v.at < limit);
            for visit in &self.loose[first.min(stop)..stop] {
                let until = visit
                    .at
                    .saturating_add(visit.duration.unwrap_or(0).max(0))
                    .min(now);
                if until < start {
                    continue;
                }
                let Some(entry) = history.entry_at(visit.entry) else {
                    continue;
                };
                lanes.push(Lane {
                    trace: None,
                    observed_until,
                    id: loose_id(&entry.url, visit.at),
                    parent: None,
                    start: visit.at,
                    end: Some(until),
                    outcome: None,
                    attributed: false,
                    reconstructed: false,
                    opening_recorded: false,
                    snapshots: Vec::new(),
                    sleeping: Vec::new(),
                    unknown: Vec::new(),
                    inferred: Vec::new(),
                    visits: vec![visit.page(entry)],
                });
            }
        }
        TimelineSlice {
            start,
            end,
            observed_until,
            lanes,
        }
    }
}

fn keep_end(
    endings: &mut HashMap<TabId, (i64, &'static str)>,
    id: &TabId,
    at: i64,
    outcome: &'static str,
) {
    let end = endings.entry(id.clone()).or_insert((at, outcome));
    if at > end.0 {
        *end = (at, outcome);
    }
}

fn state_ranges(
    snapshots: &[(i64, Option<Snapshot>)],
    start: i64,
    end: i64,
    matches: impl Fn(Option<&Snapshot>) -> bool,
) -> Vec<(i64, i64)> {
    let mut ranges: Vec<(i64, i64)> = Vec::new();
    for (index, (since, state)) in snapshots.iter().enumerate() {
        if !matches(state.as_ref()) {
            continue;
        }
        let from = start.max(*since);
        let to = end.min(snapshots.get(index + 1).map_or(end, |next| next.0));
        if from < to {
            if let Some(last) = ranges.last_mut().filter(|last| last.1 == from) {
                last.1 = to;
            } else {
                ranges.push((from, to));
            }
        }
    }
    ranges
}
