use super::*;
use crate::pages::history_timeline_model::Timeline;
use ardia_state::history::{History, TabPlacement, TabVisit};
use ardia_state::model::PageEngine;
use ardia_state::{BrowserState, ProfileId, TabId, WindowId};
use std::sync::Arc;

fn reopened_lane() -> Rc<TimelineSlice> {
    let profile = ProfileId::from("default");
    let window = WindowId::from("desk");
    let mut history = History::default();
    let url = "https://reading.test/";
    let pinned = TabPlacement {
        window: window.clone(),
        active: Some(true),
        asleep: Some(false),
        pinned: true,
        tile: false,
        groups: vec![],
        tile_folder: None,
        order: Some(0),
    };
    let sleeping = TabPlacement {
        pinned: false,
        asleep: Some(true),
        ..pinned.clone()
    };
    let awake = TabPlacement {
        asleep: Some(false),
        ..sleeping.clone()
    };
    history.record_tab_visit(
        url,
        TabVisit {
            url: url.into(),
            favicon: None,
            engine: PageEngine::Chromium,
            observation: false,
            opening_recorded: true,
            profile: profile.clone(),
            tab: TabId::from("reading"),
            generation: 0,
            opener: None,
            opened_at: 100,
            at: 100,
            title: "Reading".into(),
            placement: pinned,
            restart_gaps: vec![(200, 400), (600, 800)],
            moves: vec![
                (200, None),
                (400, Some(sleeping)),
                (450, Some(awake.clone())),
                (600, None),
                (800, Some(awake)),
            ],
            ended: None,
        },
        None,
    );
    let mut state = BrowserState::default();
    let key = state.engine_profile(&profile);
    Arc::make_mut(&mut state.history).insert(key, Arc::new(history));
    let timeline = Timeline::build(&state, &profile, &window, 900);
    Rc::new(timeline.slice(100, 900, 900))
}

#[test]
fn a_tab_spans_the_gap_in_the_section_its_layout_supports() {
    let day = reopened_lane();
    let layout = LaneLayout::new(&day, &projection::Folds::default());
    let pinned = layout.row_at(0, 150).unwrap();
    let regular = layout.row_at(0, 475).unwrap();
    assert_ne!(pinned, regular);
    assert_eq!(layout.row_at(0, 300), Some(regular));
    assert_eq!(layout.row_at(0, 700), Some(regular));
}

#[test]
fn a_recorded_visit_lights_only_the_part_of_a_layout_gap_observed_from_inside_it() {
    let day = reopened_lane();
    let lane = &day.lanes[0];
    let mut page = lane.visits[0].clone();
    page.duration_ms = Some(250);
    assert_eq!(evidence_at(lane, &page, 199), Evidence::Page);
    assert_eq!(evidence_at(lane, &page, 200), Evidence::Inferred);
    assert_eq!(observation_span(lane, &page, 900, 199), (100, 200));
    assert_eq!(evidence_at(lane, &page, 400), Evidence::Asleep);
    assert_eq!(observation_span(lane, &page, 900, 475), (400, 600));

    page.at = 250;
    page.duration_ms = Some(75);
    page.inferred_tab = true;
    assert_eq!(evidence_at(lane, &page, 300), Evidence::Page);
    assert_eq!(observation_span(lane, &page, 900, 300), (250, 325));
    assert_eq!(evidence_at(lane, &page, 325), Evidence::Inferred);
    assert_eq!(
        evidence_boundaries(lane, &page, 250, 425),
        [250, 325, 400, 425]
    );
    page.duration_ms = Some(650);
    assert_eq!(evidence_at(lane, &page, 700), Evidence::Inferred);
}
