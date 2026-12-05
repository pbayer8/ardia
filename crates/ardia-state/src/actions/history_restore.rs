use super::*;
use crate::history::{HistoryGroup, TabPlacement};
use crate::omnibox::url::{address_key, is_history_url};
use std::collections::VecDeque;

const RESTORED_FROM: &str = "historyRestoredFrom";

fn recorded_group_id(group: &TabGroup) -> &str {
    group
        .extra
        .get(RESTORED_FROM)
        .and_then(serde_json::Value::as_str)
        .unwrap_or_else(|| group.id.as_str())
}

impl Tx<'_> {
    pub(super) fn dismiss_departed_time_machines(&mut self, previous: &BrowserState) {
        if !previous.settings.history_time_machine || !self.s.settings.history_time_machine {
            return;
        }
        let departed: Vec<_> = self
            .out
            .changes
            .windows
            .iter()
            .filter_map(|id| {
                let before = previous.windows.get(id)?;
                let after = self.s.windows.get(id)?;
                let active = before.active_tab()?;
                if before.kind != WindowKind::Main || after.active_tab() == Some(active) {
                    return None;
                }
                let was = previous.tabs.get(active)?;
                let tab = self.s.tabs.get(active)?;
                (previous.shows_time_machine(was)
                    && self.s.shows_time_machine(tab)
                    && tab.live.navigation.as_deref().is_none_or(is_history_url)
                    && tab.window_id == *id
                    && tab.profile_id == before.profile_id)
                    .then(|| active.clone())
            })
            .collect();
        for id in departed {
            if is_history_url(self.s.tabs[&id].pin_home()) {
                self.remove_tabs(&[id], false);
            } else {
                let _ = self.return_to_pinned(&id);
            }
        }
    }

    pub(super) fn restore_history_snapshot(
        &mut self,
        window: &WindowId,
        profile: &ProfileId,
        history: &TabId,
        mut tabs: Vec<HistoryRestoreTab>,
        close_others: bool,
    ) -> Result<(), ActionError> {
        let destination = self.require_window(window)?;
        if destination.kind != WindowKind::Main
            || &destination.profile_id != profile
            || profile.is_incognito()
            || self
                .s
                .active_tab(window.as_str())
                .is_none_or(|tab| tab.id != *history || !self.s.shows_time_machine(tab))
        {
            return Err(ActionError::Invalid("the history view is no longer active"));
        }
        if tabs.is_empty()
            || tabs
                .iter()
                .any(|tab| !HistoryRestoreTab::can_restore_url(&tab.url))
        {
            return Err(ActionError::Invalid(
                "the snapshot has no restorable address for a tab",
            ));
        }
        tabs.sort_by_key(|tab| tab.placement.order.unwrap_or(usize::MAX));
        let mut sources = HashSet::new();
        tabs.retain(|tab| {
            tab.source
                .as_ref()
                .is_none_or(|source| sources.insert(source.clone()))
        });

        let live: Vec<_> = self
            .s
            .view_tabs(window.as_str(), Some(profile))
            .into_iter()
            .cloned()
            .collect();
        let matches = match_tabs(self.s, &tabs, &live);
        let mut restored = Vec::with_capacity(tabs.len());
        let mut preferred = None;
        for (tab, existing) in tabs.into_iter().zip(matches) {
            let active = tab.placement.active == Some(true);
            let order = tab.placement.order.or_else(|| {
                existing
                    .as_ref()
                    .and_then(|id| self.s.profile_index(window, profile, id))
            });
            let id = self.restore_history_tab(window, profile, tab, existing);
            if (active || preferred.is_none())
                && !is_history_url(&self.s.tabs[&id].url)
                && !self.s.tabs[&id].live.peek
            {
                preferred = Some(id.clone());
            }
            restored.push((id, order));
        }
        if close_others {
            let kept: HashSet<_> = restored.iter().map(|(id, _)| id).collect();
            let others: Vec<_> = live
                .iter()
                .filter(|tab| tab.id != *history && !kept.contains(&tab.id))
                .map(|tab| tab.id.clone())
                .collect();
            self.close_snapshot_extras(&others);
        }
        restored.sort_by_key(|(_, order)| order.unwrap_or(usize::MAX));
        self.order_history_tabs(window, profile, &restored);
        if let Some((id, _)) = restored.first() {
            self.reopened_into_emptied(id);
            self.out.tab = Some(preferred.unwrap_or_else(|| id.clone()));
        }
        Ok(())
    }

    fn close_snapshot_extras(&mut self, others: &[TabId]) {
        let closing: HashSet<_> = others.iter().cloned().collect();
        let mixed_pinned_splits: Vec<_> = self
            .s
            .splits
            .values()
            .filter_map(|split| {
                let panes = split.tab_ids();
                (panes
                    .iter()
                    .any(|id| closing.contains(id) && self.s.in_pinned_container(id.as_str()))
                    && panes.iter().any(|id| !closing.contains(id)))
                .then(|| (split.id.clone(), split.without_panes(&closing)))
            })
            .collect();
        for (id, rest) in mixed_pinned_splits {
            self.replace_split(&id, Some(rest));
        }
        self.close_tabs_recording(others, false, true);
    }

    fn restore_history_tab(
        &mut self,
        window: &WindowId,
        profile: &ProfileId,
        tab: HistoryRestoreTab,
        existing: Option<TabId>,
    ) -> TabId {
        let pin = self.history_pin(window, profile, &tab.placement);
        let id = if let Some(id) = existing {
            if self.s.tabs[&id].pin != pin {
                self.tab_mut(&id).unwrap().pin = pin.clone();
            }
            id
        } else {
            let id = self.ids.tab();
            let mut restored = Tab::new(id.clone(), window.clone(), profile.clone(), "", self.now);
            restored.url = tab.url;
            restored.pin = pin.clone();
            restored.unseen = true;
            restored.title = tab.title;
            restored.favicon = tab.favicon;
            self.insert_tab_at(restored, usize::MAX);
            id
        };
        let mut keep = HashSet::new();
        let mut parent = None;
        if pin.is_none() {
            for recorded in &tab.placement.groups {
                let gid =
                    self.restore_history_group(window, profile, parent.as_ref(), recorded, &id);
                keep.insert(gid.clone());
                parent = Some(gid);
            }
        }
        if self
            .s
            .groups
            .values()
            .any(|group| !keep.contains(&group.id) && group.tab_ids.contains(&id))
        {
            self.set_groups(groups::leave_groups_keeping(
                &self.s.groups,
                &HashSet::from([id.clone()]),
                &keep,
            ));
        }
        id
    }

    fn history_pin(
        &self,
        window: &WindowId,
        profile: &ProfileId,
        placement: &TabPlacement,
    ) -> Option<TabPin> {
        if placement.tile {
            let folder = placement.tile_folder.as_ref().map(|recorded| {
                self.s
                    .view_tabs(window.as_str(), Some(profile))
                    .into_iter()
                    .filter_map(|tab| tab.pin.as_ref().and_then(TabPin::folder))
                    .find(|folder| folder.id == recorded.id)
                    .cloned()
                    .unwrap_or_else(|| crate::model::TileFolder {
                        id: recorded.id.clone(),
                        name: recorded.name.clone(),
                        renamed_at: None,
                    })
            });
            Some(TabPin::Tile { folder })
        } else {
            (placement.pinned && placement.groups.is_empty()).then_some(TabPin::Row)
        }
    }

    fn restore_history_group(
        &mut self,
        window: &WindowId,
        profile: &ProfileId,
        parent: Option<&GroupId>,
        recorded: &HistoryGroup,
        tab: &TabId,
    ) -> GroupId {
        let original = GroupId::from(recorded.id.as_str());
        let fits = |candidate: &TabGroup| {
            candidate.window_id == *window
                && candidate.profile_id == *profile
                && candidate.parent_id.as_ref() == parent
                && candidate.pinned == recorded.pinned
        };
        let existing = self
            .s
            .groups
            .get(&original)
            .filter(|group| fits(group))
            .or_else(|| {
                self.s
                    .groups
                    .values()
                    .find(|group| fits(group) && recorded_group_id(group) == recorded.id)
            });
        if let Some(group) = existing {
            let id = group.id.clone();
            if !group.tab_ids.contains(tab) {
                let group = Arc::make_mut(&mut self.s.groups).get_mut(&id).unwrap();
                Arc::make_mut(group).tab_ids.push(tab.clone());
                self.out.changes.note(Topics::GROUPS, false);
            }
            return id;
        }
        let id = if self.s.groups.contains_key(&original) {
            self.ids.group()
        } else {
            original
        };
        let mut group = TabGroup::new(
            id.clone(),
            window.clone(),
            profile.clone(),
            vec![tab.clone()],
            self.now,
        );
        group.name = recorded.name.clone();
        group.color = recorded.color.as_deref().and_then(GroupColor::from_key);
        group.pinned = recorded.pinned;
        group.collapsed = recorded.collapsed.unwrap_or(false);
        group.parent_id = parent.cloned();
        if id.as_str() != recorded.id {
            group.extra.insert(
                RESTORED_FROM.into(),
                serde_json::Value::String(recorded.id.clone()),
            );
        }
        Arc::make_mut(&mut self.s.groups).insert(id.clone(), Arc::new(group));
        self.out.changes.note(Topics::GROUPS, false);
        id
    }

    fn order_history_tabs(
        &mut self,
        window: &WindowId,
        profile: &ProfileId,
        restored: &[(TabId, Option<usize>)],
    ) {
        let all = &self.s.windows[window].tab_ids;
        let moved: HashSet<_> = restored.iter().map(|(id, _)| id).collect();
        let mut remaining = all
            .iter()
            .filter(|id| self.s.tabs[*id].profile_id == *profile && !moved.contains(id));
        let mut ordered = Vec::new();
        for (id, order) in restored {
            let gap = order.unwrap_or(usize::MAX).saturating_sub(ordered.len());
            ordered.extend(remaining.by_ref().take(gap).cloned());
            ordered.push(id.clone());
        }
        ordered.extend(remaining.cloned());
        let mut ordered = ordered.into_iter();
        let mut next = all.clone();
        for id in &mut next {
            if self.s.tabs[&*id].profile_id == *profile {
                *id = ordered.next().unwrap();
            }
        }
        if next != *all {
            self.window_mut(window).unwrap().tab_ids = next;
        }
        self.reorder_window(window);
    }
}

fn match_tabs(
    state: &BrowserState,
    recorded: &[HistoryRestoreTab],
    live: &[Arc<Tab>],
) -> Vec<Option<TabId>> {
    let by_id: HashMap<_, _> = live.iter().map(|tab| (&tab.id, tab)).collect();
    let mut reserved = HashSet::new();
    let mut matched: Vec<_> = recorded
        .iter()
        .map(|row| {
            let (id, generation) = row.source.as_ref()?;
            let tab = by_id.get(id)?;
            (tab.profile_generation == *generation
                && crate::omnibox::url::same_address(&tab.url, &row.url)
                && reserved.insert(id.clone()))
            .then(|| id.clone())
        })
        .collect();
    let mut by_url: HashMap<String, VecDeque<&Tab>> = HashMap::new();
    for tab in live.iter().filter(|tab| !reserved.contains(&tab.id)) {
        by_url
            .entry(address_key(&tab.url))
            .or_default()
            .push_back(tab);
    }
    for (row, matched) in recorded
        .iter()
        .zip(&mut matched)
        .filter(|(_, id)| id.is_none())
    {
        let Some(candidates) = by_url.get_mut(&address_key(&row.url)) else {
            continue;
        };
        let group = row.placement.groups.last().map(|group| group.id.as_str());
        let folder = row
            .placement
            .tile_folder
            .as_ref()
            .map(|folder| folder.id.as_str());
        if let Some(at) = candidates.iter().position(|tab| {
            tab.is_pinned() == row.placement.pinned
                && tab.pin.as_ref().is_some_and(TabPin::is_tile) == row.placement.tile
                && tab
                    .pin
                    .as_ref()
                    .and_then(TabPin::folder)
                    .map(|folder| folder.id.as_str())
                    == folder
                && state
                    .group_of(tab.id.as_str())
                    .map(|group| recorded_group_id(group))
                    == group
        }) {
            *matched = candidates.remove(at).map(|tab| tab.id.clone());
        }
    }
    for (row, matched) in recorded
        .iter()
        .zip(&mut matched)
        .filter(|(_, id)| id.is_none())
    {
        *matched = by_url
            .get_mut(&address_key(&row.url))
            .and_then(VecDeque::pop_front)
            .map(|tab| tab.id.clone());
    }
    matched
}
