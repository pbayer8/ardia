use super::*;
use crate::ids::DownloadId;

impl Tx<'_> {
    pub(super) fn upsert_download(&mut self, download: Box<Download>) -> Result<(), ActionError> {
        let listed = self.s.downloads.get(download.id.as_str()).is_some();
        let ended = self.s.downloads.has_ended(download.id.as_str());
        if !listed
            && let Some(session) = crate::downloads::download_session(self.s, &download)
            && (ended || !crate::downloads::private_session_open(self.s, &session))
        {
            if !ended {
                Arc::make_mut(&mut self.s.downloads).end(download.id.clone());
                self.out.changes.in_memory = true;
                if download.is_active() {
                    self.out.ended_downloads.push(*download);
                }
            }
            return Ok(());
        }
        Arc::make_mut(&mut self.s.downloads).upsert(*download);
        self.out.changes.note(Topics::DOWNLOADS, false);
        Ok(())
    }

    pub(super) fn remove_download(&mut self, id: String) -> Result<(), ActionError> {
        if Arc::make_mut(&mut self.s.downloads).remove(&id) {
            self.out.changes.note(Topics::DOWNLOADS, false);
        }
        Ok(())
    }

    pub(super) fn clear_downloads(&mut self, window: Option<WindowId>) -> Result<(), ActionError> {
        let shown: HashSet<DownloadId> = self
            .s
            .downloads
            .items()
            .iter()
            .filter(|d| {
                window
                    .as_ref()
                    .is_none_or(|w| crate::downloads::download_visible_in(self.s, d, w))
            })
            .map(|d| d.id.clone())
            .collect();
        let cleared =
            Arc::make_mut(&mut self.s.downloads).clear_inactive_where(|d| shown.contains(&d.id));
        if cleared > 0 {
            self.out.changes.note(Topics::DOWNLOADS, false);
        }
        Ok(())
    }

    pub(super) fn end_private_downloads(&mut self, profile: &ProfileId) {
        let Some(session) = crate::downloads::private_session(self.s, profile) else {
            return;
        };
        if crate::downloads::private_session_open(self.s, &session) {
            return;
        }
        let ending: HashSet<DownloadId> = self
            .s
            .downloads
            .items()
            .iter()
            .filter(|d| {
                crate::downloads::download_session(self.s, d).as_deref() == Some(session.as_str())
            })
            .map(|d| d.id.clone())
            .collect();
        if ending.is_empty() {
            return;
        }
        let forgotten =
            Arc::make_mut(&mut self.s.downloads).forget_ended(|d| ending.contains(&d.id));
        self.out
            .ended_downloads
            .extend(forgotten.into_iter().filter(Download::is_active));
        self.out.changes.note(Topics::DOWNLOADS, false);
    }

    pub(super) fn record_visit(
        &mut self,
        profile: ProfileId,
        url: String,
        title: String,
        favicon: Option<String>,
    ) -> Result<(), ActionError> {
        if profile.is_incognito() {
            return Ok(());
        }
        let now = self.now;
        self.history_mut(&profile)
            .record_visit(&url, &title, favicon.as_deref(), now);
        Ok(())
    }

    pub(super) fn record_tab_visit(
        &mut self,
        id: &TabId,
        engine: PageEngine,
        profile: ProfileId,
        url: String,
        title: String,
        favicon: Option<String>,
    ) -> Result<(), ActionError> {
        let Some(tab) = self
            .s
            .tabs
            .get(id)
            .filter(|t| t.profile_id == profile && !t.history_transient() && !t.is_incognito())
        else {
            return Ok(());
        };
        if !self.s.settings.history_time_machine {
            return self.record_visit(profile, url, title, favicon);
        }
        let mut visit = timeline_visit(self.s, tab, self.now, engine, false);
        visit.title = title;
        visit.url = url.clone();
        visit.favicon = favicon.clone();
        self.history_mut(&profile)
            .record_tab_visit(&url, visit, favicon.as_deref());
        Ok(())
    }

    pub(super) fn remove_history(
        &mut self,
        profile: ProfileId,
        url: String,
    ) -> Result<(), ActionError> {
        self.history_mut(&profile).remove(&url);
        self.edit_typed_redirects(&profile, |list, engine| {
            list.remove_urls(engine, std::slice::from_ref(&url))
        });
        Ok(())
    }

    pub(super) fn remove_history_pages(
        &mut self,
        profile: ProfileId,
        urls: Vec<String>,
    ) -> Result<(), ActionError> {
        self.history_mut(&profile).remove_pages(&urls);
        self.edit_typed_redirects(&profile, |list, engine| list.remove_urls(engine, &urls));
        Ok(())
    }

    pub(super) fn edit_typed_redirects(
        &mut self,
        profile: &ProfileId,
        edit: impl FnOnce(&mut crate::omnibox::typed_redirects::TypedRedirects, &str) -> bool,
    ) {
        let engine = self.s.engine_profile(profile);
        let mut next = (*self.s.typed_redirects).clone();
        if edit(&mut next, &engine) {
            self.s.typed_redirects = Arc::new(next);
            self.out.changes.note(Topics::TYPED_REDIRECTS, false);
        }
    }

    pub(super) fn record_typed_redirect(
        &mut self,
        profile: &ProfileId,
        visit: crate::omnibox::typed_redirects::RedirectVisit<'_>,
    ) -> Result<(), ActionError> {
        if profile.is_incognito() || !self.s.settings.command_bar_history {
            return Ok(());
        }
        self.edit_typed_redirects(profile, |list, engine| list.upsert(engine, visit));
        Ok(())
    }

    pub(super) fn replace_history(
        &mut self,
        profile: ProfileId,
        entries: Vec<crate::history::HistoryEntry>,
    ) -> Result<(), ActionError> {
        if profile.is_incognito() {
            return Ok(());
        }
        self.history_mut(&profile).replace_entries(entries);
        Ok(())
    }

    pub(super) fn clear_history(
        &mut self,
        profile: ProfileId,
        since: Option<Millis>,
        until: Millis,
    ) -> Result<(), ActionError> {
        self.history_mut(&profile)
            .remove_between(since.unwrap_or(Millis::MIN), until.saturating_add(1));
        self.edit_typed_redirects(&profile, |list, engine| {
            list.clear_between(engine, since, until)
        });
        Ok(())
    }

    pub(super) fn add_bookmark(
        &mut self,
        profile: ProfileId,
        parent: Option<BookmarkId>,
        title: String,
        url: String,
    ) -> Result<(), ActionError> {
        let now = self.now;
        let ids = self.ids;
        let tree = self.bookmarks_mut(&profile);
        let parent = parent.unwrap_or_else(|| tree.bar());
        tree.add_url(ids, &parent, None, &title, &url, now)?;
        Ok(())
    }

    pub(super) fn remove_bookmark(
        &mut self,
        profile: ProfileId,
        id: BookmarkId,
    ) -> Result<(), ActionError> {
        self.bookmarks_mut(&profile).remove(id.as_str())?;
        Ok(())
    }

    pub(super) fn move_bookmark(
        &mut self,
        profile: ProfileId,
        id: BookmarkId,
        parent: BookmarkId,
        index: Option<usize>,
    ) -> Result<(), ActionError> {
        self.bookmarks_mut(&profile)
            .move_node(id.as_str(), &parent, index)?;
        Ok(())
    }

    pub(super) fn set_air_traffic(&mut self, config: AirTrafficConfig) -> Result<(), ActionError> {
        self.s.air_traffic = Arc::new(config);
        self.out.changes.note(Topics::AIR_TRAFFIC, false);
        Ok(())
    }
}

fn tab_placement(s: &BrowserState, tab: &Tab) -> crate::history::TabPlacement {
    let groups = s.group_of(tab.id.as_str()).map_or_else(Vec::new, |leaf| {
        crate::groups::ancestors(&s.groups, leaf.id.as_str())
            .into_iter()
            .rev()
            .filter_map(|id| s.groups.get(&id))
            .chain(std::iter::once(leaf))
            .map(|g| crate::history::HistoryGroup {
                id: g.id.to_string(),
                name: g.name.clone(),
                color: g.color.map(|color| color.key().to_owned()),
                pinned: g.pinned,
                collapsed: Some(g.collapsed),
            })
            .collect()
    });
    crate::history::TabPlacement {
        window: tab.window_id.clone(),
        active: Some(s.windows.get(&tab.window_id).and_then(|w| w.active_tab()) == Some(&tab.id)),
        asleep: Some(tab.page.is_asleep() || tab.live.discarded),
        pinned: tab.is_pinned(),
        tile: tab.pin.as_ref().is_some_and(|pin| pin.is_tile()),
        groups,
        tile_folder: history_tile_folder(tab.pin.as_ref()),
        order: s.profile_index(&tab.window_id, &tab.profile_id, &tab.id),
    }
}

fn history_tile_folder(pin: Option<&TabPin>) -> Option<crate::history::HistoryTileFolder> {
    pin.and_then(TabPin::folder)
        .map(|folder| crate::history::HistoryTileFolder {
            id: folder.id.clone(),
            name: folder.name.clone(),
        })
}

fn timeline_visit(
    s: &BrowserState,
    tab: &Tab,
    at: Millis,
    engine: PageEngine,
    observation: bool,
) -> crate::history::TabVisit {
    let opener = tab
        .link_opener_id
        .as_ref()
        .or(tab.opener_id.as_ref())
        .and_then(|id| s.tabs.get(id))
        .filter(|source| source.profile_id == tab.profile_id)
        .map(|source| (source.id.clone(), source.profile_generation));
    let (opened_at, opening_recorded) = tab.history_start(at).unwrap_or((at, false));
    crate::history::TabVisit {
        profile: tab.profile_id.clone(),
        tab: tab.id.clone(),
        generation: tab.profile_generation,
        opener,
        opening_recorded,
        opened_at,
        at,
        title: if observation {
            tab.display_title()
        } else {
            tab.title.clone()
        },
        url: tab.url.clone(),
        favicon: tab.favicon.clone(),
        placement: tab_placement(s, tab),
        engine,
        observation,
        moves: Vec::new(),
        restart_gaps: Vec::new(),
        ended: None,
    }
}

fn timeline_url(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://") || url.starts_with("file:")
}

pub(super) fn seed_timeline_tabs(s: &mut BrowserState, now: Millis) {
    let unobserved: Vec<_> = s
        .tabs
        .iter()
        .filter(|(_, tab)| !tab.is_incognito() && tab.history_start(now).is_none())
        .map(|(id, _)| id.clone())
        .collect();
    if !unobserved.is_empty() {
        let tabs = Arc::make_mut(&mut s.tabs);
        for id in unobserved {
            if let Some(tab) = tabs.get_mut(&id) {
                Arc::make_mut(tab).observe_profile(now);
            }
        }
    }
    let mut tabs: Vec<_> = s
        .windows
        .values()
        .flat_map(|w| &w.tab_ids)
        .filter_map(|id| s.tabs.get(id))
        .filter(|t| {
            !t.is_incognito()
                && !t.history_transient()
                && !s
                    .history_of(&t.profile_id)
                    .is_some_and(|h| h.passive_capture_blocked(&t.profile_id))
                && (timeline_url(&t.url) || s.in_pinned_container(t.id.as_str()))
        })
        .map(|t| {
            (
                s.engine_profile(&t.profile_id),
                timeline_visit(
                    s,
                    t,
                    now,
                    crate::engines::tab_engine(s, t.id.as_str()),
                    true,
                ),
                true,
            )
        })
        .collect();
    for (entries, outcome) in [
        (&s.closed.tabs, "Closed"),
        (&s.closed.cleaned_tabs, "Archived"),
    ] {
        for entry in entries.iter() {
            let Some(id) = entry.tab_id.as_ref() else {
                continue;
            };
            let tab = &entry.tab;
            if tab.profile_id.is_incognito()
                || tab.extra.get("historyTransient") == Some(&serde_json::Value::Bool(true))
                || s.history_of(&tab.profile_id)
                    .is_some_and(|h| h.initialized(&tab.profile_id))
                || !timeline_url(&tab.url)
                || entry.pinned_tile
                || s.tabs.contains_key(id)
                || !(1..=now).contains(&entry.closed_at)
                || !s.profiles.contains_key(&tab.profile_id)
            {
                continue;
            }
            let (opened_at, opening_recorded) = tab
                .history_start(entry.closed_at)
                .unwrap_or((entry.closed_at, false));
            let visit = crate::history::TabVisit {
                profile: tab.profile_id.clone(),
                tab: id.clone(),
                generation: 0,
                opener: None,
                opened_at,
                opening_recorded,
                at: entry.closed_at,
                observation: true,
                title: tab.title.clone(),
                url: tab.url.clone(),
                favicon: tab.favicon.clone(),
                engine: tab.engine.unwrap_or_default(),
                ended: Some((entry.closed_at, Some(outcome))),
                moves: Vec::new(),
                restart_gaps: Vec::new(),
                placement: crate::history::TabPlacement {
                    window: entry.window_id.clone(),
                    active: None,
                    asleep: None,
                    pinned: tab.pin.is_some(),
                    tile: tab.pin.as_ref().is_some_and(|p| p.is_tile()),
                    order: entry.profile_index,
                    groups: entry
                        .parents
                        .iter()
                        .rev()
                        .chain(&entry.group)
                        .map(|g| crate::history::HistoryGroup {
                            id: g.id.to_string(),
                            name: g.name.clone(),
                            color: g.color.map(|color| color.key().to_owned()),
                            pinned: g.pinned,
                            collapsed: None,
                        })
                        .collect(),
                    tile_folder: history_tile_folder(tab.pin.as_ref()),
                },
            };
            tabs.push((s.engine_profile(&tab.profile_id), visit, false));
        }
    }
    tabs.sort_by_key(|(_, v, _)| v.at);
    let profiles: Vec<_> = s
        .profiles
        .keys()
        .filter(|p| !p.is_incognito())
        .map(|p| (s.engine_profile(p), p.clone()))
        .collect();
    let histories = Arc::make_mut(&mut s.history);
    for (key, profile) in profiles {
        Arc::make_mut(histories.entry(key).or_default()).initialize_profile(profile);
    }
    for (engine, visit, live_pin) in tabs {
        Arc::make_mut(histories.entry(engine).or_default()).observe_tab(visit, live_pin);
    }
}

pub(super) fn timeline_tab_changes(
    prev: &BrowserState,
    next: &mut BrowserState,
    now: Millis,
    out: &mut Outcome,
) {
    if !Arc::ptr_eq(&prev.profiles, &next.profiles) {
        next.remember_history_folders(prev);
        let moves: Vec<_> = next
            .profiles
            .keys()
            .filter(|p| !p.is_incognito() && prev.profiles.contains_key(*p))
            .filter_map(|id| {
                let before = prev.engine_profile(id);
                let after = next.engine_profile(id);
                (before != after).then(|| (id.clone(), before, after))
            })
            .collect();
        let histories = Arc::make_mut(&mut next.history);
        for (id, before, after) in moves {
            if let Some(source) = histories.get_mut(&before) {
                let local = Arc::make_mut(source).take_profile(&id);
                Arc::make_mut(histories.entry(after).or_default()).adopt_profile(&id, local);
                out.changes.note(Topics::HISTORY, false);
            }
        }
    }
    if !Arc::ptr_eq(&prev.tabs, &next.tabs) {
        for id in &out.changes.tabs {
            if let Some(before) = prev.tabs.get(id)
                && next
                    .tabs
                    .get(id)
                    .is_some_and(|tab| tab.profile_id != before.profile_id)
                && let Some(tab) = Arc::make_mut(&mut next.tabs).get_mut(id)
            {
                Arc::make_mut(tab).observe_profile(now);
            }
        }
    }
    if prev.settings.history_time_machine != next.settings.history_time_machine {
        if next.settings.history_time_machine {
            seed_timeline_tabs(next, now);
        } else {
            for history in Arc::make_mut(&mut next.history).values_mut() {
                if history.has_tab_visits() {
                    Arc::make_mut(history).pause_recording(now);
                }
            }
        }
        out.changes.note(Topics::HISTORY, false);
        return;
    }
    if !next.settings.history_time_machine {
        return;
    }
    let mut affected = HashSet::new();
    if !Arc::ptr_eq(&prev.groups, &next.groups) {
        for (id, group) in prev.groups.iter() {
            if next.groups.get(id).is_none_or(|n| !Arc::ptr_eq(n, group)) {
                affected.extend(group.tab_ids.iter().cloned());
            }
        }
        for (id, group) in next.groups.iter() {
            if prev
                .groups
                .get(id)
                .is_none_or(|old| !Arc::ptr_eq(old, group))
            {
                affected.extend(group.tab_ids.iter().cloned());
            }
        }
    }
    if !Arc::ptr_eq(&prev.windows, &next.windows) {
        for (id, old) in prev.windows.iter() {
            let Some(window) = next.windows.get(id) else {
                affected.extend(old.tab_ids.iter().cloned());
                continue;
            };
            if Arc::ptr_eq(old, window) {
                continue;
            }
            if old.active_tab() != window.active_tab() {
                affected.extend(
                    old.active_tab()
                        .into_iter()
                        .chain(window.active_tab())
                        .cloned(),
                );
            }
            if old.tab_ids != window.tab_ids {
                for (index, tab) in old.tab_ids.iter().enumerate() {
                    if window.tab_ids.get(index) != Some(tab) {
                        affected.insert(tab.clone());
                    }
                }
                affected.extend(
                    window
                        .tab_ids
                        .iter()
                        .filter(|tab| !prev.tabs.contains_key(*tab))
                        .cloned(),
                );
            }
        }
        for (id, window) in next.windows.iter() {
            if !prev.windows.contains_key(id) {
                affected.extend(window.tab_ids.iter().cloned());
            }
        }
    }
    for id in &out.changes.tabs {
        if prev.tabs.get(id).is_none_or(|old| {
            next.tabs.get(id).is_none_or(|t| {
                t.profile_id != old.profile_id
                    || t.window_id != old.window_id
                    || t.profile_generation != old.profile_generation
                    || (t.page.is_asleep() || t.live.discarded)
                        != (old.page.is_asleep() || old.live.discarded)
                    || t.pin != old.pin
            })
        }) {
            affected.insert(id.clone());
        }
    }
    let mut changes = HashMap::<ProfileId, Vec<_>>::new();
    let mut pins = Vec::new();
    for id in &affected {
        if let Some(tab) = next.tabs.get(id)
            && !tab.is_incognito()
            && !tab.history_transient()
            && !next
                .history_of(&tab.profile_id)
                .is_some_and(|h| h.passive_capture_blocked(&tab.profile_id))
            && (next.in_pinned_container(id.as_str())
                || timeline_url(&tab.url)
                    && prev.tabs.get(id).is_none_or(|old| {
                        (old.page.is_asleep() || old.live.discarded)
                            != (tab.page.is_asleep() || tab.live.discarded)
                    }))
        {
            let engine = next.engine_profile(&tab.profile_id);
            if !next
                .history
                .get(&engine)
                .is_some_and(|h| h.has_current_tab_page(tab))
                && !prev.tabs.get(id).is_some_and(|old| {
                    old.profile_id == tab.profile_id
                        && old.profile_generation == tab.profile_generation
                        && tab_placement(prev, old) == tab_placement(next, tab)
                })
            {
                pins.push((
                    engine,
                    timeline_visit(
                        next,
                        tab,
                        now,
                        crate::engines::tab_engine(next, id.as_str()),
                        true,
                    ),
                ));
            }
        }
        let Some(old) = prev.tabs.get(id) else {
            continue;
        };
        if old.is_incognito()
            || old.history_transient()
            || !next
                .history_of(&old.profile_id)
                .is_some_and(|history| history.has_tab_visits())
        {
            continue;
        }
        let live = next.tabs.get(id).filter(|t| {
            t.profile_id == old.profile_id && t.profile_generation == old.profile_generation
        });
        if let Some(t) = live
            && !next
                .history_of(&t.profile_id)
                .is_some_and(|h| h.can_place_current_page(t))
        {
            continue;
        }
        let placement = live.map(|t| tab_placement(next, t));
        if placement
            .as_ref()
            .is_some_and(|p| p == &tab_placement(prev, old))
        {
            continue;
        }
        let outcome =
            if next.tabs.contains_key(id) {
                None
            } else if next
                .closed
                .cleaned_tabs
                .iter()
                .any(|e| e.closed_at == now && e.tab_id.as_ref() == Some(id))
            {
                Some("Archived")
            } else if (out.closed_windows.contains(&old.window_id)
                && !prev.in_pinned_container(id.as_str())
                && !crate::tab_share::shared_elsewhere(prev, old))
                || next
                    .closed
                    .tabs
                    .iter()
                    .any(|e| e.closed_at == now && !e.pinned_tile && e.tab_id.as_ref() == Some(id))
                || next.closed.windows.iter().any(|w| {
                    w.closed_at == now && w.tabs.iter().any(|t| t.tab_id.as_ref() == Some(id))
                })
                || next
                    .closed
                    .groups
                    .iter()
                    .chain(&next.closed.deleted_groups)
                    .any(|g| {
                        g.closed_at == now
                            && g.tab_ids
                                .as_ref()
                                .is_some_and(|tabs| tabs.iter().any(|t| t == id.as_str()))
                    })
            {
                Some("Closed")
            } else {
                None
            };
        changes.entry(old.profile_id.clone()).or_default().push((
            id.clone(),
            old.profile_generation,
            placement,
            outcome,
        ));
    }
    for (profile, entries) in changes {
        let key = next.engine_profile(&profile);
        if let Some(history) = Arc::make_mut(&mut next.history).get_mut(&key) {
            Arc::make_mut(history).record_tab_changes(&profile, entries, now);
            out.changes.note(Topics::HISTORY, false);
        }
    }
    for (engine, pin) in pins {
        Arc::make_mut(Arc::make_mut(&mut next.history).entry(engine).or_default())
            .observe_tab(pin, true);
        out.changes.note(Topics::HISTORY, false);
    }
}
