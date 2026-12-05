use super::*;
use ardia_state::history::{HistoryLayoutTab, TabVisit};

struct Point {
    at: i64,
    row: HistoryLayoutTab,
}

impl Point {
    fn from_journal(visit: &TabVisit, epoch_known: bool, pin_home: Option<String>) -> Self {
        Self {
            at: visit.at,
            row: HistoryLayoutTab {
                tab: visit.tab.clone(),
                generation: visit.generation,
                profile_since: epoch_known.then_some(visit.opened_at),
                created_at: None,
                url: visit.url.clone(),
                title: visit.title.clone(),
                pin_home,
                placement: visit.placement.clone(),
            },
        }
    }
}

#[derive(Clone, Copy)]
struct NativeCoverage {
    index: usize,
    from: i64,
}

struct Run {
    tab: TabId,
    points: Vec<Point>,
    native: Option<NativeCoverage>,
}

fn origin(url: &str) -> Option<&str> {
    let (scheme, tail) = url.split_once("://")?;
    if !matches!(scheme, "https" | "http") {
        return None;
    }
    let host = tail.split(['/', '?', '#']).next()?;
    if host.is_empty() || host.contains(['@', '\\']) {
        return None;
    }
    Some(&url[..scheme.len() + 3 + host.len()])
}

fn between(left: &Snapshot, right: &Snapshot) -> Snapshot {
    let mut state = left.clone();
    state.inferred = true;
    state.active = None;
    state.asleep = None;
    if left.window != right.window {
        state.window.clear();
        state.in_window = false;
        state.order = None;
    }
    state.pinned = left.pinned && right.pinned;
    state.tile = left.tile && right.tile;
    if !state.tile || left.tile_folder != right.tile_folder {
        state.tile_folder = None;
    }
    state.groups.truncate(
        left.groups
            .iter()
            .zip(&right.groups)
            .take_while(|(l, r)| l.id == r.id && l.name == r.name)
            .count(),
    );
    for (group, other) in state.groups.iter_mut().zip(&right.groups) {
        if group.collapsed != other.collapsed {
            group.collapsed = None;
        }
        if group.color != other.color {
            group.color = None;
        }
        group.pinned &= other.pinned;
    }
    state
}

fn render_observation(point: &Point, window: &WindowId) -> TraceVisit {
    let tab = &point.row;
    TraceVisit {
        page: Visit {
            at: point.at,
            observation: true,
            inferred_tab: false,
            url: tab.url.clone(),
            title: if tab.title.is_empty() && tab.url.is_empty() {
                "Saved tab".into()
            } else {
                title(&tab.title, &tab.url)
            },
            duration_ms: None,
            favicon: None,
        },
        snapshot: Some(snapshot(&tab.placement, window)),
        saved_chromium_page: false,
        chromium_navigation: false,
    }
}

impl Run {
    fn start(&self) -> i64 {
        self.points[0].at
    }

    fn end(&self) -> i64 {
        self.points.last().unwrap().at
    }

    fn same_epoch(&self, visit: &TabVisit, epoch_known: bool) -> bool {
        self.points.iter().all(|p| {
            (!epoch_known || p.row.profile_since.is_none_or(|at| at == visit.opened_at))
                && (!visit.opening_recorded
                    || p.row.created_at.is_none_or(|at| at == visit.opened_at))
        })
    }

    fn brackets(&self, at: i64) -> Option<(&HistoryLayoutTab, &HistoryLayoutTab)> {
        let index = self.points.partition_point(|p| p.at < at);
        let next = self.points.get(index)?;
        let prev = if next.at == at {
            next
        } else {
            self.points.get(index.checked_sub(1)?)?
        };
        Some((&prev.row, &next.row))
    }

    fn join(&self, trace: &mut Trace, window: &WindowId) {
        if self.start() < trace.opened {
            trace.opening_recorded = false;
            trace.opened = self.start();
        }
        for point in &self.points {
            if self.native.is_some_and(|native| point.at >= native.from) {
                break;
            }
            trace.visits.push(render_observation(point, window));
        }
        for pair in self.points.windows(2) {
            let from = pair[0].at;
            let to = pair[1].at;
            if self.native.is_some_and(|native| to > native.from) {
                break;
            }
            if from + 1 >= to {
                continue;
            }
            trace.moves.push((
                from + 1,
                Some(between(
                    &snapshot(&pair[0].row.placement, window),
                    &snapshot(&pair[1].row.placement, window),
                )),
            ));
            trace.inferred.push((from, to));
        }
    }
}

fn collect(
    history: &History,
    state: &BrowserState,
    profile: &ProfileId,
    native: &[Trace],
) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    let mut tails: HashMap<TabId, usize> = HashMap::new();
    let mut frames: Vec<_> = history.layout_snapshots(profile).collect();
    frames.sort_by_key(|frame| frame.at);
    let mut boundaries: HashMap<&str, Vec<i64>> = HashMap::new();
    let mut first_visits: HashMap<(&TabId, u64), &TabVisit> = HashMap::new();
    for (page, visit) in history
        .tab_visits()
        .filter(|(_, visit)| &visit.profile == profile)
    {
        if !(visit.observation && visit.ended.is_some_and(|(end, _)| end == visit.at)) {
            let first = first_visits
                .entry((&visit.tab, visit.generation))
                .or_insert(visit);
            if visit.at < first.at {
                *first = visit;
            }
        }
        let times = boundaries.entry(visit.tab.as_str()).or_default();
        times.extend(visit.ended.map(|(at, _)| at));
        times.extend(
            visit
                .moves
                .iter()
                .filter_map(|(at, movement)| movement.is_none().then_some(*at)),
        );
        if !visit.observation || page.is_some() {
            times.extend(visit.opening_recorded.then_some(visit.opened_at));
        }
    }
    for entry in state.closed.tabs.iter().chain(&state.closed.cleaned_tabs) {
        if &entry.tab.profile_id == profile
            && !entry.pinned_tile
            && let Some(id) = entry.tab_id.as_ref()
        {
            boundaries
                .entry(id.as_str())
                .or_default()
                .push(entry.closed_at);
        }
    }
    for closed in &state.closed.windows {
        for tab in &closed.tabs {
            if &tab.snapshot.profile_id == profile
                && let Some(id) = tab.tab_id.as_ref()
            {
                boundaries
                    .entry(id.as_str())
                    .or_default()
                    .push(closed.closed_at);
            }
        }
    }
    for closed in state
        .closed
        .groups
        .iter()
        .chain(&state.closed.deleted_groups)
    {
        for (id, tab) in closed.tab_ids.iter().flatten().zip(&closed.tabs) {
            if &tab.profile_id == profile {
                boundaries
                    .entry(id.as_str())
                    .or_default()
                    .push(closed.closed_at);
            }
        }
    }
    let can_bridge = |id: &TabId, earlier, later| {
        boundaries
            .get(id.as_str())
            .is_none_or(|times| !times.iter().any(|&t| earlier < t && t < later))
    };
    for frame in &frames {
        let present: HashSet<_> = frame.tabs.iter().map(|tab| &tab.tab).collect();
        tails.retain(|tab, _| present.contains(tab));
        for tab in &frame.tabs {
            if tab.created_at.is_some_and(|at| at > frame.at) {
                continue;
            }
            let tail = tails.get(&tab.tab).copied().filter(|&i| {
                let previous = &runs[i].points.last().unwrap().row;
                previous.generation == tab.generation
                    && previous
                        .created_at
                        .zip(tab.created_at)
                        .is_none_or(|(a, b)| a == b)
                    && previous
                        .profile_since
                        .zip(tab.profile_since)
                        .is_none_or(|(a, b)| a == b)
                    && can_bridge(&tab.tab, runs[i].end(), frame.at)
            });
            let index = tail.unwrap_or_else(|| {
                let i = runs.len();
                runs.push(Run {
                    tab: tab.tab.clone(),
                    points: Vec::new(),
                    native: None,
                });
                tails.insert(tab.tab.clone(), i);
                i
            });
            if runs[index].points.last().is_none_or(|p| p.at < frame.at) {
                runs[index].points.push(Point {
                    at: frame.at,
                    row: tab.clone(),
                });
            }
        }
    }

    let traces: HashMap<_, _> = native
        .iter()
        .enumerate()
        .filter(|(_, trace)| !trace.reconstructed)
        .map(|(i, trace)| (trace.id.as_str(), i))
        .collect();
    let mut reconciled = Vec::with_capacity(runs.len());
    for mut run in runs {
        let first_row = &run.points[0].row;
        let generation = first_row.generation;
        let id = trace_id(&run.tab, generation);
        let Some((&index, &anchor)) = traces
            .get(id.as_str())
            .zip(first_visits.get(&(&run.tab, generation)))
        else {
            reconciled.push(run);
            continue;
        };
        let trace = &native[index];
        let live = state
            .tab(run.tab.as_str())
            .filter(|t| &t.profile_id == profile && t.profile_generation == generation);
        let epoch_known = anchor.opening_recorded
            || anchor.opened_at != anchor.at
            || live.is_some_and(|t| t.history_profile_start.is_some());
        let prefix = run.points.partition_point(|p| p.at < anchor.at);
        let through = run
            .points
            .partition_point(|p| trace.end.is_none_or(|end| p.at <= end));
        if through == 0 || through < prefix || !run.same_epoch(anchor, epoch_known) {
            reconciled.push(run);
            continue;
        }
        let suffix = run.points.split_off(through);
        let coverage = NativeCoverage {
            index,
            from: anchor.at,
        };
        let tab = run.tab.clone();
        if prefix > 0 {
            let last = &run.points[prefix - 1];
            let intervening_frame = frames.partition_point(|frame| frame.at <= last.at);
            let uninterrupted = prefix < run.points.len()
                || frames
                    .get(intervening_frame)
                    .is_none_or(|frame| frame.at > anchor.at);
            let may_extend = uninterrupted
                && can_bridge(&tab, last.at, anchor.at)
                && !trace
                    .moves
                    .iter()
                    .any(|(at, s)| s.is_none() && (run.start()..=anchor.at).contains(at))
                && (!anchor.opening_recorded || anchor.opened_at <= run.start());
            if may_extend {
                let pin_home = last
                    .row
                    .pin_home
                    .as_deref()
                    .filter(|home| {
                        anchor.placement.pinned
                            && live.is_some_and(|t| t.is_pinned() && t.pin_home() == *home)
                    })
                    .map(str::to_owned);
                let point = Point::from_journal(anchor, epoch_known, pin_home);
                if run.points.get(prefix).is_some_and(|p| p.at == anchor.at) {
                    run.points[prefix] = point;
                } else {
                    run.points.insert(prefix, point);
                }
            } else {
                let covered = run.points.split_off(prefix);
                reconciled.push(run);
                run = Run {
                    tab: tab.clone(),
                    points: covered,
                    native: None,
                };
            }
        }
        if !run.points.is_empty() {
            run.native = Some(coverage);
            reconciled.push(run);
        }
        if !suffix.is_empty() {
            reconciled.push(Run {
                tab,
                points: suffix,
                native: None,
            });
        }
    }
    let mut runs = reconciled;
    let mut last_use = HashSet::new();
    for (_, visit) in history.tab_visits().filter(|(_, visit)| {
        &visit.profile == profile
            && visit.observation
            && visit
                .ended
                .is_some_and(|(at, why)| at == visit.at && why.is_some())
    }) {
        let id = format!("saved:{}:{}", visit.tab, visit.at);
        let Some(&index) = traces.get(id.as_str()) else {
            continue;
        };
        if !last_use.insert(index) {
            continue;
        }
        let Some(saved) = runs
            .iter()
            .rposition(|r| r.tab == visit.tab && r.start() <= visit.at)
        else {
            continue;
        };
        let run = &mut runs[saved];
        let through = run.points.partition_point(|p| p.at <= visit.at);
        let last = &run.points[through - 1];
        let epoch_known = visit.opening_recorded || visit.opened_at != visit.at;
        if run.native.is_some()
            || !can_bridge(&visit.tab, last.at, visit.at)
            || last.row.generation != visit.generation
            || !run.same_epoch(visit, epoch_known)
            || visit.opening_recorded && visit.opened_at > run.start()
            || frames.iter().any(|f| {
                last.at < f.at && f.at <= visit.at && !f.tabs.iter().any(|t| t.tab == visit.tab)
            })
        {
            continue;
        }
        let suffix = run.points.split_off(through);
        if run.end() == visit.at {
            run.points.pop();
        }
        run.points
            .push(Point::from_journal(visit, epoch_known, None));
        run.native = Some(NativeCoverage {
            index,
            from: visit.at,
        });
        if !suffix.is_empty() {
            runs.insert(
                saved + 1,
                Run {
                    tab: visit.tab.clone(),
                    points: suffix,
                    native: None,
                },
            );
        }
    }
    runs
}

fn known_urls(tab: &HistoryLayoutTab) -> impl Iterator<Item = &str> {
    std::iter::once(tab.url.as_str())
        .chain(tab.pin_home.as_deref())
        .filter(|s| !s.is_empty())
}

fn classify(trace: &Trace, runs: &[Run], sites: &HashMap<&str, Vec<usize>>) -> Option<usize> {
    let mut chosen = None;
    let mut exact = false;
    for visit in &trace.visits {
        let site = origin(&visit.page.url)?;
        let mut candidates = sites.get(site)?.iter().filter_map(|&i| {
            let (prev, next) = runs[i].brackets(visit.page.at)?;
            let has_site =
                |row: &HistoryLayoutTab| known_urls(row).any(|url| origin(url) == Some(site));
            if !has_site(prev) || !has_site(next) {
                return None;
            }
            let has_url = |row: &HistoryLayoutTab| known_urls(row).any(|url| url == visit.page.url);
            Some((i, has_url(prev) && has_url(next)))
        });
        let (i, is_exact) = candidates.next()?;
        if candidates.next().is_some()
            || chosen.is_some_and(|other| other != i)
            || runs[i].native.is_some_and(|native| {
                visit.page.at >= native.from
                    || visit
                        .page
                        .at
                        .saturating_add(visit.page.duration_ms.unwrap_or(0))
                        > native.from
            })
        {
            return None;
        }
        chosen = Some(i);
        exact |= is_exact;
    }
    chosen.filter(|_| exact)
}

pub(super) fn apply(
    timeline: &mut Timeline,
    history: &History,
    state: &BrowserState,
    profile: &ProfileId,
    window: &WindowId,
) {
    let runs = collect(history, state, profile, &timeline.traces);
    if runs.is_empty() {
        return;
    }
    let mut sites: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, run) in runs.iter().enumerate() {
        let unique: HashSet<_> = run
            .points
            .iter()
            .flat_map(|p| known_urls(&p.row))
            .filter_map(origin)
            .collect();
        for site in unique {
            sites.entry(site).or_default().push(i);
        }
    }
    let mut candidates: Vec<Vec<(i64, i64, usize)>> = vec![Vec::new(); runs.len()];
    if state.exclusive_timeline_history(profile) {
        for (i, trace) in timeline
            .traces
            .iter()
            .enumerate()
            .filter(|(_, t)| t.reconstructed)
        {
            if let Some(target) = classify(trace, &runs, &sites) {
                let until = trace
                    .visits
                    .iter()
                    .map(|v| {
                        v.page
                            .at
                            .saturating_add(v.page.duration_ms.unwrap_or(0).max(1))
                    })
                    .max()
                    .unwrap_or(trace.opened);
                candidates[target].push((trace.opened, until, i));
            }
        }
    }
    let mut replaced = HashMap::new();
    for (run, mut matches) in runs.iter().zip(candidates) {
        if run.native.is_some_and(|native| run.start() >= native.from) {
            continue;
        }
        let i = run.native.map(|native| native.index).unwrap_or_else(|| {
            timeline.traces.push(Trace {
                id: format!("layout:{}:{}", run.tab, run.start()),
                parent: None,
                opened: run.start(),
                end: Some(run.end()),
                outcome: None,
                opening_recorded: false,
                reconstructed: false,
                visits: Vec::new(),
                moves: Vec::new(),
                inferred: Vec::new(),
            });
            timeline.traces.len() - 1
        });
        run.join(&mut timeline.traces[i], window);
        matches.sort_unstable();
        let mut previous_end = i64::MIN;
        for (n, &(start, end, source)) in matches.iter().enumerate() {
            let overlaps =
                previous_end > start || matches.get(n + 1).is_some_and(|next| next.0 < end);
            previous_end = previous_end.max(end);
            if overlaps {
                continue;
            }
            let dest = timeline.traces[i].id.clone();
            let raw = &mut timeline.traces[source];
            replaced.insert(raw.id.clone(), dest);
            let pages = std::mem::take(&mut raw.visits);
            timeline.traces[i]
                .visits
                .extend(pages.into_iter().map(|mut v| {
                    v.page.inferred_tab = true;
                    v.snapshot = None;
                    v
                }));
        }
        timeline.traces[i]
            .visits
            .sort_by_key(|v| (v.page.at, !v.page.observation));
    }
    timeline.traces.retain(|t| !t.visits.is_empty());
    for trace in &mut timeline.traces {
        if let Some(parent) = trace.parent.as_ref().and_then(|p| replaced.get(p)) {
            trace.parent = (parent != &trace.id).then(|| parent.clone());
        }
    }
}
