mod common;

use ardia_state::actions::{Action, HistoryRestoreTab};
use ardia_state::ids::TabId;
use ardia_state::model::{Orientation, PageEngine, PageKind, TabPin};
use common::{World, check_invariants, reloaded};

#[test]
fn putting_a_tab_back_keeps_history_selected_for_new_and_existing_tabs() {
    for still_open in [false, true] {
        let mut w = World::new();
        let window = w.open();
        let profile = w.default_profile();
        let url = "https://snapshot.example/";
        let source = w.open_tab(&window, url);
        w.act(Action::RecordTabVisit {
            tab: source.clone(),
            engine: PageEngine::Chromium,
            profile: profile.clone(),
            url: url.into(),
            title: "Snapshot".into(),
            favicon: None,
        });
        let visited_at = w.now;
        let history = w.open_tab(&window, "ardia://time-machine");
        if !still_open {
            w.close(&[&source]);
        }

        let saved_visit = |w: &World| {
            w.state
                .history_of(&profile)?
                .tab_visits()
                .find_map(|(_, visit)| {
                    (visit.tab == source && visit.at == visited_at).then(|| visit.clone())
                })
        };
        let saved = saved_visit(&w).expect("the visit in the snapshot");
        let before = w.order(&window).len();
        let restore = Action::RestoreHistorySnapshot {
            window: window.clone(),
            profile: profile.clone(),
            history_tab: history.clone(),
            tabs: vec![HistoryRestoreTab {
                source: Some((source.clone(), saved.generation)),
                url: saved.url.clone(),
                title: saved.title.clone(),
                favicon: saved.favicon.clone(),
                placement: saved.placement.clone(),
            }],
            close_others: false,
        };
        let outcome = w.act(restore.clone());
        let restored = outcome.tab.expect("the restored tab");
        assert_eq!(w.active(&window), history);
        assert_eq!(w.state.tabs[&restored].url, url);
        assert_eq!(restored == source, still_open);
        assert_eq!(w.order(&window).len(), before + usize::from(!still_open));
        if !still_open {
            assert_eq!(w.order(&window)[saved.placement.order.unwrap()], restored);
        }
        assert_eq!(w.act(restore).tab.as_ref(), Some(&restored));
        assert_eq!(saved_visit(&w).as_ref(), Some(&saved));
        check_invariants(&w.state);
    }
}

fn record_snapshot_tab(w: &mut World, tab: &TabId) -> HistoryRestoreTab {
    let saved = &w.state.tabs[tab];
    let profile = saved.profile_id.clone();
    w.act(Action::RecordTabVisit {
        tab: tab.clone(),
        engine: PageEngine::Chromium,
        profile: profile.clone(),
        url: saved.url.clone(),
        title: saved.url.clone(),
        favicon: None,
    });
    let (_, visit) = w
        .state
        .history_of(&profile)
        .unwrap()
        .tab_visits()
        .find(|(_, visit)| &visit.tab == tab && visit.at == w.now)
        .unwrap();
    HistoryRestoreTab {
        source: Some((visit.tab.clone(), visit.generation)),
        url: visit.url.clone(),
        title: visit.title.clone(),
        favicon: visit.favicon.clone(),
        placement: visit.placement.clone(),
    }
}

#[test]
fn a_snapshot_restores_nested_groups_in_order_and_reuses_each_open_tab_once() {
    let mut w = World::new();
    let window = w.open();
    let profile = w.default_profile();
    let shared_url = "https://same.example/";
    let first = w.open_tab(&window, shared_url);
    let second = w.open_tab(&window, shared_url);
    let third = w.open_tab(&window, "https://nested.example/");
    let outer = w
        .act(Action::CreateGroup {
            tabs: vec![first.clone()],
            name: "Outer".into(),
        })
        .group
        .unwrap();
    let inner = w
        .act(Action::CreateGroup {
            tabs: vec![second.clone(), third.clone()],
            name: "Inner".into(),
        })
        .group
        .unwrap();
    w.act(Action::MoveGroup {
        group: inner.clone(),
        before: None,
        pinned: false,
        parent: Some(outer.clone()),
    });
    let rows: Vec<_> = [&first, &second, &third]
        .into_iter()
        .map(|id| record_snapshot_tab(&mut w, id))
        .collect();
    w.act(Action::RemoveFromGroups {
        tabs: vec![first.clone(), second.clone(), third.clone()],
    });
    w.close(&[&first, &third]);
    let replacement = w.open_tab(&window, shared_url);
    let extra = w.open_tab(&window, "https://extra.example/");
    let history = w.open_tab(&window, "ardia://time-machine");
    let restore = Action::RestoreHistorySnapshot {
        window: window.clone(),
        profile,
        history_tab: history.clone(),
        tabs: vec![
            rows[2].clone(),
            rows[0].clone(),
            rows[1].clone(),
            rows[0].clone(),
        ],
        close_others: false,
    };
    let before = w.order(&window).len();
    w.act(restore.clone());
    let order = w.order(&window);
    let third = w
        .state
        .tabs
        .values()
        .find(|tab| tab.url == rows[2].url)
        .unwrap()
        .id
        .clone();
    assert_eq!(w.state.tabs[&third].page.kind, PageKind::Idle);
    assert_eq!(order.len(), before + 1);
    assert!(order.contains(&extra));
    assert_eq!(
        w.state.groups[&outer].tab_ids,
        [replacement.clone(), second.clone(), third.clone()]
    );
    assert_eq!(w.state.groups[&inner].tab_ids, [second.clone(), third]);
    assert_eq!(w.state.groups[&inner].parent_id.as_ref(), Some(&outer));
    assert_eq!(order[rows[0].placement.order.unwrap()], replacement);
    assert_eq!(order[rows[1].placement.order.unwrap()], second);
    w.state = reloaded(&w.state, w.now);
    w.act(restore);
    assert_eq!(w.order(&window), order);
    assert_eq!(w.active(&window), history);
    check_invariants(&w.state);
}

#[test]
fn replacing_a_snapshot_closes_extra_tabs_only_in_the_history_space_and_keeps_their_undo() {
    let mut w = World::new();
    let window = w.open();
    let home = w.default_profile();
    let saved = w.open_tab(&window, "https://saved.example/");
    let row = record_snapshot_tab(&mut w, &saved);
    let extra = w.open_tab(&window, "https://extra.example/");
    let other_window = w.open();
    let other_tab = w.open_tab(&other_window, &row.url);
    let work = w
        .act(Action::CreateProfile {
            name: "Work".into(),
            color: None,
            icon: None,
        })
        .profile
        .unwrap();
    w.act(Action::SwitchProfile {
        window: window.clone(),
        profile: work,
    });
    let work_tab = w.open_tab(&window, &row.url);
    w.act(Action::SwitchProfile {
        window: window.clone(),
        profile: home.clone(),
    });
    w.close(&[&saved]);
    let history = w.open_tab(&window, "ardia://time-machine?q=test");
    let restore = Action::RestoreHistorySnapshot {
        window: window.clone(),
        profile: home,
        history_tab: history.clone(),
        tabs: vec![row.clone()],
        close_others: true,
    };
    let other_order = w.order(&other_window);
    let restored = w.act(restore.clone()).tab.unwrap();
    assert_ne!(restored, work_tab);
    assert_ne!(restored, other_tab);
    assert_eq!(w.state.tabs[&restored].url, row.url);
    assert_eq!(w.state.view_tabs(window.as_str(), None).len(), 2);
    assert!(!w.state.tabs.contains_key(&extra));
    assert!(
        w.state
            .closed
            .tabs
            .iter()
            .any(|entry| entry.tab_id.as_ref() == Some(&extra))
    );
    assert!(w.state.tabs.contains_key(&work_tab));
    assert_eq!(w.order(&other_window), other_order);
    assert_eq!(w.active(&window), history);
    let order = w.order(&window);
    assert_eq!(w.act(restore).tab, Some(restored));
    assert_eq!(w.order(&window), order);
    check_invariants(&w.state);
}

#[test]
fn a_stale_or_invalid_snapshot_cannot_replace_any_tabs() {
    let mut w = World::new();
    let window = w.open();
    let profile = w.default_profile();
    let existing = w.open_tab(&window, "https://keep.example/");
    let row = record_snapshot_tab(&mut w, &existing);
    let history = w.open_tab(&window, "ardia://time-machine");
    let restore = |tabs| Action::RestoreHistorySnapshot {
        window: window.clone(),
        profile: profile.clone(),
        history_tab: history.clone(),
        tabs,
        close_others: true,
    };
    let mut invalid = row.clone();
    invalid.url = "javascript:void(0)".into();
    for tabs in [vec![], vec![row.clone(), invalid]] {
        let before = w.state.to_session_value();
        assert!(w.try_act(restore(tabs)).is_err());
        assert_eq!(w.state.to_session_value(), before);
    }
    w.act(Action::ActivateTab { tab: existing });
    let before = w.state.to_session_value();
    assert!(w.try_act(restore(vec![row])).is_err());
    assert_eq!(w.state.to_session_value(), before);
    check_invariants(&w.state);
}

#[test]
fn replacing_a_snapshot_keeps_history_open_when_its_pinned_split_partner_closes() {
    let mut w = World::new();
    let window = w.open();
    let profile = w.default_profile();
    let kept = w.open_tab(&window, "https://keep.example/");
    let row = record_snapshot_tab(&mut w, &kept);
    let extra = w.open_tab(&window, "https://pin.example/");
    let history = w.open_tab(&window, "ardia://time-machine");
    for tab in [&history, &extra] {
        w.act(Action::SetPin {
            tab: tab.clone(),
            pin: Some(TabPin::Row),
        });
    }
    w.act(Action::SplitTabs {
        tabs: vec![history.clone(), extra.clone()],
        orientation: Orientation::Horizontal,
    });
    w.act(Action::ActivateTab {
        tab: history.clone(),
    });
    w.act(Action::RestoreHistorySnapshot {
        window: window.clone(),
        profile,
        history_tab: history.clone(),
        tabs: vec![row],
        close_others: true,
    });
    assert_eq!(w.active(&window), history);
    assert!(w.state.tabs[&history].holds_page());
    assert!(w.state.tabs[&extra].is_unloaded());
    assert!(w.state.tabs[&kept].holds_page());
    check_invariants(&w.state);
}

#[test]
fn restoring_a_recorded_history_tab_reuses_the_control_tab() {
    let mut w = World::new();
    let window = w.open();
    let profile = w.default_profile();
    let previous = w.open_tab(&window, "ardia://time-machine");
    let row = record_snapshot_tab(&mut w, &previous);
    w.close(&[&previous]);
    let history = w.open_tab(&window, "ardia://time-machine");
    for close_others in [false, true] {
        let outcome = w.act(Action::RestoreHistorySnapshot {
            window: window.clone(),
            profile: profile.clone(),
            history_tab: history.clone(),
            tabs: vec![row.clone()],
            close_others,
        });
        assert_eq!(outcome.tab.as_ref(), Some(&history));
        assert_eq!(w.active(&window), history);
        assert_eq!(
            w.urls(&window)
                .iter()
                .filter(|url| *url == &row.url)
                .count(),
            1
        );
        check_invariants(&w.state);
    }
}

#[test]
fn restoring_a_snapshot_returns_its_recorded_active_page_or_first_restored_page() {
    let mut w = World::new();
    let window = w.open();
    let profile = w.default_profile();
    let first = w.open_tab(&window, "https://first.example/");
    let second = w.open_tab(&window, "https://second.example/");
    let history = w.open_tab(&window, "ardia://time-machine");
    let rows = [&history, &first, &second].map(|tab| record_snapshot_tab(&mut w, tab));
    for (active, expected) in [(Some(2), &second), (Some(0), &first), (None, &first)] {
        let tabs = rows
            .clone()
            .into_iter()
            .enumerate()
            .map(|(index, mut row)| {
                row.placement.order = Some(index);
                row.placement.active = active.map(|selected| selected == index);
                row
            })
            .collect();
        let outcome = w.act(Action::RestoreHistorySnapshot {
            window: window.clone(),
            profile: profile.clone(),
            history_tab: history.clone(),
            tabs,
            close_others: false,
        });
        assert_eq!(outcome.tab.as_ref(), Some(expected));
        assert_eq!(w.active(&window), history);
    }
    check_invariants(&w.state);
}

#[test]
fn switching_spaces_leaves_only_that_windows_time_machine_and_preserves_live_tabs() {
    let mut w = World::new();
    let home = w.default_profile();
    let work = w
        .act(Action::CreateProfile {
            name: "Work".into(),
            color: None,
            icon: None,
        })
        .profile
        .unwrap();
    let window = w.open();
    let live = w.open_tab(&window, "https://live.example/");
    let history = w.open_tab(&window, "ardia://time-machine?q=old");
    let other = w.open();
    let other_history = w.open_tab(&other, "ardia://time-machine");
    assert!(w.state.tabs.contains_key(&history));
    w.act(Action::SwitchProfile {
        window: window.clone(),
        profile: work,
    });
    assert!(!w.state.tabs.contains_key(&history));
    assert!(w.state.tabs.contains_key(&live));
    assert_eq!(w.active(&other), other_history);
    assert!(
        w.state
            .closed
            .tabs
            .iter()
            .all(|entry| entry.tab_id.as_ref() != Some(&history))
    );
    w.act(Action::SwitchProfile {
        window: window.clone(),
        profile: home,
    });
    assert_ne!(w.active_url(&window), "ardia://time-machine?q=old");
    check_invariants(&w.state);
}

#[test]
fn ordinary_history_and_a_history_tab_navigating_to_a_page_remain_open_on_tab_switch() {
    for navigating in [false, true] {
        let mut w = World::new();
        let window = w.open();
        let live = w.active(&window);
        let history = w.open_tab(
            &window,
            if navigating {
                "ardia://time-machine"
            } else {
                "ardia://history"
            },
        );
        if navigating {
            w.act(Action::Navigate {
                tab: history.clone(),
                input: "https://keep.example/".into(),
            });
        }
        w.act(Action::ActivateTab { tab: live.clone() });
        assert!(w.state.tabs.contains_key(&history));
        assert_eq!(w.active(&window), live);
        check_invariants(&w.state);
    }
}

#[test]
fn leaving_time_machine_on_a_pinned_site_preserves_its_home() {
    let mut w = World::new();
    let window = w.open();
    let live = w.active(&window);
    let url = "https://pinned.example/";
    let pinned = w.open_tab(&window, url);
    w.act(Action::SetPin {
        tab: pinned.clone(),
        pin: Some(TabPin::Row),
    });
    w.act(Action::UpdatePage {
        tab: pinned.clone(),
        update: ardia_state::actions::PageUpdate {
            url: Some("ardia://time-machine".into()),
            ..Default::default()
        },
    });
    assert!(w.state.shows_time_machine(&w.state.tabs[&pinned]));
    w.act(Action::ActivateTab { tab: live.clone() });
    assert_eq!(w.active(&window), live);
    assert_eq!(w.state.tabs[&pinned].url, url);
    assert!(w.state.tabs[&pinned].is_pinned());
    check_invariants(&w.state);
}

#[test]
fn entering_the_time_machine_address_preserves_the_page_and_its_history_tab() {
    let mut w = World::new();
    let window = w.open();
    let history = w.open_tab(&window, "ardia://history");
    let mode = w
        .act(Action::Navigate {
            tab: history.clone(),
            input: "ardia://time-machine".into(),
        })
        .tab
        .unwrap();
    assert_ne!(mode, history);
    assert_eq!(w.active(&window), mode);
    assert_eq!(w.state.tabs[&history].url, "ardia://history");
    w.act(Action::ActivateTab {
        tab: history.clone(),
    });
    assert!(!w.state.tabs.contains_key(&mode));
    assert_eq!(w.active(&window), history);
    check_invariants(&w.state);
}
