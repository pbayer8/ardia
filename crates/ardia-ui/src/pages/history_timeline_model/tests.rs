use super::*;
use ardia_state::history::{TabPlacement, TabVisit};
use ardia_state::model::PageEngine;

#[test]
fn reopening_connects_only_the_supported_interval_and_shared_layout() {
    let mut state = BrowserState::default();
    let window = WindowId::from("desk");
    let profile = ProfileId::from("default");
    let group = HistoryGroup {
        id: "reading".into(),
        name: "Reading".into(),
        color: None,
        collapsed: Some(false),
        pinned: false,
    };
    let before = TabPlacement {
        window: window.clone(),
        active: Some(true),
        asleep: Some(false),
        groups: vec![group.clone()],
        pinned: true,
        tile: false,
        tile_folder: None,
        order: Some(1),
    };
    let after = TabPlacement {
        asleep: Some(true),
        order: Some(2),
        pinned: false,
        ..before.clone()
    };
    let url = "https://reading.test/";
    let mut history = History::default();
    history.record_tab_visit(
        url,
        TabVisit {
            url: url.into(),
            title: "Reading list".into(),
            favicon: None,
            engine: PageEngine::Chromium,
            profile: profile.clone(),
            tab: TabId::from("book"),
            generation: 0,
            opener: None,
            opened_at: 100,
            at: 100,
            placement: before,
            ended: None,
            opening_recorded: true,
            observation: false,
            restart_gaps: vec![(200, 400), (500, 600)],
            moves: vec![
                (200, None),
                (400, Some(after.clone())),
                (500, None),
                (550, None),
                (600, Some(after)),
            ],
        },
        None,
    );
    let key = state.engine_profile(&profile);
    Arc::make_mut(&mut state.history).insert(key, Arc::new(history));
    let timeline = Timeline::build(&state, &profile, &window, 900);
    let day = timeline.slice(100, 900, 900);
    let lane = &day.lanes[0];
    assert_eq!(lane.inferred, [(200, 400)]);
    assert_eq!(lane.sleeping, [(400, 500)]);
    assert_eq!(lane.end, Some(600));
    assert_eq!(lane.snapshot_at(199).unwrap().active, Some(true));
    let middle = lane.snapshot_at(200).unwrap();
    assert!(middle.inferred && middle.in_window);
    assert_eq!(middle.active, None);
    assert_eq!(middle.asleep, None);
    assert_eq!(middle.order, None);
    assert!(!middle.pinned);
    assert_eq!(middle.groups, [group]);
    assert_eq!(lane.snapshot_at(400).unwrap().asleep, Some(true));
    assert!(lane.snapshot_at(525).is_none());
    assert!(lane.snapshot_at(601).is_none());
    let clipped = timeline.slice(225, 350, 900);
    assert_eq!(clipped.lanes[0].inferred, [(200, 350)]);
    assert_eq!(timeline.counts(200, 399).1, 0);
    assert!(!timeline.activity.contains(&200));
}

#[test]
fn a_background_link_has_one_timeline_tab_and_keeps_separate_brief_visits() {
    use ardia_state::actions::{Action, NewTab};
    use ardia_state::ids::IdGen;
    use ardia_state::persistence::session::{LoadOptions, SessionData};
    use ardia_state::windows::WindowKind;

    let mut state = BrowserState::from_session(SessionData::fresh(LoadOptions::default()), 1);
    let ids = IdGen::with_launch("timeline");
    let source_url = "https://source.test/";
    let win = state
        .apply(
            Action::OpenWindow {
                kind: WindowKind::Main,
                profile: None,
                url: Some(source_url.into()),
                frame: None,
            },
            100,
            &ids,
        )
        .unwrap()
        .window
        .unwrap();
    let source = state.windows[&win].active_tab().unwrap().clone();
    let profile = state.windows[&win].profile_id.clone();
    let url = "https://child.test/";
    let record = |state: &mut BrowserState, tab: &TabId, url: &str, at| {
        state
            .apply(
                Action::RecordTabVisit {
                    tab: tab.clone(),
                    engine: PageEngine::Chromium,
                    profile: profile.clone(),
                    url: url.into(),
                    title: url.into(),
                    favicon: None,
                },
                at,
                &ids,
            )
            .unwrap();
    };
    record(&mut state, &source, source_url, 800);
    let child = state
        .apply(
            Action::NewTab {
                window: win.clone(),
                tab: NewTab {
                    url: Some(url.into()),
                    opener: Some(source.clone()),
                    background: true,
                    ..Default::default()
                },
            },
            900,
            &ids,
        )
        .unwrap()
        .tab
        .unwrap();
    record(&mut state, &child, url, 1000);
    assert_eq!(state.windows[&win].active_tab(), Some(&source));
    for (engine_times, loose) in [
        (vec![899, 998, 1001], vec![899, 1001]),
        (vec![997, 998, 1001], vec![997, 998, 1001]),
        (vec![998, 1000, 1001], vec![998, 1001]),
    ] {
        let mut sample = state.clone();
        sample
            .apply(
                Action::MergeEngineHistory {
                    profile: profile.clone(),
                    deletion_version: 0,
                    entries: vec![
                        HistoryEntry {
                            url: source_url.into(),
                            title: "Source".into(),
                            favicon: None,
                            visits: 1,
                            last_visit: 798,
                            visit_times: Vec::new(),
                        },
                        HistoryEntry {
                            url: url.into(),
                            title: "Child".into(),
                            favicon: None,
                            visits: engine_times.len() as u32,
                            last_visit: 1001,
                            visit_times: engine_times,
                        },
                    ],
                },
                1002,
                &ids,
            )
            .unwrap();
        let timeline = Timeline::build(&sample, &profile, &win, 1003);
        let slice = timeline.slice(100, 1003, 1003);
        let child_lane = slice
            .lanes
            .iter()
            .find(|l| l.id == trace_id(&child, 0))
            .unwrap();
        assert_eq!(child_lane.parent, Some(trace_id(&source, 0)));
        assert_eq!(child_lane.snapshot_at(1000).unwrap().active, Some(false));
        let loose_times: Vec<_> = slice
            .lanes
            .iter()
            .filter(|l| !l.attributed)
            .map(|l| l.start)
            .collect();
        assert_eq!(loose_times, loose);
    }
}
