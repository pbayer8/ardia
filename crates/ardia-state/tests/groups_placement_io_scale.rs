mod common;

use ardia_state::actions::{Action, ChangeSet, NewTab, PageUpdate, Topics};
use ardia_state::bookmarks::BookmarkTree;
use ardia_state::groups::{self, Groups, TabGroup};
use ardia_state::history::{History, HistoryEntry};
use ardia_state::ids::{GroupId, IdGen, ProfileId, TabId, WindowId};
use ardia_state::model::{Orientation, TabPin};
use ardia_state::persistence::{DataDir, documents};
use ardia_state::settings::SettingsPatch;
use common::{T0, World};
use indexmap::IndexMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn median_us(mut samples: Vec<Duration>) -> f64 {
    samples.sort();
    samples[samples.len() / 2].as_secs_f64() * 1e6
}

fn seeded_groups_and_tabs(tab_count: usize, group_count: usize) -> (Groups, Vec<TabId>, WindowId) {
    let win = WindowId::new("w-scale");
    let profile = ProfileId::default_profile();
    let tab_ids: Vec<TabId> = (0..tab_count)
        .map(|i| TabId::new(format!("t-{i}")))
        .collect();
    let mut groups = Groups::new();
    let per_group = (tab_count / group_count).max(1);
    for g in 0..group_count {
        let id = GroupId::new(format!("g-{g}"));
        let start = (g * per_group).min(tab_count);
        let end = (start + per_group).min(tab_count);
        let mut group = TabGroup::new(
            id.clone(),
            win.clone(),
            profile.clone(),
            tab_ids[start..end].to_vec(),
            T0,
        );
        if g % 4 != 0 && g > 0 {
            group.parent_id = Some(GroupId::new(format!("g-{}", g - 1)));
        }
        if g % 5 == 0 {
            group.pinned = true;
        }
        groups.insert(id, Arc::new(group));
    }
    (groups, tab_ids, win)
}

fn seeded_world(
    tab_count: usize,
    group_count: usize,
    split_count: usize,
) -> (World, WindowId, Vec<TabId>) {
    let mut w = World::new();
    let win = w.open();
    let ids: Vec<TabId> = (0..tab_count)
        .map(|i| w.open_tab(&win, &format!("https://site{i}.example/page")))
        .collect();
    let per = (tab_count / group_count).max(2);
    for (idx, chunk) in ids.chunks(per).take(group_count).enumerate() {
        w.act(Action::GroupTabs {
            tabs: chunk.to_vec(),
            name: format!("Group {idx}"),
            pinned: idx < 5,
        });
    }
    let mut splits_made = 0;
    for chunk in ids.chunks(per).skip(5) {
        if splits_made >= split_count {
            break;
        }
        if chunk.len() >= 2 {
            w.act(Action::SplitTabs {
                tabs: vec![chunk[0].clone(), chunk[1].clone()],
                orientation: Orientation::Horizontal,
            });
            splits_made += 1;
        }
    }
    (w, win, ids)
}

fn large_bookmarks(count: usize) -> IndexMap<String, BookmarkTree> {
    let ids = IdGen::with_launch("bmbench");
    let mut tree = BookmarkTree::new("default", T0);
    let bar = tree.bar();
    let mut folders = vec![bar.clone()];
    for f in 0..20 {
        let folder = tree
            .add_folder(&ids, &bar, None, &format!("Folder {f}"), T0 + f as i64)
            .unwrap();
        folders.push(folder);
    }
    for i in 0..count {
        let parent = &folders[i % folders.len()];
        tree.add_url(
            &ids,
            parent,
            None,
            &format!("Bookmark Title {i}"),
            &format!("https://bookmark{i}.example/path/{i}?q=value"),
            T0 + i as i64,
        )
        .unwrap();
    }
    let mut map = IndexMap::new();
    map.insert("default".to_owned(), tree);
    map
}

#[test]
fn scale_benchmarks_groups_placement_cycle_pin_unload_and_bookmarks() {
    let (groups, tab_ids, win) = seeded_groups_and_tabs(400, 50);

    let mut index_build_samples = Vec::new();
    for i in 0..15 {
        let mut g = groups.clone();
        let last_id = GroupId::new("g-0");
        let mut updated = (*g[&last_id]).clone();
        updated.name = format!("v-{i}");
        g.insert(last_id, Arc::new(updated));
        let start = Instant::now();
        let idx = groups::group_index(&g);
        index_build_samples.push(start.elapsed());
        assert_eq!(idx.innermost.len(), 400);
    }

    let _ = groups::group_index(&groups);
    let mut index_hit_samples = Vec::new();
    for _ in 0..15 {
        let start = Instant::now();
        for tab in &tab_ids {
            let found = groups::innermost_group_of(&groups, tab.as_str());
            assert!(found.is_some());
        }
        index_hit_samples.push(start.elapsed());
    }

    let mut place_samples = Vec::new();
    for _ in 0..15 {
        let start = Instant::now();
        let placed = groups::place_groups(tab_ids.clone(), &groups, &win);
        place_samples.push(start.elapsed());
        assert_eq!(placed.len(), 400);
    }

    let (mut world, main_win, world_tabs) = seeded_world(400, 50, 10);
    let mut reorder_samples = Vec::new();
    let movable = world_tabs.last().unwrap().clone();
    for i in 0..15 {
        let target_idx = if i % 2 == 0 { 380 } else { 395 };
        let start = Instant::now();
        world.act(Action::MoveTab {
            tab: movable.clone(),
            window: main_win.clone(),
            index: target_idx,
        });
        reorder_samples.push(start.elapsed());
    }

    let mut cycle_samples = Vec::new();
    for _ in 0..15 {
        let start = Instant::now();
        world.act(Action::CycleTab {
            window: main_win.clone(),
            delta: 1,
        });
        cycle_samples.push(start.elapsed());
    }

    let mut merge_samples = Vec::new();
    let big_tabs: Vec<TabId> = (0..500).map(|i| TabId::new(format!("mt-{i}"))).collect();
    for _ in 0..15 {
        let mut a = ChangeSet {
            topics: Topics::TABS,
            tabs: big_tabs[..250].to_vec(),
            ..ChangeSet::default()
        };
        let b = ChangeSet {
            topics: Topics::TABS,
            tabs: big_tabs[125..].to_vec(),
            ..ChangeSet::default()
        };
        let start = Instant::now();
        a.merge(&b);
        merge_samples.push(start.elapsed());
        assert_eq!(a.tabs, big_tabs);
    }

    let history = History::from_entries((0..100_000).map(|i| HistoryEntry {
        url: format!("https://hist{i}.example/page/"),
        title: format!("History {i}"),
        favicon: Some(format!("https://hist{i}.example/favicon.ico")),
        visits: 1,
        last_visit: T0 + i as i64,
        visit_times: Vec::new(),
    }));
    let mut pin_world = World::new();
    let pin_win = pin_world.open();
    let pin_tab = pin_world.open_tab(&pin_win, "https://hist99999.example/page/#/inbox");
    pin_world.act(Action::SetPin {
        tab: pin_tab.clone(),
        pin: Some(TabPin::Row),
    });
    let history_key = pin_world
        .state
        .engine_profile(&ProfileId::default_profile());
    Arc::make_mut(&mut pin_world.state.history).insert(history_key, Arc::new(history));
    let mut unload_samples = Vec::new();
    for i in 0..15 {
        pin_world.act(Action::UpdatePage {
            tab: pin_tab.clone(),
            update: PageUpdate {
                url: Some(format!("https://away{i}.example/other")),
                title: Some(format!("Away {i}")),
                ..PageUpdate::default()
            },
        });
        let start = Instant::now();
        pin_world.act(Action::CloseTabs {
            tabs: vec![pin_tab.clone()],
            last_closes_window: false,
        });
        unload_samples.push(start.elapsed());
        assert_eq!(pin_world.state.tabs[&pin_tab].title, "History 99999");
    }

    let mut close_samples = Vec::new();
    for _ in 0..7 {
        let mut sw = World::new();
        sw.act(Action::UpdateSettings {
            patch: SettingsPatch::new().set("shareTabsAcrossWindows", true),
            from_sync: false,
        });
        let w1 = sw.open();
        let w2 = sw.open();
        for i in 0..400 {
            let url = format!("https://shared{i}.example/");
            sw.act(Action::NewTab {
                window: w1.clone(),
                tab: NewTab {
                    url: Some(url),
                    background: true,
                    ..NewTab::default()
                },
            });
        }
        let _ = w2;
        let start = Instant::now();
        sw.act(Action::CloseWindow { window: w1 });
        close_samples.push(start.elapsed());
    }

    let dir = tempfile::tempdir().unwrap();
    let data = DataDir::new(dir.path());
    let trees = large_bookmarks(10_000);
    let mut bm_samples = Vec::new();
    for _ in 0..7 {
        let start = Instant::now();
        let saved = documents::save_bookmarks(&data, &trees).unwrap();
        bm_samples.push(start.elapsed());
        assert!(saved);
    }

    let arc_groups = Arc::new(groups);
    let _ = groups::group_index_arc(&arc_groups);
    let mut index_arc_hit_samples = Vec::new();
    for _ in 0..15 {
        let start = Instant::now();
        for tab in &tab_ids {
            let found = groups::group_index_arc(&arc_groups)
                .innermost
                .get(tab.as_str())
                .cloned();
            assert!(found.is_some());
        }
        index_arc_hit_samples.push(start.elapsed());
    }

    println!(
        "BENCH\tindex_build_us={:.0}\tindex_hits_400_us={:.0}\tindex_arc_hits_400_us={:.0}\tplace_groups_us={:.0}\treorder_move_us={:.0}\tcycle_tab_us={:.0}\tmerge_500_us={:.0}\tunload_pin_100k_us={:.0}\tclose_win_400_us={:.0}\tsave_bm_10k_us={:.0}",
        median_us(index_build_samples),
        median_us(index_hit_samples),
        median_us(index_arc_hit_samples),
        median_us(place_samples),
        median_us(reorder_samples),
        median_us(cycle_samples),
        median_us(merge_samples),
        median_us(unload_samples),
        median_us(close_samples),
        median_us(bm_samples),
    );
}

#[test]
fn group_index_arc_and_depths_match_scan_including_cycles_and_mutations() {
    let make = |id: &str, parent: Option<&str>, tabs: &[&str], pinned: bool| {
        let mut g = TabGroup::new(
            GroupId::new(id),
            WindowId::new("w"),
            ProfileId::default_profile(),
            tabs.iter().map(|t| TabId::new(*t)).collect(),
            T0,
        );
        g.parent_id = parent.map(GroupId::new);
        g.pinned = pinned;
        (GroupId::new(id), Arc::new(g))
    };
    let groups: Groups = [
        make("root", None, &["1", "2", "3"], true),
        make("mid", Some("root"), &["2", "3"], true),
        make("leaf", Some("mid"), &["3"], true),
        make("cycle-a", Some("cycle-b"), &["4", "5"], false),
        make("cycle-b", Some("cycle-a"), &["4"], false),
        make("tail-1", Some("cycle-a"), &["5"], false),
        make("tail-2", Some("tail-1"), &["5"], false),
        make("self-loop", Some("self-loop"), &["6"], false),
        make("into-self", Some("self-loop"), &["6"], false),
    ]
    .into_iter()
    .collect();
    let mut arc = Arc::new(groups);
    let idx = groups::group_index_arc(&arc);
    for tab in ["1", "2", "3", "4", "5", "6", "missing"] {
        let expected = arc
            .values()
            .filter(|g| g.tab_ids.iter().any(|t| t == tab))
            .max_by_key(|g| groups::depth(&arc, g.id.as_str()))
            .map(|g| g.id.clone());
        assert_eq!(idx.innermost.get(tab).cloned(), expected, "tab={tab}");
        assert_eq!(groups::innermost_group_of(&arc, tab), expected);
    }
    assert!(idx.pinned.contains("1"));
    assert!(idx.pinned.contains("3"));
    assert!(!idx.pinned.contains("4"));

    let (moved_id, moved_group) = make("leaf", Some("mid"), &["1"], true);
    Arc::make_mut(&mut arc).insert(moved_id, moved_group);
    let next = groups::group_index_arc(&arc);
    assert_eq!(next.innermost.get("1"), Some(&GroupId::new("leaf")));
    assert_eq!(next.innermost.get("3"), Some(&GroupId::new("mid")));
    assert_eq!(
        groups::innermost_group_of(&arc, "1"),
        Some(GroupId::new("leaf"))
    );
}

#[test]
fn place_groups_and_synced_group_order_preserve_exact_semantics() {
    let win = WindowId::new("w");
    let other_win = WindowId::new("w2");
    let make = |id: &str, w: &WindowId, parent: Option<&str>, tabs: &[&str]| {
        let mut g = TabGroup::new(
            GroupId::new(id),
            w.clone(),
            ProfileId::default_profile(),
            tabs.iter().map(|t| TabId::new(*t)).collect(),
            T0,
        );
        g.parent_id = parent.map(GroupId::new);
        (GroupId::new(id), Arc::new(g))
    };
    let groups: Groups = [
        make("outer", &win, None, &["t2", "t4", "t6", "t8"]),
        make("inner", &win, Some("outer"), &["t4", "t8"]),
        make("other", &other_win, None, &["t1", "t9"]),
    ]
    .into_iter()
    .collect();
    let tab_ids: Vec<TabId> = (1..=9).map(|i| TabId::new(format!("t{i}"))).collect();
    let placed = groups::place_groups(tab_ids, &groups, &win);
    let expected: Vec<TabId> = ["t1", "t2", "t4", "t8", "t6", "t3", "t5", "t7", "t9"]
        .into_iter()
        .map(TabId::new)
        .collect();
    assert_eq!(placed, expected);
    assert_eq!(
        groups::place_groups(expected.clone(), &groups, &win),
        expected
    );

    let synced = groups::synced_group_order(&groups, &win, &placed).expect("order changed");
    let mut reference = groups;
    groups::sync_group_order(&mut reference, &win, &placed);
    assert_eq!(synced, reference);
    assert!(groups::synced_group_order(&synced, &win, &placed).is_none());
}

#[test]
fn same_profile_tab_activation_is_cosmetic_while_profile_switch_is_eager() {
    let mut w = World::new();
    let win = w.open();
    let a = w.open_tab(&win, "https://a.example");
    let b = w.open_tab(&win, "https://b.example");
    let out = w.act(Action::ActivateTab { tab: a });
    assert!(out.changes.persists_session());
    assert!(out.changes.cosmetic_only);
    let cycled = w.act(Action::CycleTab {
        window: win.clone(),
        delta: 1,
    });
    assert!(cycled.changes.persists_session());
    assert!(cycled.changes.cosmetic_only);
    assert_eq!(w.active(&win), b);

    let work = w
        .act(Action::CreateProfile {
            name: "Work".into(),
            color: None,
            icon: None,
        })
        .profile
        .unwrap();
    let work_tab = w
        .act(Action::NewTab {
            window: win.clone(),
            tab: NewTab {
                url: Some("https://work.example".into()),
                profile: Some(work),
                background: true,
                ..NewTab::default()
            },
        })
        .tab
        .unwrap();
    let cross = w.act(Action::ActivateTab { tab: work_tab });
    assert!(cross.changes.persists_session());
    assert!(!cross.changes.cosmetic_only);
}

#[test]
fn pin_unload_matches_normalized_history_variants() {
    let history = History::from_entries([
        HistoryEntry {
            url: "https://base.example/app/".into(),
            title: "Base App".into(),
            favicon: Some("https://base.example/icon.png".into()),
            visits: 1,
            last_visit: T0,
            visit_times: Vec::new(),
        },
        HistoryEntry {
            url: "https://routed.example/#/home".into(),
            title: "Routed App".into(),
            favicon: None,
            visits: 1,
            last_visit: T0,
            visit_times: Vec::new(),
        },
        HistoryEntry {
            url: "chrome://settings".into(),
            title: "Settings".into(),
            favicon: None,
            visits: 1,
            last_visit: T0,
            visit_times: Vec::new(),
        },
    ]);
    let cases = [
        ("https://base.example/app/#/inbox", "Base App"),
        ("https://base.example/app", "Base App"),
        ("https://routed.example/", "Routed App"),
        ("ardia://settings", "Settings"),
    ];
    for (pinned_url, expected_title) in cases {
        let mut w = World::new();
        let win = w.open();
        let key = w.state.engine_profile(&ProfileId::default_profile());
        Arc::make_mut(&mut w.state.history).insert(key, Arc::new(history.clone()));
        let tab = w.open_tab(&win, pinned_url);
        w.act(Action::SetPin {
            tab: tab.clone(),
            pin: Some(TabPin::Row),
        });
        w.act(Action::UpdatePage {
            tab: tab.clone(),
            update: PageUpdate {
                url: Some("https://elsewhere.example/x".into()),
                title: Some("Elsewhere".into()),
                ..PageUpdate::default()
            },
        });
        w.act(Action::CloseTabs {
            tabs: vec![tab.clone()],
            last_closes_window: false,
        });
        assert_eq!(
            w.state.tabs[&tab].title, expected_title,
            "pinned_url={pinned_url}"
        );
    }
}

#[test]
fn closed_window_entry_excludes_shared_tabs_and_preserves_group_and_split_indexes() {
    let mut w = World::new();
    w.act(Action::UpdateSettings {
        patch: SettingsPatch::new().set("shareTabsAcrossWindows", true),
        from_sync: false,
    });
    let w1 = w.open();
    let w2 = w.open();
    let shared_1 = w.open_tab(&w1, "https://shared.example/1");
    let local_a = w.open_tab(&w1, "https://local.example/a");
    let local_b = w.open_tab(&w1, "https://local.example/b");
    w.act(Action::GroupTabs {
        tabs: vec![local_a.clone(), local_b.clone()],
        name: "Local".into(),
        pinned: false,
    });
    w.act(Action::SplitTabs {
        tabs: vec![local_a, local_b],
        orientation: Orientation::Horizontal,
    });
    let _ = (&shared_1, &w2);
    let out = w.act(Action::CloseWindow { window: w1 });
    assert!(!out.changes.tabs.is_empty());
    let mut seen = std::collections::HashSet::new();
    assert!(out.changes.tabs.iter().all(|t| seen.insert(t)));
    let closed = w.state.closed.windows.last().expect("closed window");
    let urls: Vec<&str> = closed
        .tabs
        .iter()
        .map(|t| t.snapshot.url.as_str())
        .collect();
    assert!(!urls.contains(&"https://shared.example/1"));
    assert!(urls.contains(&"https://local.example/a"));
    assert!(urls.contains(&"https://local.example/b"));
    assert_eq!(closed.groups.len(), 1);
    assert_eq!(closed.groups[0].tab_indexes.len(), 2);
    assert_eq!(closed.splits.as_ref().map(Vec::len), Some(1));
}

#[test]
fn save_bookmarks_streams_byte_for_byte_identical_json() {
    let dir = tempfile::tempdir().unwrap();
    let data = DataDir::new(dir.path());
    let ids = IdGen::with_launch("bmexact");

    let mut t1 = BookmarkTree::new("default", T0);
    let bar = t1.bar();
    let folder = t1.add_folder(&ids, &bar, None, "Work", T0 + 1).unwrap();
    let b1 = t1
        .add_url(&ids, &folder, None, "Ardia", "https://ardia.dev/", T0 + 2)
        .unwrap();
    let b2 = t1
        .add_url(&ids, &bar, None, "Rust", "https://rust-lang.org/", T0 + 3)
        .unwrap();
    t1.mark_pending_engine(b2);
    let t1 = t1.with_pending_engine_keys([b1]);

    let mut t2 = BookmarkTree::new("profile-2", T0 + 10);
    let bar2 = t2.bar();
    let _ = t2
        .add_url(
            &ids,
            &bar2,
            None,
            "Docs",
            "https://docs.ardia.dev/",
            T0 + 11,
        )
        .unwrap();

    let mut trees: IndexMap<String, BookmarkTree> = IndexMap::new();
    trees.insert("default".into(), t1);
    trees.insert("profile-2".into(), t2);

    assert!(documents::save_bookmarks(&data, &trees).unwrap());
    let streamed = data
        .read(documents::BOOKMARKS_CACHE, 10 * 1024 * 1024)
        .unwrap()
        .unwrap();

    let mut tree_fields = serde_json::Map::new();
    let mut pending_fields = serde_json::Map::new();
    let mut key_fields = serde_json::Map::new();
    for (k, t) in &trees {
        tree_fields.insert(k.clone(), t.to_value());
        if !t.pending_engine().is_empty() {
            let mut list: Vec<&str> = t.pending_engine().iter().map(|id| id.as_str()).collect();
            list.sort_unstable();
            pending_fields.insert(k.clone(), serde_json::json!(list));
        }
        if !t.pending_engine_keys().is_empty() {
            let mut list: Vec<&str> = t
                .pending_engine_keys()
                .iter()
                .map(|id| id.as_str())
                .collect();
            list.sort_unstable();
            key_fields.insert(k.clone(), serde_json::json!(list));
        }
    }
    let mut expected_doc = serde_json::json!({ "trees": tree_fields });
    if !pending_fields.is_empty() {
        expected_doc["pending"] = serde_json::Value::Object(pending_fields);
    }
    if !key_fields.is_empty() {
        expected_doc["pendingKeys"] = serde_json::Value::Object(key_fields);
    }
    let expected_doc = ardia_state::persistence::versioned(
        expected_doc,
        "version",
        documents::BOOKMARKS_CACHE_VERSION,
    );
    let expected_bytes = serde_json::to_vec(&expected_doc).unwrap();
    assert_eq!(streamed, expected_bytes);

    let reloaded = documents::load_bookmarks(&data, T0);
    assert_eq!(reloaded, trees);

    data.write_atomic(
        documents::BOOKMARKS_CACHE,
        br#"{"version": 99, "trees": {}}"#,
    )
    .unwrap();
    assert!(!documents::save_bookmarks(&data, &trees).unwrap());
}
