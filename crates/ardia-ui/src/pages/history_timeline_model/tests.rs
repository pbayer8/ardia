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
