use super::*;
use crate::persistence::{DataDir, Limits, PersistError};
use crate::state::BrowserState;
use sha2::{Digest, Sha256};
use std::io::{self, Write};
use std::sync::Weak;

pub(super) mod restarts;
#[cfg(test)]
mod tests;

const MAX_BYTES: usize = Limits::DOCUMENT.max_bytes;

#[derive(Deserialize)]
struct Saved {
    version: u8,
    profile: ProfileId,
    observed_at: Millis,
    #[serde(default)]
    epoch: u64,
    layout_consumed: bool,
    #[serde(default)]
    redacted: bool,
    visits: Vec<AttributedVisit>,
    layouts: Vec<HistoryLayoutSnapshot>,
}

#[derive(Clone, Debug)]
struct Stamp {
    visits: Weak<VecDeque<AttributedVisit>>,
    layouts: Weak<HashMap<ProfileId, Vec<HistoryLayoutSnapshot>>>,
    epoch: u64,
    consumed: bool,
    redacted: bool,
}

impl Stamp {
    fn new(h: &History, p: &ProfileId) -> Self {
        Self {
            visits: Arc::downgrade(&h.tab_visits),
            layouts: Arc::downgrade(&h.layouts),
            epoch: h.journal_epochs.get(p).copied().unwrap_or(0),
            consumed: !h.can_import_layout(p),
            redacted: h.passive_capture_blocked(p),
        }
    }

    fn matches(&self, other: &Self) -> bool {
        self.epoch == other.epoch
            && self.redacted == other.redacted
            && self.consumed == other.consumed
            && self.visits.ptr_eq(&other.visits)
            && self.layouts.ptr_eq(&other.layouts)
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct JournalFiles {
    seen: HashMap<ProfileId, Option<Stamp>>,
    origins: Weak<std::collections::BTreeMap<String, Option<ProfileId>>>,
}

fn name(profile: &ProfileId) -> String {
    format!(
        "time-machine-{:x}.json",
        Sha256::digest(profile.as_str().as_bytes())
    )
}

fn deletion_marker(profile: &ProfileId) -> String {
    format!("{}.clear", name(profile))
}

fn same_lifetime(saved: &TabVisit, resumed: &TabVisit, live: Option<&crate::tabs::Tab>) -> bool {
    saved.generation == resumed.generation
        && (saved.opened_at == resumed.opened_at
            || saved.opening_recorded
                && !resumed.opening_recorded
                && resumed.opened_at == resumed.at
                && live.is_some_and(|tab| tab.created_at == saved.opened_at))
}

fn save_origins(dir: &DataDir, state: &BrowserState) -> Result<(), PersistError> {
    dir.write_private_atomic(
        "time-machine-origins.json",
        &serde_json::to_vec(&*state.history_folder_owners).map_err(io::Error::other)?,
    )
}

pub(crate) fn guard_deletions(
    dir: &DataDir,
    before: &BrowserState,
    after: &mut BrowserState,
) -> Result<(), PersistError> {
    if !Arc::ptr_eq(&before.history_folder_owners, &after.history_folder_owners)
        && before.history_folder_owners != after.history_folder_owners
    {
        save_origins(dir, after)?;
    }
    if Arc::ptr_eq(&before.history, &after.history)
        && Arc::ptr_eq(&before.profiles, &after.profiles)
    {
        return Ok(());
    }
    let mut owners = Vec::new();
    for p in before
        .profiles
        .keys()
        .chain(
            after
                .profiles
                .keys()
                .filter(|p| !before.profiles.contains_key(*p)),
        )
        .filter(|p| !p.is_incognito())
    {
        let before_h = before.history_of(p);
        let old = before_h.map_or(0, |h| h.deletion_version());
        let gone = !after.profiles.contains_key(p);
        if gone
            || after
                .history_of(p)
                .is_some_and(|h| h.deletion_version() > old)
        {
            let epoch = before_h
                .and_then(|h| h.journal_epochs.get(p))
                .copied()
                .unwrap_or(0)
                .saturating_add(1);
            dir.write_private_atomic(&deletion_marker(p), &epoch.to_le_bytes())?;
            if !gone {
                owners.push((p.clone(), after.engine_profile(p), epoch));
            }
        }
    }
    for (p, key, epoch) in owners {
        let h = Arc::make_mut(Arc::make_mut(&mut after.history).entry(key).or_default());
        Arc::make_mut(&mut h.journal_epochs).insert(p, epoch);
    }
    Ok(())
}

struct BoundedRow {
    data: Vec<u8>,
    limit: usize,
}

impl Write for BoundedRow {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.limit.saturating_sub(self.data.len()) {
            return Err(io::Error::other("journal row limit"));
        }
        self.data.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn append_array<T: Serialize>(
    out: &mut Vec<u8>,
    newest_first: impl Iterator<Item = T>,
    limit: usize,
) {
    let mut rows = Vec::new();
    let mut left = limit;
    for item in newest_first {
        let mut row = BoundedRow {
            data: Vec::new(),
            limit: left.saturating_sub(1),
        };
        if serde_json::to_writer(&mut row, &item).is_err() {
            break;
        }
        left = left.saturating_sub(row.data.len() + 1);
        rows.push(row.data);
    }
    out.push(b'[');
    for (i, row) in rows.into_iter().rev().enumerate() {
        if i != 0 {
            out.push(b',');
        }
        out.extend_from_slice(&row);
    }
    out.push(b']');
}

impl JournalFiles {
    pub(crate) fn load(&mut self, dir: &DataDir, state: &mut BrowserState, now: Millis) {
        match dir.read("time-machine-origins.json", Limits::CONFIG.max_bytes) {
            Ok(None) => {}
            Ok(Some(bytes)) => {
                if let Ok(owners) = serde_json::from_slice::<
                    std::collections::BTreeMap<String, Option<ProfileId>>,
                >(&bytes)
                {
                    let mut canonical = std::collections::BTreeMap::new();
                    for (folder, owner) in owners {
                        canonical
                            .entry(crate::profiles::history_folder_key(&folder))
                            .and_modify(|previous| {
                                if previous != &owner {
                                    *previous = None;
                                }
                            })
                            .or_insert(owner);
                    }
                    state.history_folder_owners = Arc::new(canonical);
                    self.origins = Arc::downgrade(&state.history_folder_owners);
                } else {
                    Arc::make_mut(&mut state.history_folder_owners).insert("*".into(), None);
                }
            }
            Err(_) => {
                Arc::make_mut(&mut state.history_folder_owners).insert("*".into(), None);
            }
        }
        state.remember_history_folders(&BrowserState::default());
        if !self
            .origins
            .ptr_eq(&Arc::downgrade(&state.history_folder_owners))
            && !state.history_folder_owners.is_empty()
            && save_origins(dir, state).is_err()
        {
            Arc::make_mut(&mut state.history_folder_owners).insert("*".into(), None);
        }
        let owners: Vec<_> = state
            .profiles
            .keys()
            .filter(|p| !p.is_incognito())
            .map(|p| (p.clone(), state.engine_profile(p)))
            .collect();
        for (profile, engine) in owners {
            let read = dir.read(&name(&profile), MAX_BYTES);
            let marker = dir.read(&deletion_marker(&profile), 8);
            let epoch = match &marker {
                Ok(None) => Some(0),
                Ok(Some(bytes)) => <[u8; 8]>::try_from(bytes.as_slice())
                    .ok()
                    .map(u64::from_le_bytes),
                Err(_) => None,
            };
            if matches!(&read, Ok(None)) && matches!(&marker, Ok(None)) {
                continue;
            }
            let saved = read
                .ok()
                .flatten()
                .and_then(|b| serde_json::from_slice::<Saved>(&b).ok())
                .filter(|s| {
                    s.version == 1
                        && epoch == Some(s.epoch)
                        && s.profile == profile
                        && s.visits.len() <= MAX_TAB_VISITS
                        && s.layouts.len() <= 128
                });
            let h = Arc::make_mut(Arc::make_mut(&mut state.history).entry(engine).or_default());
            let current = h
                .tab_visits
                .iter()
                .filter(|r| r.visit.profile == profile && r.visit.ended.is_none())
                .cloned()
                .collect::<Vec<_>>();
            h.forget_tab_visits_for(&profile);
            h.initialize_profile(profile.clone());
            h.deletion_version = h.deletion_version.max(epoch.unwrap_or(1));
            if let Some(epoch) = epoch {
                Arc::make_mut(&mut h.journal_epochs).insert(profile.clone(), epoch);
            }
            let mut restored = History::default();
            if let Some(saved) = saved {
                if saved.redacted {
                    Arc::make_mut(&mut h.redacted).insert(profile.clone());
                }
                if saved.layout_consumed {
                    h.import_layout(profile.clone(), saved.layouts, now);
                }
                for mut row in saved.visits {
                    let v = &row.visit;
                    if v.profile != profile
                        || !(1..=now).contains(&v.at)
                        || !(1..=v.at).contains(&v.opened_at)
                        || v.tab.as_str().is_empty()
                        || v.placement.window.as_str().is_empty()
                    {
                        continue;
                    }
                    row.page = page_key(&v.url).into();
                    let v = Arc::make_mut(&mut row.visit);
                    v.moves.retain(|(t, _)| (v.at..=now).contains(t));
                    v.moves.sort_by_key(|(t, _)| *t);
                    v.limit_moves();
                    Arc::make_mut(&mut restored.tab_visits).push_back(row);
                }
                let evidence = restarts::RestartEvidence::new(
                    &profile,
                    h.layouts.get(&profile).map_or(&[], Vec::as_slice),
                    &state.closed,
                    &restored.tab_visits,
                );
                let blocked = h.passive_capture_blocked(&profile);
                for row in Arc::make_mut(&mut restored.tab_visits) {
                    Arc::make_mut(&mut row.visit).retain_restart_gaps(
                        |v, window, observed, end| evidence.allows(v, window, observed, end),
                    );
                }
                let resumed: HashMap<_, _> =
                    current.iter().map(|r| (&r.visit.tab, &r.visit)).collect();
                let cut = saved.observed_at.saturating_add(1).min(now);
                restored.interrupt_recording(cut, |v| {
                    let next = resumed.get(&v.tab)?;
                    if blocked
                        || v.url != next.url
                        || !same_lifetime(v, next, state.tabs.get(&v.tab).map(AsRef::as_ref))
                    {
                        return None;
                    }
                    let left = v
                        .moves
                        .last()
                        .map_or(Some((v.at, &v.placement)), |(at, p)| {
                            p.as_ref().map(|p| (*at, p))
                        })?;
                    (left.0 < cut
                        && cut < next.at
                        && left.1.window == next.placement.window
                        && evidence.allows(v, &left.1.window, left.0, next.at))
                    .then_some(next.at)
                });
            } else {
                Arc::make_mut(&mut h.redacted).insert(profile.clone());
                h.import_layout(profile.clone(), Vec::new(), now);
            }
            for row in current {
                if h.passive_capture_blocked(&profile) {
                    continue;
                }
                let v = &row.visit;
                let previous = Arc::make_mut(&mut restored.tab_visits)
                    .iter_mut()
                    .rev()
                    .find(|r| r.visit.tab == v.tab && r.visit.generation == v.generation);
                if let Some(previous) = previous
                    && previous.visit.ended.is_none()
                    && previous.visit.url == v.url
                    && same_lifetime(
                        &previous.visit,
                        v,
                        state.tabs.get(&v.tab).map(AsRef::as_ref),
                    )
                {
                    let original = Arc::make_mut(&mut previous.visit);
                    original.moves.push((v.at, Some(v.placement.clone())));
                    original.limit_moves();
                } else if !h.passive_capture_blocked(&profile) {
                    Arc::make_mut(&mut restored.tab_visits).push_back(row);
                }
            }
            let records = Arc::make_mut(&mut h.tab_visits);
            records.extend(restored.tab_visits.iter().cloned());
            records.make_contiguous().sort_by_key(|r| r.visit.at);
            let over = records.len().saturating_sub(MAX_TAB_VISITS);
            records.drain(..over);
            self.seen.insert(profile, None);
        }
    }

    pub(crate) fn save(
        &mut self,
        dir: &DataDir,
        state: &BrowserState,
        at: Millis,
    ) -> Result<(), PersistError> {
        let removed: Vec<_> = self
            .seen
            .keys()
            .filter(|p| !state.profiles.contains_key(*p))
            .cloned()
            .collect();
        for profile in removed {
            let path = dir.path(&name(&profile))?;
            dir.fence().commit(|| match std::fs::remove_file(&path) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
                result => result,
            })?;
            self.seen.remove(&profile);
        }
        for profile in state.profiles.keys().filter(|p| !p.is_incognito()) {
            let Some(h) = state.history_of(profile) else {
                continue;
            };
            if !h.initialized(profile)
                && h.can_import_layout(profile)
                && !h.tab_visits.iter().any(|r| &r.visit.profile == profile)
            {
                continue;
            }
            let stamp = Stamp::new(h, profile);
            if self
                .seen
                .get(profile)
                .and_then(Option::as_ref)
                .is_some_and(|seen| seen.matches(&stamp))
            {
                continue;
            }
            let mut data = serde_json::to_vec(&serde_json::json!({"version":1, "profile":profile, "observed_at":at, "layout_consumed":stamp.consumed, "redacted":stamp.redacted, "epoch":stamp.epoch})).map_err(io::Error::other)?;
            data.pop();
            data.extend_from_slice(b",\"visits\":");
            let remaining = MAX_BYTES.saturating_sub(data.len() + 16);
            append_array(
                &mut data,
                h.tab_visits
                    .iter()
                    .rev()
                    .filter(|r| &r.visit.profile == profile),
                remaining * 3 / 4,
            );
            data.extend_from_slice(b",\"layouts\":");
            let remaining = MAX_BYTES.saturating_sub(data.len() + 3);
            append_array(
                &mut data,
                h.layouts.get(profile).into_iter().flatten().rev(),
                remaining,
            );
            data.push(b'}');
            dir.write_private_atomic(&name(profile), &data)?;
            self.seen.insert(profile.clone(), Some(stamp));
        }
        Ok(())
    }
}
