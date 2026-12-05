use ardia_state::Action;
use ardia_state::model::Orientation;
use ardia_state::settings::PeekButtons;
use gpui::TestAppContext;

use super::support::Browser;
use crate::content::split_view::{DropContext, PaneDrop, PaneDropSide, drop_actions, drop_rules};
use crate::window::layout::Rect;

fn find_open(browser: &Browser) -> bool {
    browser
        .state()
        .tab(browser.active().as_str())
        .is_some_and(|t| t.live.find.open)
}

#[gpui::test]
fn find_steps_only_on_enter_and_reopens_from_find_next(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    browser.keys(cx, "cmd-g");
    assert!(find_open(&browser));
    assert!(browser.bounds(cx, "find-bar").is_some());
    browser.typed(cx, "docs");
    let active = |browser: &Browser| {
        browser
            .state()
            .tab(browser.active().as_str())
            .expect("tab")
            .live
            .find
            .active
    };
    assert_eq!(active(&browser), 1);
    browser.keys(cx, "down");
    browser.keys(cx, "up");
    assert_eq!(active(&browser), 1);
    browser.keys(cx, "enter");
    assert_eq!(active(&browser), 2);
    let width = browser.bounds(cx, "find-bar").expect("bar").size.width;
    assert_eq!(
        width,
        crate::scale::px(crate::content::find_bar::FIND_WIDTH)
    );
}

#[gpui::test]
fn the_peek_bar_offers_split_open_and_close(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let source = browser.active();
    browser.act(
        cx,
        Action::OpenPeek {
            window: browser.window.clone(),
            url: "https://peek.example/page".into(),
            source: Some(source.clone()),
        },
    );
    assert!(browser.bounds(cx, "peek-bar").is_some());
    assert!(browser.bounds(cx, "peek-side-buttons").is_none());
    let card = browser.bounds(cx, "peek-card").expect("a card");
    let page = browser.bounds(cx, "peek-page").expect("a page");
    assert!(page.origin.y > card.origin.y);
    browser.click(cx, "peek-split");
    let state = browser.state();
    assert!(state.shown_peek(browser.window.as_str()).is_none());
    let split = state.split_of(source.as_str()).expect("a split");
    assert_eq!(split.pane_count(), 2);
    let peeked = browser.active();
    assert_ne!(peeked, source);
    assert!(split.contains(peeked.as_str()));
}

fn peek_page_shape(
    cx: &mut TestAppContext,
    page_frame: u8,
) -> (gpui::Corners<gpui::Pixels>, gpui::Corners<gpui::Pixels>) {
    let browser = Browser::open(cx);
    browser.act(
        cx,
        Action::UpdateSettings {
            patch: ardia_state::settings::SettingsPatch::new().set("pageFrame", page_frame),
            from_sync: false,
        },
    );
    browser.act(
        cx,
        Action::OpenPeek {
            window: browser.window.clone(),
            url: "https://peek.example/frameless".into(),
            source: Some(browser.active()),
        },
    );
    browser.open_peek_fully(cx);
    let peeked = browser
        .state()
        .shown_peek(browser.window.as_str())
        .expect("a peek")
        .tab_id
        .clone();
    browser.host.set_native_views(
        peeked.clone(),
        Some(ardia_engine::NativeViewHandle(
            std::ptr::NonNull::<u8>::dangling().as_ptr().cast(),
        )),
        None,
    );
    browser.redraw(cx);
    browser
        .handle
        .read_with(cx, |view, cx| {
            (
                view.natives
                    .corners(&peeked, cx)
                    .expect("the peeked page is mounted"),
                view.natives
                    .hole_of(&peeked, cx)
                    .expect("the peeked page is mounted"),
            )
        })
        .expect("open")
}

#[gpui::test]
fn a_peek_keeps_round_bottom_corners_with_no_page_frame(cx: &mut TestAppContext) {
    let (corners, hole) = peek_page_shape(cx, 0);
    let card_radius = crate::scale::px(crate::little_ardia::small_chrome::SMALL_WINDOW_RADIUS);
    assert_eq!(corners.bottom_left, card_radius);
    assert_eq!(corners.bottom_right, card_radius);
    assert_eq!(corners.top_left, crate::scale::px(0.));
    assert_eq!(hole.bottom_left, corners.bottom_left);
    assert_eq!(hole.bottom_right, corners.bottom_right);
    assert_eq!(hole.top_left, crate::scale::px(0.));
    assert_eq!(hole.top_right, crate::scale::px(0.));
}

#[gpui::test]
fn a_thin_framed_peek_erases_its_whole_page_rectangle(cx: &mut TestAppContext) {
    assert_eq!(peek_page_shape(cx, 4).1, gpui::Corners::default());
}

#[gpui::test]
fn a_wide_framed_peek_erases_its_whole_page_rectangle(cx: &mut TestAppContext) {
    assert_eq!(peek_page_shape(cx, 9).1, gpui::Corners::default());
}

#[gpui::test]
fn peek_buttons_move_beside_the_card_and_the_scrim_closes_it(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    browser.act(
        cx,
        Action::UpdateSettings {
            patch: ardia_state::settings::SettingsPatch::new().set("peekButtons", "right"),
            from_sync: false,
        },
    );
    assert_eq!(browser.state().settings.peek_buttons, PeekButtons::Right);
    browser.act(
        cx,
        Action::OpenPeek {
            window: browser.window.clone(),
            url: "https://peek.example".into(),
            source: None,
        },
    );
    let side = browser
        .bounds(cx, "peek-side-buttons")
        .expect("side buttons");
    let card = browser.bounds(cx, "peek-card").expect("a card");
    assert!(side.origin.x > card.origin.x + card.size.width);
    browser.open_peek_fully(cx);
    let scrim = browser.bounds(cx, "peek-scrim").expect("a scrim");
    let mut visual = gpui::VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_click(
        scrim.origin + gpui::point(crate::scale::px(4.), crate::scale::px(4.)),
        gpui::Modifiers::none(),
    );
    visual.run_until_parked();
    browser.settle_peek(cx);
    assert!(browser.bounds(cx, "peek-overlay").is_none());
}

#[gpui::test]
fn dropping_a_tab_on_a_page_edge_splits_beside_it(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let first = browser.active();
    let second = browser.new_tab(cx, "https://second.example");
    browser.act(cx, Action::ActivateTab { tab: first.clone() });
    let state = browser.state();
    let window = state
        .window(browser.window.as_str())
        .expect("window")
        .clone();
    let panes = vec![(first.clone(), Rect::new(0.0, 0.0, 1000.0, 600.0))];
    let ctx = DropContext::new(&state, &window);
    let rules = drop_rules(&ctx, &panes, &second).expect("droppable");
    assert!(!rules.sides.contains(&PaneDropSide::Center));
    let actions = drop_actions(
        &second,
        &PaneDrop {
            tab: first.clone(),
            side: PaneDropSide::Left,
        },
    );
    for action in actions {
        browser.act(cx, action);
    }
    let state = browser.state();
    let split = state.split_of(first.as_str()).expect("a split");
    assert_eq!(split.tab_ids(), vec![second.clone(), first.clone()]);
    assert_eq!(split.orientation, Orientation::Horizontal);
    assert_eq!(browser.active(), second);
    assert!(browser.bounds(cx, "split-focus-ring").is_some());
    assert!(browser.bounds(cx, "split-handle-0").is_some());
}

#[gpui::test]
fn little_ardia_has_history_buttons_and_icon_actions(cx: &mut TestAppContext) {
    use std::sync::Arc;

    use ardia_state::windows::WindowKind;

    use crate::little_ardia::LittleArdiaWindowView;
    use crate::{OpenWindowTarget, UiHost, open_little_ardia_window};

    cx.update(crate::bind_global_keybindings);
    let host = crate::mock::MockUiHost::fresh();
    let little = host
        .open_window(WindowKind::LittleArdia, Some("https://news.example/story"))
        .expect("a little window");
    let tab = host
        .store()
        .snapshot()
        .active_tab(little.as_str())
        .expect("a little tab")
        .id
        .clone();
    host.stage(|staged| {
        staged.navigation.insert(
            tab.clone(),
            ["https://news.example/", "https://news.example/story"]
                .iter()
                .enumerate()
                .map(
                    |(index, url)| crate::window::page_overlays::NavigationStep {
                        url: (*url).into(),
                        title: format!("Page {index}"),
                        current: index == 1,
                    },
                )
                .collect(),
        );
    });
    host.dispatch(Action::UpdatePage {
        tab,
        update: ardia_state::actions::PageUpdate {
            can_go_back: Some(true),
            ..Default::default()
        },
    });
    let shared: Arc<dyn UiHost> = host;
    let handle = cx
        .update(|cx| {
            open_little_ardia_window(
                shared,
                OpenWindowTarget {
                    window_id: little.clone(),
                    ..OpenWindowTarget::default()
                },
                cx,
            )
        })
        .expect("little ardia opens")
        .downcast::<LittleArdiaWindowView>()
        .expect("a little ardia window");
    cx.run_until_parked();
    let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
    visual.run_until_parked();
    let back = visual.debug_bounds("little-back").expect("a back button");
    let forward = visual
        .debug_bounds("little-forward")
        .expect("a forward button");
    let field = visual
        .debug_bounds("little-ardia-address")
        .expect("an address field");
    let copy = visual.debug_bounds("little-copy").expect("a copy button");
    let open = visual.debug_bounds("little-open").expect("an open button");
    let x = |b: gpui::Bounds<gpui::Pixels>| crate::scale::logical_point(b.origin).0;
    assert_eq!(x(back), crate::little_ardia::nav_left());
    assert_eq!(x(forward) - x(back), crate::little_ardia::nav_pitch());
    assert_eq!(x(field), crate::little_ardia::field_left());
    assert_eq!(x(open) - x(copy), 30.0);
    assert!(visual.debug_bounds("little-profile").is_none());
    assert!(visual.debug_bounds("history-menu").is_none());
    visual.simulate_mouse_down(
        back.center(),
        gpui::MouseButton::Right,
        gpui::Modifiers::none(),
    );
    visual.simulate_mouse_up(
        back.center(),
        gpui::MouseButton::Right,
        gpui::Modifiers::none(),
    );
    visual.run_until_parked();
    assert!(visual.debug_bounds("history-item-0").is_some());
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert!(visual.debug_bounds("history-menu").is_none());
    visual.simulate_click(copy.center(), gpui::Modifiers::none());
    visual.run_until_parked();
    assert_eq!(
        visual.read_from_clipboard().and_then(|c| c.text()),
        Some("https://news.example/story".to_owned())
    );
}

#[gpui::test]
fn drops_keep_the_split_orientation_and_stack_across_it(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let first = browser.active();
    let second = browser.new_tab(cx, "https://second.example");
    let third = browser.new_tab(cx, "https://third.example");
    browser.act(
        cx,
        Action::SplitTabs {
            tabs: vec![first.clone(), second.clone()],
            orientation: Orientation::Horizontal,
        },
    );
    for action in drop_actions(
        &third,
        &PaneDrop {
            tab: second,
            side: PaneDropSide::Bottom,
        },
    ) {
        browser.act(cx, action);
    }
    let state = browser.state();
    let split = state.split_of(first.as_str()).expect("a split");
    assert_eq!(split.orientation, Orientation::Horizontal);
    assert_eq!(split.pane_count(), 3);
    assert!(split.is_stacked(third.as_str()));
    assert_eq!(browser.active(), third);
}

#[gpui::test]
fn an_empty_split_pane_offers_tabs_and_takes_one(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let first = browser.active();
    let other = browser.new_tab(cx, "https://other.example");
    browser.act(cx, Action::ActivateTab { tab: first.clone() });
    browser.act(
        cx,
        Action::OpenSplitPane {
            window: browser.window.clone(),
            side: ardia_state::splits::SplitSide::Right,
            url: None,
        },
    );
    browser.redraw(cx);
    assert!(browser.bounds(cx, "split-empty").is_some());
    let empty = browser.active();
    assert_ne!(empty, first);
    let state = browser.state();
    let offered = crate::content::split_empty::split_suggestions(&state, &empty);
    assert_eq!(offered, vec![other.clone()]);
    browser.act(
        cx,
        Action::ReplaceSplitPane {
            pane: empty.clone(),
            tab: other.clone(),
        },
    );
    let state = browser.state();
    assert!(state.tab(empty.as_str()).is_none());
    let split = state.split_of(first.as_str()).expect("a split");
    assert_eq!(split.tab_ids(), vec![first.clone(), other.clone()]);
    assert_eq!(browser.active(), other);
}

#[gpui::test]
fn escape_closes_an_empty_split_pane(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let first = browser.active();
    browser.act(
        cx,
        Action::OpenSplitPane {
            window: browser.window.clone(),
            side: ardia_state::splits::SplitSide::Right,
            url: None,
        },
    );
    browser.redraw(cx);
    browser.keys(cx, "escape");
    let state = browser.state();
    assert!(state.split_of(first.as_str()).is_none());
    assert_eq!(browser.active(), first);
}

#[gpui::test]
fn find_and_replace_shows_the_replace_row_and_asks_the_page(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let tab = browser.active();
    browser
        .handle
        .update(cx, |view, window, cx| {
            view.handle(
                crate::msg::Msg::Find(crate::msg::FindMsg::OpenReplace),
                window,
                cx,
            )
        })
        .expect("open");
    cx.run_until_parked();
    browser.typed(cx, "docs");
    assert!(browser.bounds(cx, "find-replace-all").is_some());
    browser.click(cx, "find-replace-all");
    assert!(
        browser
            .host
            .calls()
            .contains(&crate::mock::HostCall::Replace {
                tab,
                query: "docs".into(),
                replacement: String::new(),
                all: true,
            })
    );
}

#[gpui::test]
fn a_replace_draft_stays_with_its_tab(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let first = browser.active();
    let open_replace = |browser: &Browser, cx: &mut TestAppContext| {
        browser
            .handle
            .update(cx, |view, window, cx| {
                view.handle(
                    crate::msg::Msg::Find(crate::msg::FindMsg::OpenReplace),
                    window,
                    cx,
                )
            })
            .expect("open");
        cx.run_until_parked();
    };
    open_replace(&browser, cx);
    browser
        .handle
        .update(cx, |view, window, cx| {
            view.replace_input.update(cx, |input, cx| {
                input.set_text("swapped", false, cx);
            });
            view.handle(
                crate::msg::Msg::FindIn(first.clone(), crate::msg::FindMsg::Close),
                window,
                cx,
            );
        })
        .expect("open");
    cx.run_until_parked();
    let draft = |browser: &Browser, cx: &mut TestAppContext| {
        browser
            .handle
            .update(cx, |view, _, cx| {
                view.replace_input.read(cx).text().to_owned()
            })
            .expect("open")
    };
    open_replace(&browser, cx);
    assert_eq!(draft(&browser, cx), "", "a closed bar kept its replacement");
    browser
        .handle
        .update(cx, |view, _, cx| {
            view.replace_input.update(cx, |input, cx| {
                input.set_text("only here", false, cx);
            });
        })
        .expect("open");
    let second = browser.new_tab(cx, "https://example.com/other");
    browser.act(cx, ardia_state::Action::ActivateTab { tab: second });
    open_replace(&browser, cx);
    assert_eq!(
        draft(&browser, cx),
        "",
        "another tab showed this tab's replacement"
    );
}

#[test]
fn replace_notes_follow_the_old_copy() {
    use crate::host::ReplaceNote;
    assert_eq!(
        ReplaceNote::of(false, 0, false, 5).map(|n| (n.text, n.error)),
        Some(("Not in a text field".to_owned(), true))
    );
    assert_eq!(ReplaceNote::of(true, 1, false, 5), None);
    assert_eq!(
        ReplaceNote::of(true, 3, true, 5).map(|n| (n.text, n.error)),
        Some(("3 replaced".to_owned(), false))
    );
    assert_eq!(
        ReplaceNote::of(true, 0, false, 5).map(|n| (n.text, n.error)),
        Some(("No matches".to_owned(), true))
    );
    let note = ReplaceNote::of(true, 0, true, 1000).expect("note");
    assert!(note.shown_at(1000) && note.shown_at(3199) && !note.shown_at(3200));
}

#[test]
fn a_spread_pinch_opens_little_ardia_in_the_main_window() {
    use ardia_state::windows::WindowKind;

    use crate::UiHost;
    use crate::primitives::pinch::pinch_step;

    let host = crate::mock::MockUiHost::fresh();
    let little = host
        .open_window(WindowKind::LittleArdia, Some("https://news.example"))
        .expect("a little window");
    let shared: std::sync::Arc<dyn UiHost> = host.clone();
    let mut leaving = false;
    let mut zoom = crate::little_ardia::gestures::LittleZoom::default();
    let mut motion = crate::little_ardia::LittlePinch {
        host: shared,
        window: little.clone(),
        full_screen: false,
        reduce: false,
        leaving: &mut leaving,
        zoom: &mut zoom,
        now: std::time::Instant::now(),
    };
    pinch_step(&mut motion, gpui::TouchPhase::Started, 0.0);
    pinch_step(&mut motion, gpui::TouchPhase::Ended, 0.1);
    assert!(
        !host
            .calls()
            .contains(&crate::mock::HostCall::LittleToMain(little.clone()))
    );
    pinch_step(&mut motion, gpui::TouchPhase::Ended, 0.35);
    assert!(
        host.calls()
            .contains(&crate::mock::HostCall::LittleToMain(little))
    );
}

#[gpui::test]
fn a_peek_opened_at_a_click_remembers_the_point(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let source = browser.active();
    browser.act(
        cx,
        Action::OpenPeekAt {
            window: browser.window.clone(),
            url: "https://peek.example".into(),
            source: Some(source),
            click_px: [240.0, f32::NAN],
        },
    );
    let state = browser.state();
    let peek = state.shown_peek(browser.window.as_str()).expect("a peek");
    assert_eq!(peek.click_px, None);
    browser.keys(cx, "escape");
    let source = browser.active();
    browser.act(
        cx,
        Action::OpenPeekAt {
            window: browser.window.clone(),
            url: "https://peek.example".into(),
            source: Some(source),
            click_px: [240.0, 96.0],
        },
    );
    let state = browser.state();
    let peek = state.shown_peek(browser.window.as_str()).expect("a peek");
    assert_eq!(peek.click_px, Some([240.0, 96.0]));
    assert!(browser.bounds(cx, "peek-overlay").is_some());
}

#[gpui::test]
fn dragging_a_pane_onto_the_far_side_of_its_neighbour_moves_it(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let first = browser.active();
    let second = browser.new_tab(cx, "https://second.example");
    browser.act(
        cx,
        Action::SplitTabs {
            tabs: vec![first.clone(), second.clone()],
            orientation: Orientation::Horizontal,
        },
    );
    let state = browser.state();
    let window = state
        .window(browser.window.as_str())
        .expect("window")
        .clone();
    let panes = vec![
        (first.clone(), Rect::new(0.0, 0.0, 500.0, 600.0)),
        (second.clone(), Rect::new(504.0, 0.0, 500.0, 600.0)),
    ];
    let ctx = DropContext::new(&state, &window);
    let rules = drop_rules(&ctx, &panes, &first).expect("its own pane can move");
    assert!(rules.sides.contains(&PaneDropSide::Center));
    let target = crate::content::split_view::pane_drop_target(
        &rules.candidates,
        990.0,
        300.0,
        None,
        rules.sides,
    )
    .expect("a target");
    assert_eq!(target.side, PaneDropSide::Right);
    for action in drop_actions(&first, &target) {
        browser.act(cx, action);
    }
    let state = browser.state();
    let split = state.split_of(first.as_str()).expect("still split");
    assert_eq!(split.tab_ids(), vec![second, first.clone()]);
    let swap = crate::content::split_view::pane_drop_target(
        &rules.candidates,
        754.0,
        300.0,
        None,
        rules.sides,
    )
    .expect("a target");
    assert_eq!(swap.side, PaneDropSide::Center);
}

#[gpui::test]
fn escape_cancels_a_pane_drag_without_moving_anything(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let first = browser.active();
    let second = browser.new_tab(cx, "https://second.example");
    browser.act(
        cx,
        Action::SplitTabs {
            tabs: vec![first.clone(), second.clone()],
            orientation: Orientation::Horizontal,
        },
    );
    browser.act(cx, Action::ActivateTab { tab: first.clone() });
    let look = crate::content::pane_drag::PaneButtonLook {
        size: 30.0,
        radius: 7.0,
        glyph: crate::primitives::icons::Icon::Split,
        glyph_size: 13.0,
        fill: gpui::black(),
        ink: gpui::white(),
    };
    browser
        .handle
        .update(cx, |_, window, cx| {
            let down = gpui::MouseDownEvent {
                button: gpui::MouseButton::Left,
                position: gpui::point(crate::scale::px(400.), crate::scale::px(20.)),
                modifiers: gpui::Modifiers::none(),
                click_count: 1,
                first_mouse: false,
            };
            crate::content::pane_drag::press(first.clone(), look, &down, window, cx);
        })
        .expect("open");
    cx.run_until_parked();
    assert!(browser.bounds(cx, "pane-drag-layer").is_some());
    let mut visual = gpui::VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_move(
        gpui::point(crate::scale::px(1100.), crate::scale::px(400.)),
        Some(gpui::MouseButton::Left),
        gpui::Modifiers::none(),
    );
    visual.run_until_parked();
    assert!(browser.bounds(cx, "pane-drag-ghost").is_some());
    browser.keys(cx, "escape");
    assert!(browser.bounds(cx, "pane-drag-ghost").is_none());
    let mut visual = gpui::VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_up(
        gpui::point(crate::scale::px(1100.), crate::scale::px(400.)),
        gpui::MouseButton::Left,
        gpui::Modifiers::none(),
    );
    visual.run_until_parked();
    let state = browser.state();
    let split = state.split_of(first.as_str()).expect("still split");
    assert_eq!(split.tab_ids(), vec![first, second]);
}

#[gpui::test]
fn open_as_tab_from_the_menu_runs_the_peek_motion(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    browser.act(
        cx,
        Action::OpenPeek {
            window: browser.window.clone(),
            url: "https://menu.example".into(),
            source: None,
        },
    );
    browser.open_peek_fully(cx);
    browser.act(
        cx,
        Action::SetPopover {
            window: browser.window.clone(),
            popover: Some(ardia_state::windows::Popover::Custom(
                "command:openFile".into(),
            )),
        },
    );
    assert_eq!(
        browser.view(cx, |view| view.peek_motion.motion().phase()),
        crate::content::peek_motion::PeekPhase::Promoting
    );
    assert!(
        browser
            .state()
            .shown_peek(browser.window.as_str())
            .is_some()
    );
    let before = browser.tab_count();
    browser.settle_peek(cx);
    assert!(
        browser
            .state()
            .shown_peek(browser.window.as_str())
            .is_none()
    );
    assert_eq!(browser.tab_count(), before + 1);
}

fn pinch_at(
    visual: &mut gpui::VisualTestContext,
    at: gpui::Point<gpui::Pixels>,
    phase: gpui::TouchPhase,
    delta: f32,
) -> bool {
    visual.simulate_mouse_move(at, None, gpui::Modifiers::none());
    let propagates = visual.update(|window, cx| {
        window
            .dispatch_event(
                gpui::PlatformInput::Pinch(gpui::PinchEvent {
                    position: at,
                    delta,
                    modifiers: gpui::Modifiers::none(),
                    phase,
                    ..Default::default()
                }),
                cx,
            )
            .propagate
    });
    visual.run_until_parked();
    propagates
}

#[gpui::test]
fn a_pinch_on_the_open_peek_card_is_consumed_and_the_page_keeps_its_zoom(cx: &mut TestAppContext) {
    use crate::content::peek_motion::PeekPhase;
    use gpui::TouchPhase;

    let browser = Browser::open(cx);
    browser.act(
        cx,
        Action::OpenPeek {
            window: browser.window.clone(),
            url: "https://pinch.example".into(),
            source: None,
        },
    );
    let card = browser.bounds(cx, "peek-card").expect("a card");
    let mut visual = gpui::VisualTestContext::from_window(browser.handle.into(), cx);
    assert!(
        pinch_at(&mut visual, card.center(), TouchPhase::Started, 0.0),
        "a peek still waiting to paint leaves the pinch to the page"
    );
    pinch_at(&mut visual, card.center(), TouchPhase::Ended, 0.0);
    browser.open_peek_fully(cx);
    let card = browser.bounds(cx, "peek-card").expect("a card");
    let scrim = browser.bounds(cx, "peek-scrim").expect("a scrim");
    let mut visual = gpui::VisualTestContext::from_window(browser.handle.into(), cx);
    let corner = scrim.origin + gpui::point(crate::scale::px(4.), crate::scale::px(4.));
    assert!(
        pinch_at(&mut visual, corner, TouchPhase::Started, 0.0),
        "a pinch beside the card reaches the page beneath"
    );
    pinch_at(&mut visual, corner, TouchPhase::Ended, 0.0);
    assert!(!pinch_at(
        &mut visual,
        card.center(),
        TouchPhase::Started,
        0.0
    ));
    assert_eq!(
        browser.view(cx, |view| view.peek_motion.motion().phase()),
        PeekPhase::Gesture
    );
    let mut visual = gpui::VisualTestContext::from_window(browser.handle.into(), cx);
    assert!(!pinch_at(
        &mut visual,
        card.center(),
        TouchPhase::Moved,
        -0.1
    ));
    assert!(!pinch_at(
        &mut visual,
        card.center(),
        TouchPhase::Ended,
        0.0
    ));
    assert_eq!(
        browser.view(cx, |view| view.peek_motion.motion().phase()),
        PeekPhase::Settling
    );
}

#[gpui::test]
fn a_pinch_that_ends_off_the_shrunken_card_still_settles_the_peek(cx: &mut TestAppContext) {
    use crate::content::peek_motion::PeekPhase;
    use gpui::TouchPhase;

    let browser = Browser::open(cx);
    browser.act(
        cx,
        Action::OpenPeek {
            window: browser.window.clone(),
            url: "https://pinch-off.example".into(),
            source: None,
        },
    );
    browser.open_peek_fully(cx);
    let card = browser.bounds(cx, "peek-card").expect("a card");
    let corner = card.origin + gpui::point(crate::scale::px(3.), crate::scale::px(3.));
    let mut visual = gpui::VisualTestContext::from_window(browser.handle.into(), cx);
    assert!(!pinch_at(
        &mut visual,
        card.center(),
        TouchPhase::Started,
        0.0
    ));
    assert!(!pinch_at(
        &mut visual,
        card.center(),
        TouchPhase::Moved,
        -0.2
    ));
    browser.redraw(cx);
    let (rest, shown) = browser.view(cx, |view| {
        let geometry = *view.peek_motion.motion().geometry().expect("a stage");
        let frame = view.peek_motion.frame().expect("a frame");
        (geometry.card, frame.shown_card(&geometry))
    });
    let corner_on_stage = [rest.x + 3.0, rest.y + 3.0];
    assert!(
        shown.w < rest.w && !shown.contains(corner_on_stage[0], corner_on_stage[1]),
        "the pinched card no longer covers its old corner: {rest:?} -> {shown:?}"
    );
    let mut visual = gpui::VisualTestContext::from_window(browser.handle.into(), cx);
    assert!(
        !pinch_at(&mut visual, corner, TouchPhase::Ended, 0.0),
        "the end of a pinch the Peek holds is the Peek's wherever the pointer is"
    );
    assert_eq!(
        browser.view(cx, |view| view.peek_motion.motion().phase()),
        PeekPhase::Settling,
        "a pinch let go between the thresholds springs back open"
    );
    browser.open_peek_fully(cx);
    assert_eq!(
        browser.view(cx, |view| view.peek_motion.motion().phase()),
        PeekPhase::Open
    );
}

#[gpui::test]
fn a_pinch_in_little_ardia_is_consumed_and_a_spread_opens_it_in_the_main_window(
    cx: &mut TestAppContext,
) {
    use std::sync::Arc;

    use ardia_state::windows::WindowKind;
    use gpui::TouchPhase;

    use crate::little_ardia::LittleArdiaWindowView;
    use crate::{OpenWindowTarget, UiHost, open_little_ardia_window};

    let host = crate::mock::MockUiHost::fresh();
    let little = host
        .open_window(WindowKind::LittleArdia, Some("https://news.example/pinch"))
        .expect("a little window");
    let shared: Arc<dyn UiHost> = host.clone();
    let handle = cx
        .update(|cx| {
            open_little_ardia_window(
                shared,
                OpenWindowTarget {
                    window_id: little.clone(),
                    ..OpenWindowTarget::default()
                },
                cx,
            )
        })
        .expect("little ardia opens")
        .downcast::<LittleArdiaWindowView>()
        .expect("a little ardia window");
    cx.run_until_parked();
    let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
    visual.run_until_parked();
    let card = visual
        .debug_bounds("little-ardia-card")
        .expect("a page card");
    assert!(!pinch_at(
        &mut visual,
        card.center(),
        TouchPhase::Started,
        0.0
    ));
    assert!(!pinch_at(
        &mut visual,
        card.center(),
        TouchPhase::Moved,
        0.2
    ));
    assert!(!pinch_at(
        &mut visual,
        card.center(),
        TouchPhase::Moved,
        0.15
    ));
    assert!(!pinch_at(
        &mut visual,
        card.center(),
        TouchPhase::Ended,
        0.0
    ));
    assert!(
        host.calls()
            .contains(&crate::mock::HostCall::LittleToMain(little))
    );
}

fn split_selector(prefix: &str, tab: &ardia_state::TabId) -> &'static str {
    Box::leak(format!("{prefix}:{}", tab.as_str()).into_boxed_str())
}

fn split_with_empty_pane(browser: &Browser, cx: &mut TestAppContext) -> ardia_state::TabId {
    browser.act(
        cx,
        Action::OpenSplitPane {
            window: browser.window.clone(),
            side: ardia_state::splits::SplitSide::Right,
            url: None,
        },
    );
    browser.redraw(cx);
    browser.active()
}

#[gpui::test]
fn escape_closes_an_empty_pane_picked_again_from_the_split_row(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let first = browser.active();
    let empty = split_with_empty_pane(&browser, cx);
    browser.settle_rows(cx);
    browser.click(cx, split_selector("split-pane", &first));
    assert_eq!(browser.active(), first);
    browser.click(cx, split_selector("split-pane", &empty));
    assert_eq!(browser.active(), empty);
    browser.keys(cx, "escape");
    let state = browser.state();
    assert!(state.tab(empty.as_str()).is_none());
    assert!(state.split_of(first.as_str()).is_none());
    assert_eq!(browser.active(), first);
}

#[gpui::test]
fn escape_closes_an_empty_pane_activated_by_the_store(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let first = browser.active();
    let empty = split_with_empty_pane(&browser, cx);
    browser.act(cx, Action::ActivateTab { tab: first.clone() });
    browser.act(cx, Action::ActivateTab { tab: empty.clone() });
    browser.redraw(cx);
    browser.keys(cx, "escape");
    assert!(browser.state().tab(empty.as_str()).is_none());
    assert_eq!(browser.active(), first);
}

#[gpui::test]
fn escape_clears_typed_text_before_it_closes_the_pane(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let empty = split_with_empty_pane(&browser, cx);
    browser.typed(cx, "abc");
    browser.keys(cx, "escape");
    assert!(browser.state().tab(empty.as_str()).is_some());
    cx.executor()
        .advance_clock(crate::primitives::field_keys::HELD_ESCAPE_GAP);
    browser.keys(cx, "escape");
    assert!(browser.state().tab(empty.as_str()).is_none());
}

#[gpui::test]
fn every_pane_in_the_split_row_has_its_own_close_on_hover(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let first = browser.active();
    let empty = split_with_empty_pane(&browser, cx);
    browser.settle_rows(cx);
    let pane = browser
        .bounds(cx, split_selector("split-pane", &first))
        .expect("the first pane");
    let mut visual = gpui::VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_move(pane.center(), None, gpui::Modifiers::none());
    visual.run_until_parked();
    browser.redraw(cx);
    assert!(
        browser
            .bounds(cx, split_selector("split-pane-close", &first))
            .is_some()
    );
    assert!(
        browser
            .bounds(cx, split_selector("split-pane-close", &empty))
            .is_none()
    );
    browser.click(cx, split_selector("split-pane-close", &first));
    let state = browser.state();
    assert!(state.tab(first.as_str()).is_none());
    assert!(state.tab(empty.as_str()).is_some());
}

#[gpui::test]
fn option_clicking_a_pane_close_pulls_it_out_of_the_split(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let first = browser.active();
    let empty = split_with_empty_pane(&browser, cx);
    let other = browser.new_tab(cx, "https://other.example/");
    browser.act(
        cx,
        Action::ReplaceSplitPane {
            pane: empty,
            tab: other.clone(),
        },
    );
    browser.settle_rows(cx);
    let pane = browser
        .bounds(cx, split_selector("split-pane", &other))
        .expect("the other pane");
    let mut visual = gpui::VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_move(pane.center(), None, gpui::Modifiers::none());
    visual.run_until_parked();
    browser.redraw(cx);
    let close = browser
        .bounds(cx, split_selector("split-pane-close", &other))
        .expect("the close button");
    let mut visual = gpui::VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_click(close.center(), gpui::Modifiers::alt());
    visual.run_until_parked();
    let state = browser.state();
    assert!(state.tab(other.as_str()).is_some());
    assert!(state.split_of(first.as_str()).is_none());
}

#[gpui::test]
#[cfg(target_os = "macos")]
fn the_mac_split_shortcuts_open_splits_through_the_keymap(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let first = browser.active();
    browser.keys(cx, "cmd-\\");
    assert!(browser.state().split_of(first.as_str()).is_none());
    browser.keys(cx, "ctrl-shift-=");
    let state = browser.state();
    let split = state.split_of(first.as_str()).expect("a split");
    assert_eq!(split.pane_count(), 2);
    assert_eq!(split.orientation, Orientation::Horizontal);
    browser.keys(cx, "ctrl-shift--");
    let state = browser.state();
    let split = state.split_of(first.as_str()).expect("a split");
    assert_eq!(split.pane_count(), 3);
    assert!(
        split.slots.iter().any(|slot| slot.is_stack())
            || split.orientation == Orientation::Vertical
    );
}

#[gpui::test]
#[cfg(target_os = "macos")]
fn the_mac_split_shortcut_opens_a_split_from_an_empty_tab(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    browser.keys(cx, "cmd-t");
    let empty = browser.active();
    browser.keys(cx, "ctrl-shift-=");
    assert!(browser.state().split_of(empty.as_str()).is_some());
}

fn flat_items(
    entries: &[crate::popovers::context_menu::MenuEntry],
) -> Vec<crate::popovers::context_menu::MenuItem> {
    use crate::popovers::context_menu::MenuEntry;
    entries
        .iter()
        .flat_map(|entry| match entry {
            MenuEntry::Item(item) => vec![item.clone()],
            MenuEntry::Submenu(sub) => flat_items(&sub.children),
            _ => Vec::new(),
        })
        .collect()
}

fn open_pane(browser: &Browser, cx: &mut TestAppContext, url: &str) {
    browser
        .handle
        .update(cx, |view, window, cx| {
            view.handle(
                crate::msg::Msg::Store(Action::OpenSplitPane {
                    window: view.window_id.clone(),
                    side: ardia_state::splits::SplitSide::Right,
                    url: Some(url.into()),
                }),
                window,
                cx,
            )
        })
        .expect("open a pane");
    cx.run_until_parked();
}

#[gpui::test]
fn a_full_split_says_it_can_show_three_tabs(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    open_pane(&browser, cx, "https://b.example");
    open_pane(&browser, cx, "https://c.example");
    let state = browser.state();
    let split = state.split_of(browser.active().as_str()).expect("a split");
    assert_eq!(split.pane_count(), 3);
    open_pane(&browser, cx, "https://d.example");
    let state = browser.state();
    let split = state.split_of(browser.active().as_str()).expect("a split");
    assert_eq!(split.pane_count(), 3);
    let toasts = &state
        .window(browser.window.as_str())
        .expect("window")
        .chrome
        .toasts;
    assert_eq!(toasts.len(), 1);
    assert_eq!(
        toasts[0].message,
        "Cannot Add New Pane\nSplit View can show up to 3 tabs at once."
    );
}

#[gpui::test]
fn the_toolbar_flip_reverses_the_panes(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let first = browser.active();
    open_pane(&browser, cx, "https://b.example");
    let state = browser.state();
    let before = state.split_of(first.as_str()).expect("a split").tab_ids();
    let orientation = state.split_of(first.as_str()).expect("a split").orientation;
    let entries = crate::content::toolbar_menus::split_menu(&state, &browser.window, &first);
    let flip = flat_items(&entries)
        .into_iter()
        .find(|item| item.key.as_ref() == "flip")
        .expect("a flip item");
    assert_eq!(flip.title.as_ref(), "Flip Split View");
    for msg in flip.msgs {
        browser
            .handle
            .update(cx, |view, window, cx| view.handle(msg, window, cx))
            .expect("flip");
    }
    cx.run_until_parked();
    let state = browser.state();
    let after = state.split_of(first.as_str()).expect("a split");
    let mut reversed = before;
    reversed.reverse();
    assert_eq!(after.tab_ids(), reversed);
    assert_eq!(after.orientation, orientation);
}

#[gpui::test]
fn a_fresh_escape_right_after_another_still_acts_and_a_held_one_does_not(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let empty = split_with_empty_pane(&browser, cx);
    browser.typed(cx, "abc");
    browser.keys(cx, "escape");
    assert!(browser.state().tab(empty.as_str()).is_some());
    let mut visual = gpui::VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_event(gpui::KeyDownEvent {
        keystroke: gpui::Keystroke::parse("escape").expect("escape"),
        is_held: true,
        prefer_character_input: false,
    });
    visual.run_until_parked();
    assert!(
        browser.state().tab(empty.as_str()).is_some(),
        "a held escape that cleared the text doesn't also close the pane"
    );
    browser.keys(cx, "escape");
    assert!(
        browser.state().tab(empty.as_str()).is_none(),
        "a new press closes the pane without waiting out a timer"
    );
}

#[gpui::test]
fn a_lower_empty_pane_counts_rows_below_its_own_toolbar(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    browser.act(
        cx,
        Action::OpenSplitPane {
            window: browser.window.clone(),
            side: ardia_state::splits::SplitSide::Bottom,
            url: None,
        },
    );
    browser.redraw(cx);
    let empty = browser.active();
    let (fits, pane, bar) = browser.view(cx, |view| {
        let layout = view.layout.expect("a layout");
        let page = layout.page();
        let pane = view.active_pane(page, &empty);
        let bar = ardia_theme::layout::toolbar::row(view.state.settings.compact_toolbar).height;
        assert!(
            pane.y > page.y && layout.toolbar > 0.0,
            "the pane sits below"
        );
        (view.split_empty_fits(&empty), pane, bar)
    });
    assert_eq!(
        fits,
        crate::content::split_empty::rows_that_fit(pane.h - bar),
        "the pane's toolbar takes its room first"
    );
    if bar >= crate::content::split_empty::SPLIT_ROW_HEIGHT && fits > 0 {
        assert!(fits < crate::content::split_empty::rows_that_fit(pane.h));
    }
}

#[gpui::test]
fn both_split_shortcuts_say_when_the_split_is_full(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    open_pane(&browser, cx, "https://b.example");
    open_pane(&browser, cx, "https://c.example");
    for command in ["openSplitPane", "openSplitPaneBelow"] {
        browser
            .handle
            .update(cx, |view, window, cx| view.run_command(command, window, cx))
            .expect("open");
        cx.run_until_parked();
    }
    let state = browser.state();
    let split = state.split_of(browser.active().as_str()).expect("a split");
    assert_eq!(split.pane_count(), 3);
    let toasts = &state
        .window(browser.window.as_str())
        .expect("window")
        .chrome
        .toasts;
    assert!(!toasts.is_empty(), "the full split shows its toast");
    assert!(
        toasts
            .iter()
            .all(|toast| toast.message.starts_with("Cannot Add New Pane"))
    );
}

#[gpui::test]
fn close_tab_from_the_menu_closes_the_peek_and_keeps_the_tab_under_it(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let under = browser.new_tab(cx, "https://under-the-peek.example/");
    browser.act(cx, Action::ActivateTab { tab: under.clone() });
    browser.act(
        cx,
        Action::OpenPeek {
            window: browser.window.clone(),
            url: "https://peeked.example/".into(),
            source: None,
        },
    );
    browser.open_peek_fully(cx);
    let before = browser.tab_count();
    browser.act(
        cx,
        Action::SetPopover {
            window: browser.window.clone(),
            popover: Some(ardia_state::windows::Popover::Custom(
                "command:closeTab".into(),
            )),
        },
    );
    browser.settle_peek(cx);
    let state = browser.state();
    assert!(state.shown_peek(browser.window.as_str()).is_none());
    assert!(
        state.tab(under.as_str()).is_some(),
        "Close Peek leaves the tab under the Peek open"
    );
    assert_eq!(
        state
            .active_tab(browser.window.as_str())
            .map(|t| t.id.clone()),
        Some(under)
    );
    assert_eq!(browser.tab_count(), before, "the sidebar keeps every tab");
}

#[gpui::test]
fn cmd_w_with_a_peek_open_closes_only_the_peek(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let under = browser.new_tab(cx, "https://under-cmd-w.example/");
    browser.act(cx, Action::ActivateTab { tab: under.clone() });
    browser.act(
        cx,
        Action::OpenPeek {
            window: browser.window.clone(),
            url: "https://peeked-cmd-w.example/".into(),
            source: None,
        },
    );
    browser.open_peek_fully(cx);
    let before = browser.tab_count();
    browser.keys(cx, "cmd-w");
    browser.settle_peek(cx);
    let state = browser.state();
    assert!(state.shown_peek(browser.window.as_str()).is_none());
    assert!(
        state.tab(under.as_str()).is_some(),
        "⌘W closes the Peek, not the tab under it"
    );
    assert_eq!(browser.tab_count(), before);
}

#[gpui::test]
fn escape_closes_peeks_find_bar_before_closing_peek(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    browser.act(
        cx,
        Action::OpenPeek {
            window: browser.window.clone(),
            url: "https://peek-find-esc.example/".into(),
            source: None,
        },
    );
    browser.open_peek_fully(cx);
    let peek_tab = browser
        .state()
        .shown_peek(browser.window.as_str())
        .expect("peek open")
        .tab_id
        .clone();
    browser.act(
        cx,
        Action::SetFind {
            tab: peek_tab.clone(),
            find: ardia_state::tabs::FindState {
                open: true,
                query: "hello".into(),
                ..ardia_state::tabs::FindState::default()
            },
        },
    );
    browser.keys(cx, "escape");
    browser.settle_peek(cx);
    let after_first = browser.state();
    assert!(
        !after_first.tab(peek_tab.as_str()).unwrap().live.find.open,
        "first Escape closes Peek's find bar"
    );
    assert!(
        after_first.shown_peek(browser.window.as_str()).is_some(),
        "Peek stays open when its find bar closes"
    );
    browser.keys(cx, "escape");
    browser.settle_peek(cx);
    assert!(
        browser
            .state()
            .shown_peek(browser.window.as_str())
            .is_none(),
        "second Escape closes Peek"
    );
}

#[gpui::test]
fn closing_peek_find_over_new_tab_does_not_focus_the_source_hero(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    browser.keys(cx, "cmd-t");
    assert!(
        browser.view(cx, |view| view.panel.is_hero()),
        "new tab opens the hero search box"
    );
    browser.act(
        cx,
        Action::OpenPeek {
            window: browser.window.clone(),
            url: "https://peek-over-ntp.example/".into(),
            source: None,
        },
    );
    browser.open_peek_fully(cx);
    let peek_tab = browser
        .state()
        .shown_peek(browser.window.as_str())
        .expect("peek open")
        .tab_id
        .clone();
    browser.act(
        cx,
        Action::SetFind {
            tab: peek_tab.clone(),
            find: ardia_state::tabs::FindState {
                open: true,
                query: "needle".into(),
                ..ardia_state::tabs::FindState::default()
            },
        },
    );
    browser
        .handle
        .update(cx, |view, window, cx| {
            window.focus(&view.focus, cx);
        })
        .expect("focus window");
    cx.run_until_parked();

    browser.keys(cx, "escape");
    browser.settle_peek(cx);

    let after = browser.state();
    assert!(
        !after.tab(peek_tab.as_str()).unwrap().live.find.open,
        "Escape closes Peek's find bar"
    );
    assert!(
        after.shown_peek(browser.window.as_str()).is_some(),
        "Peek remains open after closing its find bar"
    );
    let hero_focused = browser
        .handle
        .update(cx, |view, window, cx| {
            view.panel.input.read(cx).is_focused(window)
        })
        .expect("read hero focus");
    assert!(
        !hero_focused,
        "closing Peek's find bar must not move focus to the source new-tab hero behind Peek"
    );

    browser.keys(cx, "escape");
    browser.settle_peek(cx);
    assert!(
        browser
            .state()
            .shown_peek(browser.window.as_str())
            .is_none(),
        "second Escape closes Peek even over a new-tab hero"
    );
}

#[gpui::test]
fn peek_zoom_bubble_resets_the_zoomed_peek(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let under = browser.new_tab(cx, "https://under-zoom.example/");
    browser.act(
        cx,
        Action::SetZoom {
            tab: under.clone(),
            zoom: 1.25,
        },
    );
    browser.act(
        cx,
        Action::OpenPeek {
            window: browser.window.clone(),
            url: "https://peeked-zoom.example/".into(),
            source: None,
        },
    );
    browser.open_peek_fully(cx);
    let peek = browser
        .state()
        .shown_peek(browser.window.as_str())
        .expect("a peek")
        .tab_id
        .clone();
    browser.act(
        cx,
        Action::SetPopover {
            window: browser.window.clone(),
            popover: Some(ardia_state::windows::Popover::Custom(
                "command:zoomIn".into(),
            )),
        },
    );
    let zoom = |tab: &ardia_state::TabId| browser.state().tab(tab.as_str()).expect("a tab").zoom;
    assert!(zoom(&peek) > 1.0);
    assert_eq!(zoom(&under), 1.25);
    assert!(super::a11y_scenes_browser::press(
        cx,
        browser.handle.into(),
        gpui::accesskit::Role::Button,
        "Reset",
    ));
    assert_eq!(zoom(&peek), 1.0);
    assert_eq!(zoom(&under), 1.25);
}

#[gpui::test]
fn page_commands_with_a_peek_open_act_on_the_peek(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let under = browser.new_tab(cx, "https://under-page-commands.example/");
    let other = browser.new_tab(cx, "https://selected-too.example/");
    browser.act(cx, Action::ActivateTab { tab: under.clone() });
    browser.act(
        cx,
        Action::OpenPeek {
            window: browser.window.clone(),
            url: "https://peeked-page-commands.example/".into(),
            source: None,
        },
    );
    browser.open_peek_fully(cx);
    let peek = browser
        .state()
        .shown_peek(browser.window.as_str())
        .expect("a peek")
        .tab_id
        .clone();
    let run = |command: &str, cx: &mut TestAppContext| {
        browser.act(
            cx,
            Action::SetPopover {
                window: browser.window.clone(),
                popover: Some(ardia_state::windows::Popover::Custom(format!(
                    "command:{command}"
                ))),
            },
        );
        cx.run_until_parked();
    };

    run("toggleMute", cx);
    let state = browser.state();
    assert!(
        state.tab(peek.as_str()).expect("the peek").muted,
        "Mute mutes the Peek"
    );
    assert!(
        !state.tab(under.as_str()).expect("the tab under").muted,
        "the tab under the Peek keeps its sound"
    );

    run("toggleMute:site", cx);
    assert_eq!(
        browser.state().settings.muted_sites,
        ["peeked-page-commands.example"]
    );

    browser.act(
        cx,
        Action::SelectTabs {
            window: browser.window.clone(),
            tabs: vec![under, other],
        },
    );
    run("copyUrl", cx);
    assert_eq!(
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .as_deref(),
        Some("https://peeked-page-commands.example/"),
        "Copy URL copies the Peek's address, even with tabs selected under it"
    );
}

#[gpui::test]
fn find_with_a_peek_open_searches_the_peek(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let source = browser.active();
    browser.act(
        cx,
        Action::OpenPeek {
            window: browser.window.clone(),
            url: "https://peek.example/page".into(),
            source: Some(source.clone()),
        },
    );
    browser.open_peek_fully(cx);
    let peeked = browser
        .state()
        .shown_peek(browser.window.as_str())
        .expect("a peek")
        .tab_id
        .clone();
    browser.keys(cx, "cmd-f");
    browser.typed(cx, "nee");
    browser.typed(cx, "dle");
    let find_of = |tab: &ardia_state::TabId| {
        browser
            .state()
            .tab(tab.as_str())
            .expect("a tab")
            .live
            .find
            .clone()
    };
    assert!(find_of(&peeked).open);
    assert_eq!(find_of(&peeked).query, "needle");
    assert!(!find_of(&source).open);
    let bar = browser.bounds(cx, "find-bar").expect("a find bar");
    let page = browser.bounds(cx, "peek-page").expect("the peek page");
    assert!(page.contains(&bar.origin));
    gpui::VisualTestContext::from_window(browser.handle.into(), cx)
        .simulate_resize(gpui::size(gpui::px(500.0), gpui::px(600.0)));
    browser.redraw(cx);
    let bar = browser.bounds(cx, "find-bar").expect("a find bar");
    let page = browser.bounds(cx, "peek-page").expect("the peek page");
    assert!(
        bar.left() >= page.left() && bar.right() <= page.right(),
        "a narrow Peek keeps its whole find bar: bar {bar:?}, page {page:?}"
    );
    browser.keys(cx, "escape");
    assert!(!find_of(&peeked).open);
    assert!(
        browser
            .state()
            .shown_peek(browser.window.as_str())
            .is_some()
    );
}
