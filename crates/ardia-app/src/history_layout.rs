use ardia_state::ProfileId;
use ardia_state::groups::{self, Groups, TabGroup};
use ardia_state::history::{
    HistoryGroup, HistoryLayoutSnapshot, HistoryLayoutTab, HistoryTileFolder, TabPlacement,
};
use ardia_state::model::TabPin;
use ardia_state::persistence::{DataDir, Limits, migrations, session, version_field};
use ardia_state::tabs::Tab;
use ardia_state::windows::BrowserWindow;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

fn web_url(raw: &str) -> Option<String> {
    let url = url::Url::parse(raw).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none())
    .then(|| url.to_string())
}

fn tile_folder(pin: Option<&TabPin>) -> Option<HistoryTileFolder> {
    pin.and_then(TabPin::folder).map(|f| HistoryTileFolder {
        id: f.id.clone(),
        name: f.name.clone(),
    })
}

fn session_snapshot(
    mut doc: Value,
    profile: &ProfileId,
    now: i64,
) -> Option<HistoryLayoutSnapshot> {
    let at = ardia_state::json::as_millis(doc.get("backupAt")?)?;
    if !(1..=now).contains(&at) {
        return None;
    }
    let data = doc.get_mut("session")?.as_object_mut()?;
    let version = version_field(data.get("version"))?;
    if !(migrations::OLDEST_SESSION_VERSION..=migrations::SESSION_VERSION).contains(&version)
        || data.get("profiles")?.get(profile.as_str()).is_none()
    {
        return None;
    }
    let mut complete = !migrations::listed_rows(data).misfiled;
    let windows: HashMap<_, _> = data
        .get("windows")?
        .as_array()?
        .iter()
        .filter(|w| {
            w.get("kind")
                .and_then(Value::as_str)
                .is_none_or(|k| k == "main")
        })
        .filter_map(|w| serde_json::from_value::<BrowserWindow>(w.clone()).ok())
        .map(|w| (w.id.clone(), w))
        .collect();
    let groups: Groups = data
        .get("groups")?
        .as_array()?
        .iter()
        .filter(|g| g.get("profileId").and_then(Value::as_str) == Some(profile.as_str()))
        .filter_map(|g| serde_json::from_value::<TabGroup>(g.clone()).ok())
        .map(|g| (g.id.clone(), Arc::new(g)))
        .collect();
    let group_index = groups::group_index(&groups);
    let entries = data.get("tabs")?.as_array()?;
    let ids: HashSet<_> = entries
        .iter()
        .filter_map(|t| t.get("id")?.as_str())
        .collect();
    complete &= windows
        .values()
        .all(|w| w.tab_ids.iter().all(|id| ids.contains(id.as_str())));
    let mut tabs = Vec::new();
    let mut seen = HashSet::new();
    let mut order = HashMap::new();
    let profile_ids: HashSet<_> = entries
        .iter()
        .filter(|row| row.get("profileId").and_then(Value::as_str) == Some(profile.as_str()))
        .filter_map(|row| row.get("id")?.as_str())
        .collect();
    for w in windows.values() {
        for (i, id) in w
            .tab_ids
            .iter()
            .filter(|id| profile_ids.contains(id.as_str()))
            .enumerate()
        {
            order.insert((&w.id, id), i);
        }
    }
    for row in entries {
        let Some(author) = row.get("profileId").and_then(Value::as_str) else {
            complete = false;
            continue;
        };
        if author != profile.as_str() {
            continue;
        }
        let Ok(tab) = serde_json::from_value::<Tab>(row.clone()) else {
            complete = false;
            continue;
        };
        let Some(window) = windows.get(&tab.window_id) else {
            complete = false;
            continue;
        };
        let Some(index) = order.get(&(&tab.window_id, &tab.id)).copied() else {
            complete = false;
            continue;
        };
        if tab.id.as_str().is_empty() || !seen.insert(tab.id.clone()) {
            complete = false;
            continue;
        }
        let group_path = group_index
            .innermost
            .get(&tab.id)
            .cloned()
            .into_iter()
            .flat_map(|id| {
                groups::ancestors(&groups, id.as_str())
                    .into_iter()
                    .rev()
                    .chain([id])
            })
            .filter_map(|id| groups.get(&id))
            .filter(|g| g.window_id == tab.window_id)
            .map(|g| HistoryGroup {
                id: g.id.to_string(),
                name: g.name.clone(),
                color: g.color.map(|c| c.key().to_owned()),
                collapsed: Some(g.collapsed),
                pinned: g.pinned,
            })
            .collect();
        let boundary = row.get("historyProfileStart");
        let profile_start = boundary
            .filter(|start| start.get("profile").and_then(Value::as_str) == Some(profile.as_str()));
        let profile_since = profile_start
            .and_then(|start| start.get("at"))
            .and_then(ardia_state::json::as_millis)
            .filter(|at_start| (1..=at).contains(at_start));
        let created_at = if boundary.is_some() {
            profile_since.filter(|_| {
                profile_start
                    .and_then(|start| start.get("opened"))
                    .and_then(Value::as_bool)
                    == Some(true)
            })
        } else {
            Some(tab.created_at).filter(|created| (1..=at).contains(created))
        };
        let url = web_url(&tab.url).unwrap_or_default();
        tabs.push(HistoryLayoutTab {
            tab: tab.id.clone(),
            created_at,
            profile_since,
            generation: tab.profile_generation,
            title: if url.is_empty() {
                String::new()
            } else {
                tab.display_title()
            },
            url,
            pin_home: tab.pinned_url.as_deref().and_then(web_url),
            placement: TabPlacement {
                window: tab.window_id.clone(),
                active: window.active_tab().map(|id| id == &tab.id),
                asleep: None,
                pinned: tab.is_pinned(),
                tile: tab.pin.as_ref().is_some_and(TabPin::is_tile),
                groups: group_path,
                tile_folder: tile_folder(tab.pin.as_ref()),
                order: Some(index),
            },
        });
    }
    if data
        .get("parkedPins")
        .and_then(|parked| parked.get(profile.as_str()))
        .and_then(|parked| parked.get("tabs"))
        .and_then(Value::as_array)
        .is_some_and(|v| !v.is_empty())
    {
        complete = false;
    }
    Some(HistoryLayoutSnapshot { at, tabs, complete })
}

pub(crate) fn read(dir: &DataDir, profile: &ProfileId, now: i64) -> Vec<HistoryLayoutSnapshot> {
    if profile.is_incognito() {
        return Vec::new();
    }
    let mut files: Vec<_> = dir
        .list(session::DAILY_BACKUP)
        .into_iter()
        .filter_map(|name| {
            let n = name
                .strip_prefix(session::DAILY_BACKUP)?
                .strip_suffix(".json")?
                .parse::<u64>()
                .ok()?;
            Some((n, name))
        })
        .collect();
    files.sort_unstable_by_key(|(n, _)| std::cmp::Reverse(*n));
    let mut snapshots: Vec<_> = files
        .into_iter()
        .take(session::DAILY_BACKUPS_KEPT)
        .filter_map(|(_, name)| dir.read_json(&name, Limits::SESSION).ok().flatten())
        .filter_map(|doc| session_snapshot(doc, profile, now))
        .collect();
    snapshots.sort_by_key(|s| (s.at, s.complete));
    snapshots
}
