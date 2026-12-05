pub(crate) mod journal;
mod navigation_times;

use crate::ids::{ProfileId, TabId, WindowId};
use crate::json;
use crate::model::Millis;
use crate::omnibox::suggest::{PageRow, page_key};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::sync::Arc;

pub const MAX_ENTRIES: usize = 100_000;
pub const MAX_VISIT_TIMES: usize = 50;
const MAX_TAB_VISITS: usize = 4_096;
const MAX_TAB_MOVES: usize = 256;
const DAY_MS: i64 = 86_400_000;
const TOP_K_HEAP_MAX: usize = 256;

struct TopVisit<'a> {
    last_visit: Millis,
    idx: usize,
    entry: &'a HistoryEntry,
}

impl PartialEq for TopVisit<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.last_visit == other.last_visit && self.idx == other.idx
    }
}

impl Eq for TopVisit<'_> {}

impl PartialOrd for TopVisit<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for TopVisit<'_> {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .last_visit
            .cmp(&self.last_visit)
            .then_with(|| self.idx.cmp(&other.idx))
    }
}

struct TopFrecency<'a> {
    score: f64,
    idx: usize,
    entry: &'a HistoryEntry,
}

impl PartialEq for TopFrecency<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for TopFrecency<'_> {}

impl PartialOrd for TopFrecency<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for TopFrecency<'_> {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .score
            .total_cmp(&self.score)
            .then_with(|| self.idx.cmp(&other.idx))
    }
}

fn contains_ascii_ci(haystack: &[u8], needle_lower: &[u8]) -> bool {
    let nlen = needle_lower.len();
    if nlen == 0 {
        return true;
    }
    if nlen > haystack.len() {
        return false;
    }
    let first = needle_lower[0];
    let tail = &needle_lower[1..];
    let end = haystack.len() - nlen;
    let mut pos = 0;
    if first.is_ascii_lowercase() {
        let upper = first - 32;
        while pos <= end {
            let Some(rel) = haystack[pos..=end]
                .iter()
                .position(|&b| b == first || b == upper)
            else {
                return false;
            };
            let at = pos + rel;
            if haystack[at + 1..at + nlen].eq_ignore_ascii_case(tail) {
                return true;
            }
            pos = at + 1;
        }
    } else {
        while pos <= end {
            let Some(rel) = haystack[pos..=end].iter().position(|&b| b == first) else {
                return false;
            };
            let at = pos + rel;
            if haystack[at + 1..at + nlen].eq_ignore_ascii_case(tail) {
                return true;
            }
            pos = at + 1;
        }
    }
    false
}

fn contains_ci(haystack: &str, needle_lower: &str, needle_is_ascii: bool) -> bool {
    if needle_is_ascii && haystack.is_ascii() {
        contains_ascii_ci(haystack.as_bytes(), needle_lower.as_bytes())
    } else {
        haystack.to_lowercase().contains(needle_lower)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    pub url: String,
    #[serde(default, deserialize_with = "json::lenient")]
    pub title: String,
    #[serde(default, deserialize_with = "json::lenient")]
    pub favicon: Option<String>,
    #[serde(default, deserialize_with = "json::lenient")]
    pub visits: u32,
    #[serde(default, deserialize_with = "json::millis")]
    pub last_visit: Millis,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "json::lenient"
    )]
    pub visit_times: Vec<Millis>,
}

impl HistoryEntry {
    pub fn frecency(&self, now: Millis) -> f64 {
        let weight = |at: Millis| {
            let diff = now - at;
            if diff <= -DAY_MS {
                10.0
            } else if diff < 4 * DAY_MS {
                100.0
            } else if diff < 14 * DAY_MS {
                70.0
            } else if diff < 31 * DAY_MS {
                50.0
            } else if diff < 90 * DAY_MS {
                30.0
            } else {
                10.0
            }
        };
        let fallback = [self.last_visit];
        let samples = if self.visit_times.is_empty() {
            fallback.as_slice()
        } else {
            self.visit_times.as_slice()
        };
        let mean = samples.iter().map(|&at| weight(at)).sum::<f64>() / samples.len() as f64;
        mean * f64::from(self.visits.max(1))
    }

    pub fn row(&self) -> PageRow<'_> {
        PageRow {
            url: &self.url,
            title: &self.title,
            favicon: self.favicon.as_deref(),
            visits: self.visits,
            last_visit: self.last_visit,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct History {
    entries: Arc<IndexMap<Arc<str>, HistoryEntry>>,
    tab_visits: Arc<VecDeque<AttributedVisit>>,
    layouts: Arc<HashMap<ProfileId, Vec<HistoryLayoutSnapshot>>>,
    initialized: Arc<HashSet<ProfileId>>,
    redacted: Arc<HashSet<ProfileId>>,
    journal_epochs: Arc<HashMap<ProfileId, u64>>,
    chromium_visits: Arc<Vec<ChromiumVisit>>,
    chromium_owner: Option<ProfileId>,
    deletion_version: u64,
    aliases: Arc<std::collections::HashMap<String, std::collections::BTreeSet<String>>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct AttributedVisit {
    page: Arc<str>,
    visit: Arc<TabVisit>,
    #[serde(skip)]
    chromium_navigation_at: Option<Millis>,
    #[serde(default, alias = "live_pin_observation")]
    live_observation: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabVisit {
    pub url: String,
    pub favicon: Option<String>,
    pub engine: crate::model::PageEngine,
    pub observation: bool,
    pub opening_recorded: bool,
    pub profile: ProfileId,
    pub tab: TabId,
    pub generation: u64,
    pub opener: Option<(TabId, u64)>,
    pub opened_at: Millis,
    pub at: Millis,
    pub title: String,
    pub placement: TabPlacement,
    pub moves: Vec<(Millis, Option<TabPlacement>)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub restart_gaps: Vec<(Millis, Millis)>,
    #[serde(default, deserialize_with = "read_tab_end")]
    pub ended: Option<(Millis, Option<&'static str>)>,
}

fn read_tab_end<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<(Millis, Option<&'static str>)>, D::Error> {
    Option::<(Millis, Option<String>)>::deserialize(d)?
        .map(|(at, reason)| {
            let reason = match reason.as_deref() {
                None => None,
                Some("Closed") => Some("Closed"),
                Some("Archived") => Some("Archived"),
                _ => return Err(serde::de::Error::custom("unknown tab outcome")),
            };
            Ok((at, reason))
        })
        .transpose()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryLayoutSnapshot {
    pub at: Millis,
    pub complete: bool,
    pub tabs: Vec<HistoryLayoutTab>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryLayoutTab {
    pub tab: TabId,
    #[serde(default)]
    pub profile_since: Option<Millis>,
    #[serde(default)]
    pub generation: u64,
    pub created_at: Option<Millis>,
    pub url: String,
    pub pin_home: Option<String>,
    pub title: String,
    pub placement: TabPlacement,
}

impl TabVisit {
    fn adjacent_restart_placements(
        &self,
        i: usize,
    ) -> Option<(Millis, Millis, &TabPlacement, &TabPlacement)> {
        let (start, None) = self.moves.get(i)? else {
            return None;
        };
        let (end, Some(right)) = self.moves.get(i + 1)? else {
            return None;
        };
        let (at, left) = i
            .checked_sub(1)
            .map_or(Some((self.at, &self.placement)), |prev| {
                let (at, p) = &self.moves[prev];
                p.as_ref().map(|p| (*at, p))
            })?;
        (at < *start
            && start < end
            && left.window == right.window
            && self.ended.is_none_or(|(at, _)| *end < at))
        .then_some((*start, *end, left, right))
    }

    pub fn restart_placements(&self, i: usize) -> Option<(&TabPlacement, &TabPlacement)> {
        let (start, end, left, right) = self.adjacent_restart_placements(i)?;
        self.restart_gaps
            .binary_search(&(start, end))
            .is_ok()
            .then_some((left, right))
    }

    fn retain_restart_gaps(&mut self, allowed: impl Fn(&Self, &WindowId, Millis, Millis) -> bool) {
        let mut gaps = std::mem::take(&mut self.restart_gaps);
        gaps.sort_unstable();
        gaps.dedup();
        gaps.retain(|&(start, end)| {
            let i = self.moves.partition_point(|(at, _)| *at < start);
            self.adjacent_restart_placements(i)
                .is_some_and(|(a, b, left, _)| {
                    let observed = self.moves[..i].last().map_or(self.at, |(at, _)| *at);
                    (a, b) == (start, end) && allowed(self, &left.window, observed, end)
                })
        });
        self.restart_gaps = gaps;
    }

    fn limit_moves(&mut self) {
        if self.moves.len() > MAX_TAB_MOVES {
            let first = self.moves[0].0;
            self.moves.drain(..self.moves.len() - (MAX_TAB_MOVES - 1));
            self.moves.insert(0, (first, None));
            self.restart_gaps.retain(|(start, _)| *start > first);
            self.retain_restart_gaps(|_, _, _, _| true);
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryGroup {
    pub id: String,
    pub name: String,
    pub color: Option<String>,
    pub collapsed: Option<bool>,
    pub pinned: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryTileFolder {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabPlacement {
    pub window: WindowId,
    pub active: Option<bool>,
    pub asleep: Option<bool>,
    pub pinned: bool,
    pub tile: bool,
    pub groups: Vec<HistoryGroup>,
    pub tile_folder: Option<HistoryTileFolder>,
    pub order: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChromiumVisit {
    pub page: String,
    pub url: String,
    pub id: i64,
    pub tab: Option<i64>,
    pub window: Option<i64>,
    pub opener: Option<i64>,
    pub at: Millis,
    pub duration: Millis,
    pub grouped_at_visit: Option<bool>,
}

fn merge_history_entry(existing: &mut HistoryEntry, incoming: HistoryEntry) {
    let mut visit_times = std::mem::take(&mut existing.visit_times);
    visit_times.extend(incoming.visit_times);
    visit_times.sort_unstable();
    visit_times.dedup();
    let over = visit_times.len().saturating_sub(MAX_VISIT_TIMES);
    visit_times.drain(..over);
    existing.visits = existing
        .visits
        .max(incoming.visits)
        .max(u32::try_from(visit_times.len()).unwrap_or(u32::MAX));
    existing.visit_times = visit_times;
    if incoming.last_visit > existing.last_visit {
        existing.url = incoming.url;
        existing.last_visit = incoming.last_visit;
        if !incoming.title.is_empty() {
            existing.title = incoming.title;
        }
        if incoming.favicon.is_some() {
            existing.favicon = incoming.favicon;
        }
    } else {
        if existing.title.is_empty() && !incoming.title.is_empty() {
            existing.title = incoming.title;
        }
        if existing.favicon.is_none() && incoming.favicon.is_some() {
            existing.favicon = incoming.favicon;
        }
    }
}

pub fn merged_history(engine: Vec<HistoryEntry>, kept: &[HistoryEntry]) -> Vec<HistoryEntry> {
    let mut by_page: std::collections::HashMap<String, HistoryEntry> =
        std::collections::HashMap::new();
    for entry in engine.into_iter().chain(kept.iter().cloned()) {
        let key = page_key(&entry.url);
        match by_page.entry(key) {
            std::collections::hash_map::Entry::Occupied(mut occupied) => {
                merge_history_entry(occupied.get_mut(), entry);
            }
            std::collections::hash_map::Entry::Vacant(vacant) => {
                vacant.insert(entry);
            }
        }
    }
    let mut list: Vec<HistoryEntry> = by_page.into_values().collect();
    list.sort_by_key(|entry| std::cmp::Reverse(entry.last_visit));
    list
}

impl History {
    pub fn from_entries(entries: impl IntoIterator<Item = HistoryEntry>) -> Self {
        let mut history = History::default();
        for entry in entries {
            Arc::make_mut(&mut history.entries).insert(page_key(&entry.url).into(), entry);
        }
        history.trim();
        history
    }

    pub fn replace_entries(&mut self, entries: impl IntoIterator<Item = HistoryEntry>) {
        *self = self.with_entries(entries);
    }

    pub fn with_entries(&self, entries: impl IntoIterator<Item = HistoryEntry>) -> Self {
        let mut next = Self::from_entries(entries);
        next.tab_visits = Arc::clone(&self.tab_visits);
        next.layouts = Arc::clone(&self.layouts);
        next.initialized = Arc::clone(&self.initialized);
        next.redacted = Arc::clone(&self.redacted);
        next.journal_epochs = Arc::clone(&self.journal_epochs);
        next.deletion_version = self.deletion_version;
        next.chromium_owner = self.chromium_owner.clone();
        next.chromium_visits = Arc::clone(&self.chromium_visits);
        next.aliases = self.aliases.clone();
        let removed = self.entries.iter().any(|(key, page)| {
            next.entries.get(key).is_none_or(|after| {
                !has_time(after, page.last_visit)
                    || page.visit_times.iter().any(|at| !has_time(after, *at))
            })
        });
        if removed {
            let missing = self
                .entries
                .iter()
                .filter(|(key, before)| {
                    next.entries.get(*key).is_none_or(|after| {
                        !has_time(after, before.last_visit)
                            || before.visit_times.iter().any(|at| !has_time(after, *at))
                    })
                })
                .map(|(key, _)| key.to_string())
                .collect();
            next.remove_layout_pages(&missing);
            next.deletion_version = next.deletion_version.wrapping_add(1);
            Arc::make_mut(&mut next.aliases)
                .retain(|key, _| next.entries.contains_key(key.as_str()));
            Arc::make_mut(&mut next.chromium_visits).retain(|v| {
                next.entries
                    .get(v.page.as_str())
                    .is_some_and(|page| has_time(page, v.at))
            });
            let retained = Arc::clone(&next.entries);
            next.retain_tab_evidence(None, |v| {
                (!v.visit.observation || !missing.contains(v.page.as_ref()))
                    && self.entries.get(&v.page).is_none_or(|old| {
                        retained.get(&v.page).is_some_and(|new| {
                            v.visit.observation
                                || !has_time(old, v.visit.at)
                                || has_time(new, v.visit.at)
                        })
                    })
            });
        }
        next.prune_tab_visits();
        next
    }

    pub fn chromium_visits(
        &self,
        owner: Option<&ProfileId>,
    ) -> impl Iterator<Item = (&HistoryEntry, &ChromiumVisit)> {
        let visits = if owner.is_some() && owner == self.chromium_owner.as_ref() {
            self.chromium_visits.as_slice()
        } else {
            &[]
        };
        visits.iter().filter_map(|visit| {
            let page = self.entries.get(visit.page.as_str())?;
            has_time(page, visit.at).then_some((page, visit))
        })
    }

    pub fn can_import_layout(&self, profile: &ProfileId) -> bool {
        !profile.is_incognito()
            && !self.passive_capture_blocked(profile)
            && !self.layouts.contains_key(profile)
    }

    pub fn layout_snapshots(
        &self,
        profile: &ProfileId,
    ) -> impl Iterator<Item = &HistoryLayoutSnapshot> {
        self.layouts.get(profile).into_iter().flatten()
    }

    pub(crate) fn import_layout(
        &mut self,
        profile: ProfileId,
        mut snapshots: Vec<HistoryLayoutSnapshot>,
        now: Millis,
    ) {
        snapshots.retain(|s| (1..=now).contains(&s.at));
        snapshots.sort_by_key(|s| (s.at, !s.complete));
        snapshots.dedup_by_key(|s| s.at);
        let mut remaining = MAX_TAB_VISITS;
        for s in snapshots.iter_mut().rev() {
            if s.tabs.len() > remaining {
                s.complete = false;
            }
            s.tabs.truncate(remaining);
            remaining -= s.tabs.len();
        }
        let over = snapshots.len().saturating_sub(128);
        snapshots.drain(..over);
        if self
            .tab_visits
            .iter()
            .any(|row| row.visit.profile == profile && !row.visit.restart_gaps.is_empty())
        {
            for row in Arc::make_mut(&mut self.tab_visits) {
                if row.visit.profile == profile && !row.visit.restart_gaps.is_empty() {
                    Arc::make_mut(&mut row.visit).retain_restart_gaps(
                        |v, window, observed, end| {
                            journal::restarts::layouts_allow(&snapshots, v, window, observed, end)
                        },
                    );
                }
            }
        }
        Arc::make_mut(&mut self.layouts).insert(profile, snapshots);
    }

    pub(crate) fn passive_capture_blocked(&self, profile: &ProfileId) -> bool {
        self.deletion_version != 0 || self.redacted.contains(profile)
    }

    pub(crate) fn initialized(&self, profile: &ProfileId) -> bool {
        self.initialized.contains(profile) || self.deletion_version != 0
    }

    pub(crate) fn initialize_profile(&mut self, profile: ProfileId) {
        Arc::make_mut(&mut self.initialized).insert(profile);
    }

    fn interrupt_recording(
        &mut self,
        at: Millis,
        resumed_at: impl Fn(&TabVisit) -> Option<Millis>,
    ) {
        let mut seen = HashSet::new();
        for row in Arc::make_mut(&mut self.tab_visits).iter_mut().rev() {
            let v = &row.visit;
            if seen.insert((v.profile.clone(), v.tab.clone(), v.generation))
                && v.ended.is_none()
                && v.at <= at
                && v.moves.last().is_none_or(|(t, p)| *t <= at && p.is_some())
            {
                let v = Arc::make_mut(&mut row.visit);
                let end = resumed_at(v);
                v.moves.push((at, None));
                v.limit_moves();
                if let Some(end) = end {
                    v.restart_gaps.push((at, end));
                }
            }
        }
    }

    pub fn deletion_version(&self) -> u64 {
        self.deletion_version
    }

    pub fn set_chromium_visits(&mut self, owner: ProfileId, records: Vec<ChromiumVisit>) {
        self.chromium_owner = Some(owner);
        self.chromium_visits = Arc::new(records);
    }

    pub fn merge_engine(&mut self, engine: Vec<HistoryEntry>) {
        self.match_chromium_navigations(&engine);
        let kept: Vec<_> = self.entries().cloned().collect();
        let exact: Vec<_> = engine.iter().chain(&kept).map(|e| e.url.clone()).collect();
        let merged = Self::from_entries(merged_history(engine, &kept));
        self.entries = merged.entries;
        let aliases = Arc::make_mut(&mut self.aliases);
        for url in exact {
            let key = page_key(&url);
            if let Some(page) = self.entries.get(key.as_str()).filter(|e| e.url != url) {
                let forms = aliases.entry(key).or_default();
                forms.insert(page.url.clone());
                forms.insert(url);
            }
        }
    }

    pub fn urls_for_removal(&self, urls: &[String]) -> Vec<String> {
        let keys: std::collections::HashSet<_> = urls.iter().map(|url| page_key(url)).collect();
        let mut exact: std::collections::BTreeSet<_> = urls.iter().cloned().collect();
        for key in &keys {
            if let Some(page) = self.entries.get(key.as_str()) {
                exact.insert(page.url.clone());
            }
            if let Some(aliases) = self.aliases.get(key) {
                exact.extend(aliases.iter().cloned());
            }
        }
        exact.extend(
            self.chromium_visits
                .iter()
                .filter(|v| keys.contains(&v.page))
                .map(|v| v.url.clone()),
        );
        exact.into_iter().collect()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, url: &str) -> Option<&HistoryEntry> {
        self.entries.get(page_key(url).as_str())
    }

    pub fn record_visit(&mut self, url: &str, title: &str, favicon: Option<&str>, at: Millis) {
        if url.is_empty() || crate::omnibox::url::is_javascript_url(url) {
            return;
        }
        let key: Arc<str> = page_key(url).into();
        if let Some(before) = self.entries.get(&key).filter(|page| page.url != url) {
            let forms = Arc::make_mut(&mut self.aliases)
                .entry(key.to_string())
                .or_default();
            forms.insert(before.url.clone());
            forms.insert(url.to_owned());
        }
        let entry = Arc::make_mut(&mut self.entries)
            .entry(key)
            .or_insert_with(|| HistoryEntry {
                url: url.to_owned(),
                title: String::new(),
                favicon: None,
                visits: 0,
                last_visit: at,
                visit_times: Vec::new(),
            });
        entry.url = url.to_owned();
        if !title.is_empty() {
            entry.title = title.to_owned();
        }
        if favicon.is_some() {
            entry.favicon = favicon.map(str::to_owned);
        }
        entry.visits = entry.visits.saturating_add(1);
        entry.last_visit = entry.last_visit.max(at);
        entry.visit_times.push(at);
        let over = entry.visit_times.len().saturating_sub(MAX_VISIT_TIMES);
        entry.visit_times.drain(..over);
        self.trim();
    }

    pub(crate) fn observe_tab(&mut self, visit: TabVisit, live: bool) {
        let key = page_key(&visit.url).into();
        self.push_tab_visit(key, visit, live);
    }

    pub(crate) fn forget_tabs(&mut self, profile: &ProfileId, ids: &HashSet<TabId>) {
        self.deletion_version = self.deletion_version.wrapping_add(1);
        self.retain_tab_evidence(None, |r| {
            &r.visit.profile != profile || !ids.contains(&r.visit.tab)
        });
        for row in Arc::make_mut(&mut self.tab_visits) {
            if &row.visit.profile == profile
                && row
                    .visit
                    .opener
                    .as_ref()
                    .is_some_and(|(id, _)| ids.contains(id))
            {
                Arc::make_mut(&mut row.visit).opener = None;
            }
        }
        for point in Arc::make_mut(&mut self.layouts)
            .entry(profile.clone())
            .or_default()
        {
            point.tabs.retain(|t| !ids.contains(&t.tab));
        }
    }

    pub(crate) fn take_profile(&mut self, profile: &ProfileId) -> History {
        let mut local = History {
            deletion_version: self.deletion_version,
            ..History::default()
        };
        if let Some(epoch) = self.journal_epochs.get(profile) {
            Arc::make_mut(&mut local.journal_epochs).insert(profile.clone(), *epoch);
        }
        local.tab_visits = Arc::new(
            self.tab_visits
                .iter()
                .filter(|r| &r.visit.profile == profile)
                .cloned()
                .collect(),
        );
        if let Some(layouts) = Arc::make_mut(&mut self.layouts).remove(profile) {
            Arc::make_mut(&mut local.layouts).insert(profile.clone(), layouts);
        }
        if self.initialized(profile) {
            local.initialize_profile(profile.clone());
        }
        if self.passive_capture_blocked(profile) {
            Arc::make_mut(&mut local.redacted).insert(profile.clone());
        }
        self.forget_tab_visits_for(profile);
        local
    }

    pub(crate) fn adopt_profile(&mut self, profile: &ProfileId, mut local: History) {
        self.forget_tab_visits_for(profile);
        self.deletion_version = self.deletion_version.max(local.deletion_version);
        if let Some(epoch) = local.journal_epochs.get(profile) {
            Arc::make_mut(&mut self.journal_epochs).insert(profile.clone(), *epoch);
        }
        let rows = Arc::make_mut(&mut self.tab_visits);
        rows.extend(local.tab_visits.iter().cloned());
        rows.make_contiguous().sort_by_key(|r| r.visit.at);
        let over = rows.len().saturating_sub(MAX_TAB_VISITS);
        rows.drain(..over);
        if let Some(points) = Arc::make_mut(&mut local.layouts).remove(profile) {
            Arc::make_mut(&mut self.layouts).insert(profile.clone(), points);
        }
        if local.initialized(profile) {
            self.initialize_profile(profile.clone());
        }
        if local.passive_capture_blocked(profile) {
            Arc::make_mut(&mut self.redacted).insert(profile.clone());
        }
    }

    pub(crate) fn update_tab_metadata(
        &mut self,
        profile: &ProfileId,
        tab: &TabId,
        generation: u64,
        url: &str,
        title: Option<&str>,
        favicon: Option<&str>,
    ) {
        let key = page_key(url);
        let Some(entry) = self.entries.get(key.as_str()) else {
            return;
        };
        let title = title.filter(|title| !title.is_empty());
        let favicon = favicon.filter(|favicon| !favicon.is_empty());
        if title.is_some_and(|title| entry.title != title)
            || favicon.is_some_and(|favicon| entry.favicon.as_deref() != Some(favicon))
        {
            let entry = Arc::make_mut(&mut self.entries)
                .get_mut(key.as_str())
                .expect("existing history entry");
            if let Some(title) = title {
                entry.title = title.to_owned();
            }
            if let Some(favicon) = favicon {
                entry.favicon = Some(favicon.to_owned());
            }
        }
        let Some(index) = self.tab_visits.iter().rposition(|row| {
            &row.visit.tab == tab
                && &row.visit.profile == profile
                && row.visit.generation == generation
        }) else {
            return;
        };
        let row = &self.tab_visits[index].visit;
        if row.url == url
            && row.ended.is_none()
            && (title.is_some_and(|title| row.title != title)
                || favicon.is_some_and(|favicon| row.favicon.as_deref() != Some(favicon)))
        {
            let row = Arc::make_mut(&mut Arc::make_mut(&mut self.tab_visits)[index].visit);
            if let Some(title) = title {
                row.title = title.to_owned();
            }
            if let Some(favicon) = favicon {
                row.favicon = Some(favicon.to_owned());
            }
        }
    }

    pub fn record_tab_visit(&mut self, url: &str, visit: TabVisit, favicon: Option<&str>) {
        let key = page_key(url);
        self.record_visit(url, &visit.title, favicon, visit.at);
        let Some((key, _)) = self.entries.get_key_value(key.as_str()) else {
            return;
        };
        self.push_tab_visit(Arc::clone(key), visit, false);
    }

    fn push_tab_visit(&mut self, page: Arc<str>, visit: TabVisit, live_observation: bool) {
        let visits = Arc::make_mut(&mut self.tab_visits);
        if visits.len() >= MAX_TAB_VISITS {
            visits.pop_front();
        }
        visits.push_back(AttributedVisit {
            page,
            visit: Arc::new(visit),
            chromium_navigation_at: None,
            live_observation,
        });
    }

    pub fn has_tab_visits(&self) -> bool {
        !self.tab_visits.is_empty()
    }

    pub(crate) fn record_tab_changes(
        &mut self,
        profile: &ProfileId,
        changes: Vec<(TabId, u64, Option<TabPlacement>, Option<&'static str>)>,
        at: Millis,
    ) {
        for (id, generation, placement, outcome) in changes {
            let Some(index) = self.tab_visits.iter().rposition(|row| {
                row.visit.tab == id
                    && row.visit.generation == generation
                    && &row.visit.profile == profile
            }) else {
                continue;
            };
            let saved = Arc::make_mut(&mut Arc::make_mut(&mut self.tab_visits)[index].visit);
            if let Some(placement) = placement {
                saved.moves.push((at, Some(placement)));
                saved.limit_moves();
            } else {
                saved.ended = Some((at, outcome));
            }
        }
    }

    fn observation_is_retained(&self, visit: &AttributedVisit, page: &HistoryEntry) -> bool {
        (page.url == visit.visit.url
            || self
                .aliases
                .get(visit.page.as_ref())
                .is_some_and(|forms| forms.contains(&visit.visit.url)))
            && (page.last_visit <= visit.visit.at
                || page.visit_times.iter().any(|at| *at <= visit.visit.at))
    }

    fn retained_page(&self, v: &AttributedVisit) -> Option<&HistoryEntry> {
        self.entries.get(&v.page).filter(|page| {
            if v.visit.observation {
                self.observation_is_retained(v, page)
            } else {
                has_time(page, v.visit.at)
            }
        })
    }

    fn current_tab_record(&self, tab: &crate::tabs::Tab) -> Option<&AttributedVisit> {
        self.tab_visits
            .iter()
            .rev()
            .find(|v| {
                v.visit.tab == tab.id
                    && v.visit.profile == tab.profile_id
                    && v.visit.generation == tab.profile_generation
            })
            .filter(|v| v.visit.ended.is_none() && v.visit.url == tab.url)
    }

    pub(crate) fn can_place_current_page(&self, tab: &crate::tabs::Tab) -> bool {
        self.current_tab_record(tab).is_some_and(|v| {
            !self.passive_capture_blocked(&tab.profile_id)
                || v.visit.moves.last().is_none_or(|(_, p)| p.is_some())
        })
    }

    pub(crate) fn has_current_tab_page(&self, tab: &crate::tabs::Tab) -> bool {
        self.current_tab_record(tab).is_some_and(|v| {
            v.visit.moves.last().is_none_or(|(_, p)| p.is_some())
                && (!v.visit.observation || v.live_observation || self.retained_page(v).is_some())
        })
    }

    pub fn tab_visits(&self) -> impl Iterator<Item = (Option<&HistoryEntry>, &TabVisit)> {
        self.tab_visits.iter().filter_map(move |v| {
            let page = self.retained_page(v);
            (page.is_some() || !v.visit.observation || v.live_observation)
                .then_some((page, v.visit.as_ref()))
        })
    }

    fn prune_tab_visits(&mut self) {
        let entries = Arc::clone(&self.entries);
        self.retain_tab_evidence(None, |v| {
            !v.visit.observation || v.live_observation || entries.contains_key(&v.page)
        });
    }

    fn retain_tab_evidence(
        &mut self,
        range: Option<Range<Millis>>,
        keep: impl Fn(&AttributedVisit) -> bool,
    ) {
        if range.is_none() && self.tab_visits.iter().all(&keep) {
            return;
        }
        let key = |v: &TabVisit| (v.profile.clone(), v.tab.clone(), v.generation);
        let mut removed = HashMap::<_, Vec<Millis>>::new();
        let rows = Arc::make_mut(&mut self.tab_visits);
        rows.retain(|r| {
            if keep(r) {
                return true;
            }
            if range.is_none() {
                removed.entry(key(&r.visit)).or_default().push(r.visit.at);
            }
            false
        });
        let mut retained = HashMap::<_, Vec<(Millis, usize)>>::new();
        if !removed.is_empty() {
            for (i, row) in rows.iter().enumerate() {
                let id = key(&row.visit);
                if removed.contains_key(&id) {
                    retained.entry(id).or_default().push((row.visit.at, i));
                }
            }
        }
        let mut gaps = HashMap::<usize, Vec<Millis>>::new();
        for (id, times) in removed {
            let Some(retained) = retained.get_mut(&id) else {
                continue;
            };
            retained.sort_unstable();
            for at in times {
                let stop = retained.partition_point(|(start, _)| *start <= at);
                if let Some(&(start, i)) = stop.checked_sub(1).and_then(|i| retained.get(i))
                    && start < at
                {
                    gaps.entry(i).or_default().push(at);
                }
            }
        }
        for (i, row) in rows.iter_mut().enumerate() {
            let cut = range.as_ref().filter(|r| {
                row.visit.at < r.start && row.visit.ended.is_none_or(|(end, _)| end >= r.start)
            });
            if cut.is_none() && !gaps.contains_key(&i) {
                continue;
            }
            let v = Arc::make_mut(&mut row.visit);
            let missing = gaps.remove(&i).unwrap_or_default();
            v.restart_gaps.retain(|&(start, end)| {
                cut.is_none_or(|r| end < r.start || r.end <= start)
                    && !missing.iter().any(|at| (start..=end).contains(at))
            });
            if let Some(cut) = cut {
                v.moves.retain(|(at, _)| !cut.contains(at));
                v.moves.push((cut.start, None));
            }
            v.moves.extend(missing.into_iter().map(|at| (at, None)));
            v.moves
                .sort_by_key(|(at, placement)| (*at, placement.is_some()));
            v.moves.dedup_by(|a, b| a.1.is_none() && b.1.is_none());
            v.retain_restart_gaps(|_, _, _, _| true);
            v.limit_moves();
        }
    }

    pub(crate) fn forget_tab_visits_for(&mut self, profile: &ProfileId) {
        Arc::make_mut(&mut self.tab_visits).retain(|v| &v.visit.profile != profile);
        Arc::make_mut(&mut self.layouts).remove(profile);
        Arc::make_mut(&mut self.initialized).remove(profile);
        Arc::make_mut(&mut self.redacted).remove(profile);
        Arc::make_mut(&mut self.journal_epochs).remove(profile);
    }

    pub fn set_title(&mut self, url: &str, title: &str) -> bool {
        let key = page_key(url);
        if self
            .entries
            .get(key.as_str())
            .is_none_or(|entry| entry.title == title)
        {
            return false;
        }
        if let Some(entry) = Arc::make_mut(&mut self.entries).get_mut(key.as_str()) {
            entry.title = title.to_owned();
            return true;
        }
        false
    }

    pub fn remove(&mut self, url: &str) -> bool {
        self.remove_pages(&[url])
    }

    pub fn remove_pages(&mut self, urls: &[impl AsRef<str>]) -> bool {
        self.deletion_version = self.deletion_version.wrapping_add(1);
        let mut removed = false;
        let keys: std::collections::HashSet<_> =
            urls.iter().map(|url| page_key(url.as_ref())).collect();
        self.remove_layout_pages(&keys);
        self.retain_tab_evidence(None, |v| !keys.contains(v.page.as_ref()));
        if self
            .chromium_visits
            .iter()
            .any(|visit| keys.contains(&visit.page))
        {
            Arc::make_mut(&mut self.chromium_visits).retain(|visit| !keys.contains(&visit.page));
        }
        for key in &keys {
            Arc::make_mut(&mut self.aliases).remove(key);
        }
        for url in urls {
            removed |= Arc::make_mut(&mut self.entries)
                .shift_remove(page_key(url.as_ref()).as_str())
                .is_some();
        }
        if removed {
            self.prune_tab_visits();
        }
        removed
    }

    fn remove_layout_pages(&mut self, keys: &HashSet<String>) {
        for snapshots in Arc::make_mut(&mut self.layouts).values_mut() {
            let erased: HashSet<_> = snapshots
                .iter()
                .flat_map(|s| &s.tabs)
                .filter(|t| {
                    keys.contains(&page_key(&t.url))
                        || t.pin_home
                            .as_ref()
                            .is_some_and(|u| keys.contains(&page_key(u)))
                })
                .map(|t| t.tab.clone())
                .collect();
            for s in snapshots {
                s.tabs.retain(|t| !erased.contains(&t.tab));
            }
        }
    }

    pub fn remove_between(&mut self, from: Millis, to: Millis) -> usize {
        self.deletion_version = self.deletion_version.wrapping_add(1);
        Arc::make_mut(&mut self.chromium_visits).retain(|v| !(from..to).contains(&v.at));
        if from < to {
            for snapshots in Arc::make_mut(&mut self.layouts).values_mut() {
                if snapshots
                    .first()
                    .zip(snapshots.last())
                    .is_some_and(|(first, _)| to > first.at)
                {
                    snapshots.retain(|s| !(from..to).contains(&s.at));
                    if !snapshots.is_empty() {
                        for at in [from, to] {
                            if at > 0 && !snapshots.iter().any(|s| s.at == at) {
                                snapshots.push(HistoryLayoutSnapshot {
                                    at,
                                    complete: false,
                                    tabs: Vec::new(),
                                });
                            }
                        }
                        snapshots.sort_by_key(|s| s.at);
                        let over = snapshots.len().saturating_sub(128);
                        snapshots.drain(..over);
                    }
                }
            }
            self.retain_tab_evidence(Some(from..to), |v| !(from..to).contains(&v.visit.at));
        }
        let before = self.entries.len();
        Arc::make_mut(&mut self.entries).retain(|_, entry| {
            if (from..to).contains(&entry.last_visit) {
                return false;
            }
            entry.visit_times.retain(|at| !(from..to).contains(at));
            true
        });
        if !self.aliases.is_empty() {
            Arc::make_mut(&mut self.aliases)
                .retain(|key, _| self.entries.contains_key(key.as_str()));
        }
        self.prune_tab_visits();
        before - self.entries.len()
    }

    pub(crate) fn clear_chromium(&mut self) {
        self.deletion_version = self.deletion_version.wrapping_add(1);
        let mut webkit = HashMap::<Arc<str>, HashSet<Millis>>::new();
        for r in self
            .tab_visits
            .iter()
            .filter(|r| !r.visit.observation && r.visit.engine == crate::model::PageEngine::Webkit)
        {
            webkit.entry(r.page.clone()).or_default().insert(r.visit.at);
        }
        Arc::make_mut(&mut self.entries).retain(|key, page| {
            let Some(times) = webkit.get(key) else {
                return false;
            };
            if times.contains(&page.last_visit) && !page.visit_times.contains(&page.last_visit) {
                page.visit_times.push(page.last_visit);
            }
            page.visit_times.retain(|t| times.contains(t));
            let Some(&last) = page.visit_times.iter().max() else {
                return false;
            };
            page.last_visit = last;
            page.visits = page.visit_times.len() as u32;
            true
        });
        self.retain_tab_evidence(None, |r| r.visit.engine == crate::model::PageEngine::Webkit);
        self.chromium_visits = Arc::default();
        self.aliases = Arc::default();
        for points in Arc::make_mut(&mut self.layouts).values_mut() {
            points.clear();
        }
    }

    pub fn clear(&mut self) {
        self.deletion_version = self.deletion_version.wrapping_add(1);
        self.chromium_visits = Arc::default();
        self.aliases = Arc::default();
        self.entries = Arc::default();
        for snapshots in Arc::make_mut(&mut self.layouts).values_mut() {
            snapshots.clear();
        }
        self.tab_visits = Arc::default();
    }

    fn trim(&mut self) {
        let len = self.entries.len();
        if len <= MAX_ENTRIES {
            return;
        }
        let entries = Arc::make_mut(&mut self.entries);
        if len == MAX_ENTRIES + 1 {
            let victim = entries
                .values()
                .enumerate()
                .min_by(|(ia, a), (ib, b)| a.last_visit.cmp(&b.last_visit).then_with(|| ib.cmp(ia)))
                .map(|(i, _)| i);
            if let Some(i) = victim {
                entries.shift_remove_index(i);
            }
        } else {
            let mut order: Vec<(Millis, usize)> = entries
                .values()
                .enumerate()
                .map(|(i, e)| (e.last_visit, i))
                .collect();
            let cmp = |(va, ia): &(Millis, usize), (vb, ib): &(Millis, usize)| {
                vb.cmp(va).then_with(|| ia.cmp(ib))
            };
            let (_, &mut (cut_visit, cut_idx), _) = order.select_nth_unstable_by(MAX_ENTRIES, cmp);
            let mut idx = 0usize;
            entries.retain(|_, e| {
                let i = idx;
                idx += 1;
                e.last_visit > cut_visit || (e.last_visit == cut_visit && i < cut_idx)
            });
        }
        if !self.aliases.is_empty() {
            Arc::make_mut(&mut self.aliases)
                .retain(|key, _| self.entries.contains_key(key.as_str()));
        }
        self.prune_tab_visits();
    }

    pub fn entry_at(&self, index: usize) -> Option<&HistoryEntry> {
        self.entries.get_index(index).map(|(_, entry)| entry)
    }

    pub fn entries(&self) -> impl Iterator<Item = &HistoryEntry> {
        self.entries.values()
    }

    pub fn rows(&self) -> impl Iterator<Item = PageRow<'_>> {
        self.entries.values().map(HistoryEntry::row)
    }

    pub fn recent(&self, limit: usize) -> Vec<&HistoryEntry> {
        if limit == 0 || self.entries.is_empty() {
            return Vec::new();
        }
        if limit <= TOP_K_HEAP_MAX {
            let mut heap: BinaryHeap<TopVisit<'_>> = BinaryHeap::with_capacity(limit);
            for (idx, entry) in self.entries.values().enumerate() {
                if heap.len() < limit {
                    heap.push(TopVisit {
                        last_visit: entry.last_visit,
                        idx,
                        entry,
                    });
                } else if heap
                    .peek()
                    .is_some_and(|worst| entry.last_visit > worst.last_visit)
                    && let Some(mut worst) = heap.peek_mut()
                {
                    *worst = TopVisit {
                        last_visit: entry.last_visit,
                        idx,
                        entry,
                    };
                }
            }
            return heap
                .into_sorted_vec()
                .into_iter()
                .map(|t| t.entry)
                .collect();
        }
        let mut list: Vec<(Millis, usize, &HistoryEntry)> = self
            .entries
            .values()
            .enumerate()
            .map(|(i, e)| (e.last_visit, i, e))
            .collect();
        let cmp = |(va, ia, _): &(Millis, usize, &HistoryEntry),
                   (vb, ib, _): &(Millis, usize, &HistoryEntry)| {
            vb.cmp(va).then_with(|| ia.cmp(ib))
        };
        if limit < list.len() {
            list.select_nth_unstable_by(limit, cmp);
            list.truncate(limit);
        }
        list.sort_unstable_by(cmp);
        list.into_iter().map(|(_, _, e)| e).collect()
    }

    pub fn top_sites(&self, limit: usize, now: Millis) -> Vec<&HistoryEntry> {
        if limit == 0 || self.entries.is_empty() {
            return Vec::new();
        }
        if limit <= TOP_K_HEAP_MAX {
            let mut heap: BinaryHeap<TopFrecency<'_>> = BinaryHeap::with_capacity(limit);
            for (idx, entry) in self.entries.values().enumerate() {
                let score = entry.frecency(now);
                if heap.len() < limit {
                    heap.push(TopFrecency { score, idx, entry });
                } else if heap
                    .peek()
                    .is_some_and(|worst| worst.score.total_cmp(&score).is_lt())
                    && let Some(mut worst) = heap.peek_mut()
                {
                    *worst = TopFrecency { score, idx, entry };
                }
            }
            return heap
                .into_sorted_vec()
                .into_iter()
                .map(|t| t.entry)
                .collect();
        }
        let mut list: Vec<(f64, usize, &HistoryEntry)> = self
            .entries
            .values()
            .enumerate()
            .map(|(i, e)| (e.frecency(now), i, e))
            .collect();
        let cmp = |(sa, ia, _): &(f64, usize, &HistoryEntry),
                   (sb, ib, _): &(f64, usize, &HistoryEntry)| {
            sb.total_cmp(sa).then_with(|| ia.cmp(ib))
        };
        if limit < list.len() {
            list.select_nth_unstable_by(limit, cmp);
            list.truncate(limit);
        }
        list.sort_unstable_by(cmp);
        list.into_iter().map(|(_, _, e)| e).collect()
    }

    pub fn search(&self, text: &str, limit: usize) -> Vec<&HistoryEntry> {
        let needle = text.trim().to_lowercase();
        if needle.is_empty() {
            return self.recent(limit);
        }
        if limit == 0 || self.entries.is_empty() {
            return Vec::new();
        }
        let needle_is_ascii = needle.is_ascii();
        let matches = |e: &HistoryEntry| {
            contains_ci(&e.url, &needle, needle_is_ascii)
                || contains_ci(&e.title, &needle, needle_is_ascii)
        };
        if limit <= TOP_K_HEAP_MAX {
            let mut heap: BinaryHeap<TopVisit<'_>> = BinaryHeap::with_capacity(limit);
            for (idx, entry) in self.entries.values().enumerate() {
                if heap.len() == limit
                    && heap
                        .peek()
                        .is_some_and(|worst| entry.last_visit <= worst.last_visit)
                {
                    continue;
                }
                if !matches(entry) {
                    continue;
                }
                if heap.len() < limit {
                    heap.push(TopVisit {
                        last_visit: entry.last_visit,
                        idx,
                        entry,
                    });
                } else if let Some(mut worst) = heap.peek_mut() {
                    *worst = TopVisit {
                        last_visit: entry.last_visit,
                        idx,
                        entry,
                    };
                }
            }
            return heap
                .into_sorted_vec()
                .into_iter()
                .map(|t| t.entry)
                .collect();
        }
        let mut found: Vec<(Millis, usize, &HistoryEntry)> = self
            .entries
            .values()
            .enumerate()
            .filter(|(_, e)| matches(e))
            .map(|(i, e)| (e.last_visit, i, e))
            .collect();
        let cmp = |(va, ia, _): &(Millis, usize, &HistoryEntry),
                   (vb, ib, _): &(Millis, usize, &HistoryEntry)| {
            vb.cmp(va).then_with(|| ia.cmp(ib))
        };
        if limit < found.len() {
            found.select_nth_unstable_by(limit, cmp);
            found.truncate(limit);
        }
        found.sort_unstable_by(cmp);
        found.into_iter().map(|(_, _, e)| e).collect()
    }
}

fn has_time(page: &HistoryEntry, at: Millis) -> bool {
    page.last_visit == at || page.visit_times.contains(&at)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: Millis = 1_795_656_501_578;

    #[test]
    fn visits_accumulate_per_page_and_keep_recent_times() {
        let mut history = History::default();
        for i in 0..60 {
            history.record_visit("https://a.example/x#frag", "A", None, NOW - i);
        }
        history.record_visit(
            "https://a.example/x",
            "",
            Some("https://a.example/f.ico"),
            NOW + 1,
        );
        let entry = history.get("https://a.example/x").unwrap();
        assert_eq!(entry.visits, 61);
        assert_eq!(entry.title, "A");
        assert_eq!(entry.visit_times.len(), MAX_VISIT_TIMES);
        assert_eq!(entry.last_visit, NOW + 1);
        assert_eq!(history.len(), 1);
        history.record_visit("javascript:alert(1)", "x", None, NOW);
        history.record_visit("", "x", None, NOW);
        assert_eq!(history.len(), 1);
    }

    #[test]
    fn frecency_prefers_recent_frequent_pages() {
        let fresh = HistoryEntry {
            url: "a".into(),
            title: String::new(),
            favicon: None,
            visits: 5,
            last_visit: NOW,
            visit_times: vec![NOW],
        };
        let stale = HistoryEntry {
            last_visit: NOW - 200 * DAY_MS,
            visit_times: vec![NOW - 200 * DAY_MS],
            ..fresh.clone()
        };
        assert!(fresh.frecency(NOW) > stale.frecency(NOW));
        let mut history = History::from_entries([
            stale,
            HistoryEntry {
                url: "b".into(),
                ..fresh
            },
        ]);
        assert_eq!(history.top_sites(1, NOW)[0].url, "b");
        assert_eq!(history.search("B", 5).len(), 1);
        assert_eq!(
            history.remove_between(NOW - 300 * DAY_MS, NOW - 100 * DAY_MS),
            1
        );
        assert!(history.remove("b"));
        assert!(history.is_empty());
    }
}
