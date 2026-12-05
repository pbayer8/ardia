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

#[test]
fn idle_folding_adapts_to_zoom_and_keeps_scrubbing_reversible() {
    let points = Rc::new(vec![0, MINUTE, MINUTE + 20_000, 9 * MINUTE]);
    let mut graph = GraphState::new();
    graph.set_history(0, DAY_MS, points);
    graph.set_centered_window(MINUTE, DAY_MS);
    let wide = graph.chart().unwrap();
    assert_eq!(wide.axis.gaps(MINUTE, MINUTE + 20_000).count(), 0);
    assert_eq!(wide.axis.gaps(2 * MINUTE, 8 * MINUTE).count(), 1);
    graph.set_centered_window(MINUTE, 2 * MINUTE);
    let detail = graph.chart().unwrap();
    assert_eq!(detail.axis.gaps(MINUTE, MINUTE + 20_000).count(), 1);
    for t in [
        MINUTE,
        MINUTE + 200,
        MINUTE + 5400,
        MINUTE + 19_987,
        MINUTE + 20_000,
    ] {
        assert!((detail.axis.instant(detail.axis.units(t)) - t).abs() <= 1);
    }
}

#[test]
fn zooming_across_fold_thresholds_keeps_the_time_under_the_pointer() {
    let mut graph = GraphState::new();
    let points = Rc::new((0..120).map(|i| i * 10_000).collect());
    graph.set_history(0, 20 * MINUTE, points);
    graph.set_centered_window(10 * MINUTE, 3 * MINUTE);
    let old = graph.chart().unwrap();
    let pointer = 0.3;
    let x = old.viewport * pointer as f32;
    let at = old.at(x);
    graph.zoom_at(&old, pointer, 0.5);
    let zoomed = graph.chart().unwrap();
    assert!(!Rc::ptr_eq(&old.axis, &zoomed.axis));
    assert!(zoomed.end - zoomed.start < old.end - old.start);
    assert!((zoomed.x(at) - x).abs() <= 1.);
    let axis = zoomed.axis.clone();
    graph.pan_from(zoomed.center(), zoomed.units, 0.1);
    assert!(Rc::ptr_eq(&axis, &graph.chart().unwrap().axis));
}

#[test]
fn repeated_reveals_restart_the_outline_on_the_requested_surface() {
    use crate::sidebar::motion_clock;

    motion_clock::step_by_hand();
    let mut graph = GraphState::new();
    graph.highlight_snapshot_tab("reading".into(), 42);
    assert_eq!(graph.snapshot_outline("reading", 42, false), Some(2.));
    motion_clock::advance(Duration::from_millis(88));
    assert!(graph.snapshot_outline("reading", 42, false).unwrap() > 3.9);
    assert_eq!(graph.snapshot_outline("reading", 42, true), Some(2.));
    assert_eq!(graph.snapshot_outline("another", 42, false), None);
    graph.highlight_snapshot_tab("reading".into(), 42);
    assert_eq!(graph.snapshot_outline("reading", 42, false), Some(2.));
    graph.focus_on(FocusTarget::Lane("reading".into()), 42);
    assert_eq!(graph.snapshot_outline("reading", 42, false), None);
    motion_clock::advance(Duration::from_millis(88));
    assert!(graph.outline.as_ref().unwrap().width(false) > 3.9);
    motion_clock::advance(Duration::from_secs(1));
    assert_eq!(graph.outline.as_ref().unwrap().width(false), 2.);
    motion_clock::run_freely();
}
