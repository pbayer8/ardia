use ardia_engine::{ServiceEvent, Services};
use ardia_state::actions::Action;
use ardia_state::history::{HistoryEntry, MAX_ENTRIES, MAX_VISIT_TIMES};
use ardia_state::{BrowserState, ProfileId};
use serde_json::Value;

use crate::coordinator::AppCoordinator;

pub fn is_web_page_url(url: &str) -> bool {
    let lower = url.get(..8).unwrap_or(url).to_ascii_lowercase();
    lower.starts_with("http:") || lower.starts_with("https:") || lower.starts_with("file:")
}

fn text(row: &Value, key: &str) -> String {
    row.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

pub fn engine_entries(answer: &Value) -> Vec<HistoryEntry> {
    let Some(rows) = answer.get("entries").and_then(Value::as_array) else {
        return Vec::new();
    };
    rows.iter()
        .take(MAX_ENTRIES)
        .filter_map(|row| {
            let url = text(row, "u");
            if url.is_empty() || !is_web_page_url(&url) {
                return None;
            }
            let mut visit_times: Vec<i64> = row
                .get("v")
                .and_then(Value::as_array)
                .map(|times| {
                    times
                        .iter()
                        .filter_map(Value::as_f64)
                        .filter(|at| at.is_finite() && *at > 0.0)
                        .map(|at| at as i64)
                        .collect()
                })
                .unwrap_or_default();
            if visit_times.len() > MAX_VISIT_TIMES {
                visit_times.drain(..visit_times.len() - MAX_VISIT_TIMES);
            }
            let visits = row
                .get("n")
                .and_then(Value::as_u64)
                .map_or(visit_times.len() as u32, |n| {
                    n.min(u64::from(u32::MAX)) as u32
                });
            Some(HistoryEntry {
                title: text(row, "t"),
                favicon: None,
                visits,
                last_visit: visit_times.last().copied().unwrap_or(0),
                visit_times,
                url,
            })
        })
        .collect()
}

pub use ardia_state::history::merged_history;

pub(crate) fn event_profile_folder(event: &ServiceEvent) -> &str {
    let named = event
        .payload
        .get("profile")
        .and_then(Value::as_str)
        .or(event.profile.as_deref())
        .unwrap_or_default();
    let trimmed = named.trim_end_matches(['/', '\\']);
    let folder = trimmed
        .rsplit_once(['/', '\\'])
        .map_or(trimmed, |(_, folder)| folder);
    if folder.is_empty() { "Default" } else { folder }
}

fn owners_of(state: &BrowserState, event_folder: &str) -> Vec<ProfileId> {
    let canonical = ardia_state::profiles::history_folder_key(
        &crate::reconcile::chromium_profile_folder(event_folder),
    );
    state
        .profile_order
        .iter()
        .filter(|profile| {
            !profile.is_incognito()
                && ardia_state::profiles::history_folder_key(
                    &crate::reconcile::canonical_profile_folder(state, profile),
                ) == canonical
        })
        .cloned()
        .collect()
}

#[cfg(test)]
fn owner_of(state: &BrowserState, event_folder: &str) -> Option<ProfileId> {
    owners_of(state, event_folder).into_iter().next()
}

fn read_timeline_visits(
    folder: &std::path::Path,
) -> Result<Vec<ardia_state::history::ChromiumVisit>, String> {
    use crate::import_readers::WEBKIT_EPOCH_OFFSET_SECONDS;
    use crate::import_readers::sqlite::Snapshot;
    use ardia_state::history::ChromiumVisit;
    let source = folder.join("History");
    let db = Snapshot::live_read_only(&source)?;
    fn columns(db: &Snapshot, name: &str) -> std::collections::HashSet<String> {
        let mut names = std::collections::HashSet::new();
        let _ = db.query(&format!("PRAGMA table_info({name})"), |row| {
            if let Some(name) = row.text("name") {
                names.insert(name);
            }
            true
        });
        names
    }
    let visit_columns = columns(&db, "visits");
    let context_columns = columns(&db, "context_annotations");
    let annotated = context_columns.contains("tab_id") && context_columns.contains("visit_id");
    let tab = if annotated { "c.tab_id" } else { "NULL" };
    let grouped = if annotated && context_columns.contains("context_annotation_flags") {
        "(c.context_annotation_flags & 2)"
    } else {
        "NULL"
    };
    let window = if annotated && context_columns.contains("window_id") {
        "c.window_id"
    } else {
        "NULL"
    };
    let join = if annotated {
        "LEFT JOIN context_annotations c ON c.visit_id = v.id"
    } else {
        ""
    };
    let duration = if visit_columns.contains("visit_duration") {
        "v.visit_duration"
    } else {
        "0"
    };
    let opener = if visit_columns.contains("opener_visit") {
        "v.opener_visit"
    } else {
        "NULL"
    };
    let query = format!("SELECT v.id, u.url, v.visit_time, {duration} AS duration, {opener} AS opener, {tab} AS tab, {window} AS win, {grouped} AS grouped
        FROM visits v JOIN urls u ON u.id = v.url {join}
        WHERE u.hidden = 0 AND (v.transition & 536870912) != 0 AND (v.transition & 255) NOT IN (3, 4)
        AND ({tab} > 0 OR {duration} > 0)
        ORDER BY v.visit_time DESC LIMIT 100000");
    let mut records = Vec::new();
    db.query(&query, |row| {
        if let Some(url) = row.text("url").filter(|url| is_web_page_url(url))
            && let Some(id) = row.int("id")
            && let Some(at) = row
                .int("visit_time")
                .map(|t| t / 1000 - WEBKIT_EPOCH_OFFSET_SECONDS * 1000)
                .filter(|at| *at > 0)
        {
            records.push(ChromiumVisit {
                page: ardia_state::omnibox::suggest::page_key(&url),
                url,
                id,
                at,
                tab: row.int("tab").filter(|id| *id > 0),
                window: row.int("win").filter(|id| *id > 0),
                opener: row.int("opener").filter(|id| *id > 0),
                duration: row.int("duration").unwrap_or(0).max(0) / 1000,
                grouped_at_visit: row.int("grouped").map(|grouped| grouped != 0),
            });
        }
        true
    })?;
    Ok(records)
}

pub(crate) struct TimelineRead {
    ticket: u64,
    generation: u64,
    retry: Option<std::time::Instant>,
}

impl AppCoordinator {
    fn retry_timeline_read(&self, profile: &ProfileId, ticket: u64) {
        let wait = std::time::Duration::from_secs(5);
        {
            let mut bridge = self.bridge.lock();
            let Some(read) = bridge.timeline_reads.get_mut(profile) else {
                return;
            };
            if read.ticket != ticket || read.retry.is_some() {
                return;
            }
            read.retry = Some(std::time::Instant::now() + wait);
        }
        let weak = self.weak();
        self.spawn(async move {
            let _ = crate::counted::sleep_under("history timeline refresh", wait).await;
            if let Some(me) = weak.upgrade() {
                me.wake();
            }
        });
    }

    fn load_timeline_layouts(&self, state: &BrowserState) {
        let Some(root) = &self.config.data_dir else {
            return;
        };
        let inspecting: std::collections::HashSet<_> = state
            .windows
            .values()
            .filter_map(|window| {
                let tab = state.tabs.get(window.active_tab()?)?;
                (tab.url.starts_with("ardia://history") && !tab.profile_id.is_incognito())
                    .then_some(tab.profile_id.clone())
            })
            .collect();
        self.bridge
            .lock()
            .timeline_layout_reads
            .retain(|id, _| inspecting.contains(id));
        for profile in inspecting {
            let history = state.history_of(&profile);
            if history.is_some_and(|h| !h.can_import_layout(&profile)) {
                continue;
            }
            let version = history.map_or(0, |h| h.deletion_version());
            let generation = {
                let mut bridge = self.bridge.lock();
                let generation = bridge.profile_generation(&profile);
                if bridge.timeline_layout_reads.get(&profile) == Some(&(generation, version)) {
                    continue;
                }
                bridge
                    .timeline_layout_reads
                    .insert(profile.clone(), (generation, version));
                generation
            };
            let (sender, receiver) = futures::channel::oneshot::channel();
            let data = ardia_state::persistence::DataDir::new(root.clone());
            let author = profile.clone();
            let started = crate::counted::thread_under(
                "ardia-history-layout",
                crate::counted::token(),
                move || {
                    let snapshots =
                        crate::history_layout::read(&data, &author, ardia_state::store::now_ms());
                    let _ = sender.send(snapshots);
                },
            );
            if started.is_err() {
                self.bridge.lock().timeline_layout_reads.remove(&profile);
                continue;
            }
            let weak = self.weak();
            self.spawn(async move {
                let Ok(snapshots) = receiver.await else {
                    return;
                };
                let Some(me) = weak.upgrade() else { return };
                let current = me.store.snapshot();
                let valid_request = {
                    let bridge = me.bridge.lock();
                    bridge.profile_generation(&profile) == generation
                        && bridge.timeline_layout_reads.get(&profile)
                            == Some(&(generation, version))
                };
                if !snapshots.is_empty()
                    && valid_request
                    && current.settings.history_time_machine
                    && current.profiles.contains_key(&profile)
                    && current.history_of(&profile).is_none_or(|h| {
                        h.can_import_layout(&profile) && h.deletion_version() == version
                    })
                {
                    me.dispatch_quietly(Action::ImportTimelineSnapshots {
                        profile,
                        snapshots,
                        deletion_version: version,
                    });
                }
            });
        }
    }

    pub(crate) fn load_timeline_visits(&self) {
        let state = self.store.snapshot();
        if !state.settings.history_time_machine {
            let mut bridge = self.bridge.lock();
            bridge.timeline_reads.clear();
            bridge.timeline_layout_reads.clear();
            return;
        }
        self.load_timeline_layouts(&state);
        let inspecting: std::collections::HashSet<_> = state
            .windows
            .values()
            .filter_map(|window| {
                let tab = state.tabs.get(window.active_tab()?)?;
                (tab.url.starts_with("ardia://history")
                    && state.exclusive_timeline_history(&tab.profile_id))
                .then_some(&tab.profile_id)
            })
            .collect();
        self.bridge
            .lock()
            .timeline_reads
            .retain(|profile, _| inspecting.contains(profile));
        for profile in inspecting {
            let Some(history) = state.history_of(profile) else {
                continue;
            };
            let deletion_version = history.deletion_version();
            let generation = {
                let bridge = self.bridge.lock();
                let generation = bridge.profile_generation(profile);
                if bridge.timeline_reads.get(profile).is_some_and(|r| {
                    r.generation == generation
                        && r.retry.is_none_or(|at| std::time::Instant::now() < at)
                }) {
                    continue;
                }
                generation
            };
            let Some(folder) = self.service_profile_dir(profile) else {
                continue;
            };
            let ticket = {
                let mut bridge = self.bridge.lock();
                if bridge.timeline_history_changed.remove(profile) {
                    bridge.history_loaded.remove(profile);
                }
                bridge.next_timeline_read = bridge.next_timeline_read.wrapping_add(1);
                let ticket = bridge.next_timeline_read;
                bridge.timeline_reads.insert(
                    profile.clone(),
                    TimelineRead {
                        ticket,
                        generation,
                        retry: None,
                    },
                );
                ticket
            };
            let me = self.weak();
            let (send, receive) = futures::channel::oneshot::channel();
            let source = std::path::PathBuf::from(&folder);
            let _ = crate::counted::thread_under(
                "ardia-history-timeline",
                crate::counted::token(),
                move || {
                    let _ = send.send(read_timeline_visits(&source));
                },
            );
            let profile = profile.clone();
            self.spawn(async move {
                let result = receive.await;
                let Some(me) = me.upgrade() else { return };
                let current = me.store.snapshot();
                let current_source = current.settings.history_time_machine
                    && current.exclusive_timeline_history(&profile)
                    && me.bridge.lock().profile_generation(&profile) == generation
                    && me.service_profile_dir(&profile).as_deref() == Some(folder.as_str());
                let current_version = current
                    .history_of(&profile)
                    .map_or(0, |h| h.deletion_version());
                if !me
                    .bridge
                    .lock()
                    .timeline_reads
                    .get(&profile)
                    .is_some_and(|r| r.ticket == ticket)
                {
                    return;
                }
                if !current_source
                    || !matches!(result, Ok(Ok(_)))
                    || current_version != deletion_version
                {
                    me.retry_timeline_read(&profile, ticket);
                    return;
                }
                if let Ok(Ok(visits)) = result {
                    me.dispatch_quietly(Action::SetTimelineVisits {
                        profile,
                        visits,
                        deletion_version,
                    });
                }
            });
        }
    }

    pub(crate) fn load_engine_history(&self) {
        let state = self.store.snapshot();
        for profile in state.profile_order.iter() {
            if profile.is_incognito() || self.engine_profile(profile).is_none() {
                continue;
            }
            let started = {
                let mut bridge = self.bridge.lock();
                if bridge.timeline_history_changed.contains(profile)
                    && !bridge.timeline_reads.contains_key(profile)
                    && state.windows.values().any(|w| {
                        w.active_tab()
                            .and_then(|id| state.tabs.get(id))
                            .is_some_and(|t| {
                                &t.profile_id == profile && t.url.starts_with("ardia://history")
                            })
                    })
                {
                    bridge.timeline_history_changed.remove(profile);
                    bridge.history_loaded.remove(profile);
                }
                bridge.history_loaded.insert(profile.clone())
            };
            if !started {
                continue;
            }
            let (Some(engine), Some(profile_dir)) =
                (self.engine(), self.service_profile_dir(profile))
            else {
                self.bridge.lock().history_loaded.remove(profile);
                continue;
            };
            let deletion_version = state
                .history_of(profile)
                .map_or(0, |history| history.deletion_version());
            let expected_folder = crate::reconcile::canonical_profile_folder(&state, profile);
            let expected_gen = self.bridge.lock().profile_generation(profile);
            let watch = Services::new(engine.as_ref(), &profile_dir)
                .history()
                .watch();
            let query = Services::new(engine.as_ref(), &profile_dir)
                .history()
                .query(MAX_ENTRIES as u32, MAX_VISIT_TIMES as u32);
            let me = self.weak();
            let profile = profile.clone();
            self.spawn(async move {
                let _ = watch.await;
                let answer = query.await;
                let Some(me) = me.upgrade() else {
                    return;
                };
                let current_state = me.store.snapshot();
                if !current_state.profiles.contains_key(&profile)
                    || crate::reconcile::canonical_profile_folder(&current_state, &profile)
                        != expected_folder
                    || me.bridge.lock().profile_generation(&profile) != expected_gen
                {
                    return;
                }
                match answer {
                    Ok(answer) => {
                        let engine = engine_entries(&answer);
                        if current_state
                            .history_of(&profile)
                            .map_or(0, |h| h.deletion_version())
                            != deletion_version
                        {
                            me.bridge.lock().history_loaded.remove(&profile);
                            return;
                        }
                        me.dispatch_quietly(Action::MergeEngineHistory {
                            entries: engine,
                            profile,
                            deletion_version,
                        });
                    }
                    Err(problem) => {
                        log::warn!("{profile}'s history couldn't be read: {problem}");
                    }
                }
            });
        }
    }

    pub(crate) fn engine_history_changed(&self, event: &ServiceEvent) {
        let state = self.store.snapshot();
        let event_folder = event_profile_folder(event);
        let owners = owners_of(&state, event_folder);
        if owners.is_empty() {
            return;
        }
        let Some(changes) = event.payload.get("changes").and_then(Value::as_array) else {
            return;
        };
        if changes
            .iter()
            .any(|change| change.get("kind").and_then(Value::as_str) == Some("visit"))
        {
            for owner in &owners {
                let ticket = {
                    let mut bridge = self.bridge.lock();
                    bridge.timeline_history_changed.insert(owner.clone());
                    bridge.timeline_reads.get(owner).map(|r| r.ticket)
                };
                if let Some(ticket) = ticket {
                    self.retry_timeline_read(owner, ticket);
                }
            }
        }
        let mut distinct_owners: Vec<ProfileId> = Vec::new();
        let mut seen_keys: std::collections::HashSet<String> = std::collections::HashSet::new();
        for profile in &owners {
            if seen_keys.insert(state.engine_profile(profile)) {
                distinct_owners.push(profile.clone());
            }
        }
        for change in changes {
            if change.get("kind").and_then(Value::as_str) != Some("deleted") {
                continue;
            }
            if change.get("all").and_then(Value::as_bool) == Some(true) {
                let mut bridge = self.bridge.lock();
                for profile in &owners {
                    bridge.history_loaded.remove(profile);
                }
                drop(bridge);
                for profile in &distinct_owners {
                    self.dispatch_quietly(Action::ClearChromiumHistory {
                        profile: profile.clone(),
                    });
                }
                continue;
            }
            let urls: Vec<String> = change
                .get("urls")
                .and_then(Value::as_array)
                .map(|urls| {
                    urls.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            if !urls.is_empty() {
                for profile in &distinct_owners {
                    self.dispatch_quietly(Action::RemoveHistoryPages {
                        profile: profile.clone(),
                        urls: urls.clone(),
                    });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_engine_event_names_its_profile_by_folder_and_finds_its_owner() {
        let state = BrowserState::from_session(
            ardia_state::persistence::session::SessionData::fresh(
                ardia_state::persistence::session::LoadOptions::default(),
            ),
            1_795_000_000_000,
        );
        let default = state.profile_order[0].clone();
        let folder = "/Users/me/Library/Application Support/com.ardia.browser/Chromium/Default";
        let event = ServiceEvent {
            topic: "history.changed".into(),
            profile: Some(folder.into()),
            off_the_record: false,
            payload: json!({ "profile": folder, "changes": [] }),
        };
        assert_eq!(event_profile_folder(&event), "Default");
        assert_eq!(
            owner_of(&state, event_profile_folder(&event)),
            Some(default)
        );
        let prefixed_default = ServiceEvent {
            topic: "history.changed".into(),
            profile: Some("/data/Chromium/Profile Default".into()),
            off_the_record: false,
            payload: json!({ "profile": "/data/Chromium/Profile Default", "changes": [] }),
        };
        assert_eq!(event_profile_folder(&prefixed_default), "Profile Default");
        assert_eq!(
            owner_of(&state, event_profile_folder(&prefixed_default)),
            None
        );
    }

    #[test]
    fn engine_rows_become_history_entries() {
        let answer = json!({ "entries": [
            { "u": "https://a.example/", "t": "A", "n": 3, "v": [10, 20, 30] },
            { "u": "chrome://settings", "t": "Settings", "n": 1, "v": [5] },
            { "u": "file:///tmp/x.html", "t": "", "n": 1, "v": [7] },
            { "t": "no url" }
        ]});
        let entries = engine_entries(&answer);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].last_visit, 30);
        assert_eq!(entries[0].visits, 3);
        assert!(engine_entries(&json!({})).is_empty());
    }

    #[test]
    fn newer_app_visits_win_the_merge() {
        let engine = vec![HistoryEntry {
            url: "https://a.example/".into(),
            title: "Old".into(),
            favicon: None,
            visits: 1,
            last_visit: 10,
            visit_times: vec![10],
        }];
        let kept = vec![HistoryEntry {
            url: "https://a.example/".into(),
            title: "New".into(),
            favicon: None,
            visits: 2,
            last_visit: 20,
            visit_times: vec![10, 20],
        }];
        let merged = merged_history(engine, &kept);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].title, "New");

        let fragment_newer = vec![HistoryEntry {
            url: "https://example.com/docs#intro".into(),
            title: "Intro".into(),
            favicon: None,
            visits: 1,
            last_visit: 30,
            visit_times: vec![30],
        }];
        let base_older = vec![HistoryEntry {
            url: "https://example.com/docs".into(),
            title: "Docs".into(),
            favicon: Some("https://example.com/fav.ico".into()),
            visits: 1,
            last_visit: 10,
            visit_times: vec![10],
        }];
        let combined = merged_history(fragment_newer.clone(), &base_older);
        assert_eq!(combined.len(), 1);
        assert_eq!(combined[0].url, "https://example.com/docs#intro");
        assert_eq!(combined[0].title, "Intro");
        assert_eq!(
            combined[0].favicon.as_deref(),
            Some("https://example.com/fav.ico")
        );
        assert_eq!(combined[0].visit_times, vec![10, 30]);
        assert_eq!(combined[0].visits, 2);

        let replaced = merged_history(base_older, &fragment_newer);
        assert_eq!(replaced.len(), 1);
        assert_eq!(replaced[0].url, "https://example.com/docs#intro");
        assert_eq!(replaced[0].title, "Intro");
        assert_eq!(
            replaced[0].favicon.as_deref(),
            Some("https://example.com/fav.ico")
        );
        assert_eq!(replaced[0].visit_times, vec![10, 30]);
        assert_eq!(replaced[0].visits, 2);
    }
}
