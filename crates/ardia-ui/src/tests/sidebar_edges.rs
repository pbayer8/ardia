use std::time::Duration;

use ardia_state::model::TabPin;
use ardia_state::{Action, GroupId, TabId};
use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px};

use super::support::Browser;

fn group(browser: &Browser, cx: &mut TestAppContext, tabs: &[&TabId], name: &str) -> GroupId {
    browser.act(
        cx,
        Action::CreateGroup {
            tabs: tabs.iter().map(|t| (*t).clone()).collect(),
            name: name.into(),
        },
    );
    browser.redraw(cx);
    browser
        .state()
        .group_of(tabs[0].as_str())
        .map(|g| g.id.clone())
        .expect("a group")
}

const FRAME: Duration = Duration::from_millis(16);

struct SteppedClock;

impl SteppedClock {
    fn start() -> Self {
        crate::sidebar::motion_clock::step_by_hand();
        SteppedClock
    }
}

impl Drop for SteppedClock {
    fn drop(&mut self) {
        crate::sidebar::motion_clock::run_freely();
    }
}

fn tick(cx: &mut TestAppContext, by: Duration) {
    assert!(
        crate::sidebar::motion_clock::stepped(),
        "start a SteppedClock so time moves only when the test moves it"
    );
    crate::sidebar::motion_clock::advance(by);
    cx.executor().advance_clock(by);
}

fn next_frames(browser: &Browser, cx: &mut TestAppContext, for_ms: u64) -> usize {
    let mut delivered = 0;
    for _ in 0..for_ms.div_ceil(FRAME.as_millis() as u64) {
        tick(cx, FRAME);
        delivered += browser
            .handle
            .update(cx, |_, window, cx| window.simulate_next_frame(cx))
            .expect("open");
        VisualTestContext::from_window(browser.handle.into(), cx).run_until_parked();
    }
    delivered
}

fn chevron_drawn(group: &GroupId) -> Option<f32> {
    crate::sidebar::group_list::CHEVRON_DRAWN.with(|drawn| drawn.borrow().get(group).copied())
}

fn icon_group_beside_the_active_tab(cx: &mut TestAppContext) -> (Browser, GroupId) {
    let browser = Browser::open(cx);
    let g1 = browser.new_tab(cx, "https://g1.test/");
    let g2 = browser.new_tab(cx, "https://g2.test/");
    let g = group(&browser, cx, &[&g1, &g2], "G");
    browser.act(
        cx,
        Action::UpdateGroup {
            group: g.clone(),
            patch: ardia_state::actions::GroupPatch {
                icon: Some(Some("🚀".into())),
                ..Default::default()
            },
        },
    );
    browser.new_tab(cx, "https://outside.test/");
    browser.redraw(cx);
    browser.settle_rows(cx);
    (browser, g)
}

fn rest_on_the_header(browser: &Browser, cx: &mut TestAppContext) -> gpui::Point<gpui::Pixels> {
    let header = browser.bounds(cx, "group-header").expect("the header");
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_move(header.center(), None, Modifiers::none());
    visual.run_until_parked();
    std::thread::sleep(
        crate::window::browser_window::PAGE_FOCUS_RESTORE_WINDOW + Duration::from_millis(50),
    );
    next_frames(browser, cx, 200);
    header.center()
}

#[gpui::test]
fn a_clicked_group_turns_its_chevron_all_the_way_on_plain_frames(cx: &mut TestAppContext) {
    let _clock = SteppedClock::start();
    let (browser, g) = icon_group_beside_the_active_tab(cx);
    let at = rest_on_the_header(&browser, cx);
    assert_eq!(chevron_drawn(&g), Some(1.0), "the open group's chevron");
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    visual.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    visual.run_until_parked();
    assert!(browser.state().groups[&g].collapsed, "the click folds it");
    assert!(
        next_frames(&browser, cx, 400) > 0,
        "the fold asks for frames"
    );
    assert_eq!(chevron_drawn(&g), Some(0.0));
}

#[gpui::test]
fn a_group_that_keeps_its_active_tab_turns_its_chevron_all_the_way_on_plain_frames(
    cx: &mut TestAppContext,
) {
    let _clock = SteppedClock::start();
    let browser = Browser::open(cx);
    let g1 = browser.new_tab(cx, "https://g1.test/");
    let g = group(&browser, cx, &[&g1], "G");
    browser.act(
        cx,
        Action::UpdateGroup {
            group: g.clone(),
            patch: ardia_state::actions::GroupPatch {
                icon: Some(Some("🚀".into())),
                ..Default::default()
            },
        },
    );
    browser.act(cx, Action::ActivateTab { tab: g1.clone() });
    browser.redraw(cx);
    browser.settle_rows(cx);
    rest_on_the_header(&browser, cx);
    assert_eq!(chevron_drawn(&g), Some(1.0), "the open group's chevron");
    crate::UiHost::dispatch(
        &*browser.host,
        Action::UpdateGroup {
            group: g.clone(),
            patch: ardia_state::actions::GroupPatch {
                collapsed: Some(true),
                ..Default::default()
            },
        },
    );
    VisualTestContext::from_window(browser.handle.into(), cx).run_until_parked();
    assert!(browser.state().groups[&g].collapsed);
    next_frames(&browser, cx, 400);
    assert_eq!(chevron_drawn(&g), Some(0.0));
}

fn selector(prefix: &str, id: &str) -> &'static str {
    Box::leak(format!("{prefix}:{id}").into_boxed_str())
}

fn pin_of(browser: &Browser, tab: &TabId) -> Option<TabPin> {
    browser
        .state()
        .tab(tab.as_str())
        .and_then(|t| t.pin.clone())
}

fn order(browser: &Browser) -> Vec<TabId> {
    browser
        .state()
        .window(browser.window.as_str())
        .map(|w| w.tab_ids.clone())
        .unwrap_or_default()
}

fn set_pin(browser: &Browser, cx: &mut TestAppContext, tab: &TabId, pin: TabPin) {
    browser.act(
        cx,
        Action::SetPin {
            tab: tab.clone(),
            pin: Some(pin),
        },
    );
}

fn split(browser: &Browser, cx: &mut TestAppContext, tabs: &[&TabId]) -> String {
    browser.act(
        cx,
        Action::SplitTabs {
            tabs: tabs.iter().map(|t| (*t).clone()).collect(),
            orientation: ardia_state::model::Orientation::Horizontal,
        },
    );
    browser.redraw(cx);
    browser.settle_rows(cx);
    browser
        .state()
        .split_of(tabs[0].as_str())
        .expect("a split")
        .id
        .to_string()
}

#[gpui::test]
fn a_split_row_let_go_over_top_apps_moves_nothing(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    browser.act(
        cx,
        Action::UpdateSettings {
            patch: ardia_state::settings::SettingsPatch::new().set("addressBar", "sidebar"),
            from_sync: false,
        },
    );
    let tile = browser.new_tab(cx, "https://tile.test/");
    set_pin(&browser, cx, &tile, TabPin::TILE);
    let row = browser.new_tab(cx, "https://row.test/");
    set_pin(&browser, cx, &row, TabPin::Row);
    let a = browser.new_tab(cx, "https://a.test/");
    let b = browser.new_tab(cx, "https://b.test/");
    let id = split(&browser, cx, &[&a, &b]);
    let before = order(&browser);
    let from = browser
        .bounds(cx, selector("split-row", &id))
        .expect("the split row");
    let over = browser
        .bounds(cx, selector("tile", tile.as_str()))
        .expect("the tile");
    let at = point(over.right() - px(3.), over.center().y);
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_down(from.center(), MouseButton::Left, Modifiers::none());
    visual.simulate_mouse_move(
        from.center() + point(px(0.), px(-12.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    visual.run_until_parked();
    for _ in 0..3 {
        visual.simulate_mouse_move(at, MouseButton::Left, Modifiers::none());
        visual.run_until_parked();
    }
    let aimed = crate::sidebar::drag::with_drag(browser.window.as_str(), |s| {
        (s.spot.clone(), s.gap.clone())
    });
    assert_eq!(aimed, (None, None), "a split row has no spot over Top Apps");
    visual.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    visual.run_until_parked();
    assert_eq!(pin_of(&browser, &a), None);
    assert_eq!(pin_of(&browser, &b), None);
    assert_eq!(order(&browser), before);
    assert!(browser.state().split_of(a.as_str()).is_some());
}

fn rest_on(visual: &mut VisualTestContext, at: gpui::Point<gpui::Pixels>) {
    for _ in 0..2 {
        visual.simulate_mouse_move(at, MouseButton::Left, Modifiers::none());
        visual.run_until_parked();
    }
    let hold = Duration::from_millis(crate::sidebar::drag::SPLIT_HOLD_MS + 40);
    assert!(
        crate::sidebar::motion_clock::stepped(),
        "start a SteppedClock so time moves only when the test moves it"
    );
    crate::sidebar::motion_clock::advance(hold);
    visual.executor().advance_clock(hold);
    visual.simulate_mouse_move(
        at + point(px(1.), px(0.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    visual.run_until_parked();
}

fn toasts(browser: &Browser) -> usize {
    browser
        .state()
        .window(browser.window.as_str())
        .map_or(0, |w| w.chrome.toasts.len())
}

#[gpui::test]
fn the_lone_pinned_pane_of_a_full_split_offers_no_room(cx: &mut TestAppContext) {
    let _clock = SteppedClock::start();
    let browser = Browser::open(cx);
    browser.hold_makes(cx, "split");
    let a = browser.new_tab(cx, "https://a.test/");
    let b = browser.new_tab(cx, "https://b.test/");
    let c = browser.new_tab(cx, "https://c.test/");
    let d = browser.new_tab(cx, "https://d.test/");
    split(&browser, cx, &[&a, &b, &c]);
    set_pin(&browser, cx, &c, TabPin::Row);
    browser.redraw(cx);
    browser.settle_rows(cx);
    let from = browser
        .bounds(cx, selector("tab-row", d.as_str()))
        .expect("row d");
    let onto = browser
        .bounds(cx, selector("tab-row", c.as_str()))
        .expect("the lone pinned pane");
    let toasts_before = toasts(&browser);
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_down(from.center(), MouseButton::Left, Modifiers::none());
    visual.simulate_mouse_move(
        from.center() + point(px(0.), px(12.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    visual.run_until_parked();
    let target = point(onto.origin.x + onto.size.width * 0.25, onto.center().y);
    rest_on(&mut visual, target);
    let window = browser.window.as_str().to_owned();
    assert!(
        crate::sidebar::drag::with_drag(&window, |s| matches!(
            s.spot,
            Some(crate::sidebar::drag::DropSpot::Split(..))
        )),
        "the hold arms a split drop"
    );
    assert!(
        crate::sidebar::drag::with_drag(&window, |s| s.preview.is_none()),
        "a full split shows no pane preview"
    );
    visual.simulate_mouse_up(
        target + point(px(1.), px(0.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    visual.run_until_parked();
    assert!(browser.state().split_of(d.as_str()).is_none());
    assert_eq!(
        toasts(&browser),
        toasts_before + 1,
        "the 3-pane limit toast"
    );
}

#[gpui::test]
fn a_group_header_scrolled_far_out_of_the_list_lets_its_hover_go(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let g1 = browser.new_tab(cx, "https://g1.test/");
    let g2 = browser.new_tab(cx, "https://g2.test/");
    let g = group(&browser, cx, &[&g1, &g2], "G");
    browser.act(
        cx,
        Action::MoveTabs {
            tabs: vec![g1.clone(), g2.clone()],
            window: browser.window.clone(),
            before: order(&browser).first().cloned(),
        },
    );
    for i in 0..200 {
        browser.new_tab(cx, &format!("https://t{i}.test/"));
    }
    let outside = order(&browser)
        .into_iter()
        .find(|t| *t != g1 && *t != g2)
        .expect("a tab outside the group");
    browser.act(cx, Action::ActivateTab { tab: outside });
    browser.redraw(cx);
    browser.settle_rows(cx);
    let header = browser.bounds(cx, "group-header").expect("the header");
    let key = crate::sidebar::group_list::header_hover_key(g.as_str());
    let hovered = |visual: &mut VisualTestContext| {
        visual.update(|window, cx| {
            crate::sidebar::group_list::motion::group_ui(window, cx).innermost(&key)
        })
    };
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_move(header.center(), None, Modifiers::none());
    visual.run_until_parked();
    assert!(hovered(&mut visual), "the header takes the hover");
    for _ in 0..4 {
        visual.simulate_event(gpui::ScrollEvent {
            position: header.center(),
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-1500.))),
            ..Default::default()
        });
        visual.run_until_parked();
    }
    assert_eq!(
        browser.bounds(cx, "group-header"),
        None,
        "the header left the rendered rows"
    );
    let away = header.center() + point(px(0.), px(200.));
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    for _ in 0..4 {
        visual.simulate_event(gpui::ScrollEvent {
            position: away,
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(1500.))),
            ..Default::default()
        });
        visual.run_until_parked();
    }
    assert_eq!(
        browser.bounds(cx, "group-header"),
        Some(header),
        "back where it was"
    );
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    assert!(
        !hovered(&mut visual),
        "the header lets the hover go once the pointer is elsewhere"
    );
}

fn work_profile(browser: &Browser, cx: &mut TestAppContext) -> ardia_state::ProfileId {
    browser.act(
        cx,
        Action::CreateProfile {
            name: "Work".into(),
            color: Some(ardia_theme::ProfileColor::Green),
            icon: None,
        },
    );
    let state = browser.state();
    let home = state
        .window(browser.window.as_str())
        .expect("window")
        .profile_id
        .clone();
    state
        .profile_order
        .iter()
        .find(|p| **p != home)
        .cloned()
        .expect("the new profile")
}

fn home_profile(browser: &Browser) -> ardia_state::ProfileId {
    browser
        .state()
        .window(browser.window.as_str())
        .expect("window")
        .profile_id
        .clone()
}

fn switch_to(browser: &Browser, cx: &mut TestAppContext, profile: &ardia_state::ProfileId) {
    browser.act(
        cx,
        Action::SwitchProfile {
            window: browser.window.clone(),
            profile: profile.clone(),
        },
    );
}

fn page_to(browser: &Browser, profile: &ardia_state::ProfileId) {
    let index = browser
        .state()
        .profile_order
        .iter()
        .position(|p| p == profile)
        .expect("listed");
    crate::sidebar::pager::with_pager(browser.window.as_str(), |pager| {
        pager.page_to(profile, index, crate::sidebar::motion_clock::now(), true)
    });
    crate::UiHost::dispatch(
        &*browser.host,
        Action::SwitchProfile {
            window: browser.window.clone(),
            profile: profile.clone(),
        },
    );
}

fn wait_out_paging(browser: &Browser, cx: &mut TestAppContext) {
    let window = browser.window.as_str().to_owned();
    let mut frames_left = Duration::from_secs(3).as_millis() / FRAME.as_millis();
    while crate::sidebar::pager::paging(&window) {
        assert!(frames_left > 0, "the pager never came to rest");
        frames_left -= 1;
        tick(cx, FRAME);
        browser
            .handle
            .update(cx, |_, window, _| window.refresh())
            .expect("open");
        VisualTestContext::from_window(browser.handle.into(), cx).run_until_parked();
    }
    next_frames(browser, cx, 100);
}

#[gpui::test]
fn a_drag_paged_onto_top_apps_under_a_resting_pointer_pins_a_tile_there(cx: &mut TestAppContext) {
    let _clock = SteppedClock::start();
    let browser = Browser::open(cx);
    browser.act(
        cx,
        Action::UpdateSettings {
            patch: ardia_state::settings::SettingsPatch::new().set("addressBar", "sidebar"),
            from_sync: false,
        },
    );
    let home_tile = browser.new_tab(cx, "https://home-tile.test/");
    set_pin(&browser, cx, &home_tile, TabPin::TILE);
    let d = browser.new_tab(cx, "https://d.test/");
    browser.new_tab(cx, "https://e.test/");
    let home = home_profile(&browser);
    let work = work_profile(&browser, cx);
    switch_to(&browser, cx, &work);
    let work_tile = browser.new_tab(cx, "https://work-tile.test/");
    set_pin(&browser, cx, &work_tile, TabPin::TILE);
    browser.new_tab(cx, "https://w-list.test/");
    switch_to(&browser, cx, &home);
    browser.redraw(cx);
    wait_out_paging(&browser, cx);
    let from = browser
        .bounds(cx, selector("tab-row", d.as_str()))
        .expect("row d");
    let tile = browser
        .bounds(cx, selector("tile", home_tile.as_str()))
        .expect("the home tile");
    let resting = point(tile.right() - px(3.), tile.center().y);
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_down(from.center(), MouseButton::Left, Modifiers::none());
    visual.simulate_mouse_move(
        from.center() + point(px(0.), px(12.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    visual.run_until_parked();
    for _ in 0..3 {
        visual.simulate_mouse_move(resting, MouseButton::Left, Modifiers::none());
        visual.run_until_parked();
    }
    assert_eq!(
        crate::sidebar::drag::with_drag(browser.window.as_str(), |s| s.edge),
        None,
        "a pointer resting on a tile near the sidebar's edge aims at the tile, not the edge"
    );
    page_to(&browser, &work);
    wait_out_paging(&browser, cx);
    let window = browser.window.as_str().to_owned();
    let spot = crate::sidebar::drag::with_drag(&window, |s| (s.spot.clone(), s.over_tiles));
    assert!(
        matches!(spot, (Some(crate::sidebar::drag::DropSpot::Tile(_)), true)),
        "the drag aims at the new page's Top Apps under the resting pointer: {spot:?}"
    );
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_up(resting, MouseButton::Left, Modifiers::none());
    visual.run_until_parked();
    let state = browser.state();
    let tab = state.tab(d.as_str()).expect("d");
    assert_eq!(tab.profile_id, work);
    assert!(
        tab.pin.as_ref().is_some_and(TabPin::is_tile),
        "{:?}",
        tab.pin
    );
}

#[gpui::test]
fn a_row_held_over_the_list_at_the_sidebars_edge_pages_to_the_next_profile(
    cx: &mut TestAppContext,
) {
    let _clock = SteppedClock::start();
    let browser = Browser::open(cx);
    let home_tile = browser.new_tab(cx, "https://home-tile.test/");
    set_pin(&browser, cx, &home_tile, TabPin::TILE);
    let d = browser.new_tab(cx, "https://d.test/");
    let e = browser.new_tab(cx, "https://e.test/");
    let home = home_profile(&browser);
    let work = work_profile(&browser, cx);
    switch_to(&browser, cx, &work);
    browser.new_tab(cx, "https://w-list.test/");
    switch_to(&browser, cx, &home);
    browser.redraw(cx);
    wait_out_paging(&browser, cx);
    let from = browser
        .bounds(cx, selector("tab-row", d.as_str()))
        .expect("row d");
    let over = browser
        .bounds(cx, selector("tab-row", e.as_str()))
        .expect("row e");
    let at_edge = point(over.right() - px(3.), over.center().y);
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_down(from.center(), MouseButton::Left, Modifiers::none());
    visual.simulate_mouse_move(
        from.center() + point(px(0.), px(12.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    visual.run_until_parked();
    for _ in 0..3 {
        visual.simulate_mouse_move(at_edge, MouseButton::Left, Modifiers::none());
        visual.run_until_parked();
    }
    assert_eq!(
        crate::sidebar::drag::with_drag(browser.window.as_str(), |s| s.edge),
        Some(crate::sidebar::drag::Edge::Right),
        "a row's own edge sits inside the sidebar's edge band, so the edge arms over it"
    );
    next_frames(&browser, cx, crate::sidebar::drag::EDGE_HOLD_MS + 200);
    assert_eq!(home_profile(&browser), work);
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_up(at_edge, MouseButton::Left, Modifiers::none());
    visual.run_until_parked();
}

#[gpui::test]
fn an_armed_edge_never_pages_away_from_top_apps_a_page_brought_under_the_pointer(
    cx: &mut TestAppContext,
) {
    let _clock = SteppedClock::start();
    let browser = Browser::open(cx);
    browser.act(
        cx,
        Action::UpdateSettings {
            patch: ardia_state::settings::SettingsPatch::new().set("addressBar", "sidebar"),
            from_sync: false,
        },
    );
    let home_tile = browser.new_tab(cx, "https://home-tile.test/");
    set_pin(&browser, cx, &home_tile, TabPin::TILE);
    let d = browser.new_tab(cx, "https://d.test/");
    for i in 0..8 {
        browser.new_tab(cx, &format!("https://home-{i}.test/"));
    }
    let home = home_profile(&browser);
    let work = work_profile(&browser, cx);
    switch_to(&browser, cx, &work);
    let work_tiles: Vec<TabId> = (0..12)
        .map(|i| {
            let tile = browser.new_tab(cx, &format!("https://work-tile-{i}.test/"));
            set_pin(&browser, cx, &tile, TabPin::TILE);
            tile
        })
        .collect();
    browser.new_tab(cx, "https://w-list.test/");
    browser.redraw(cx);
    wait_out_paging(&browser, cx);
    let low_tile = work_tiles
        .iter()
        .filter_map(|t| browser.bounds(cx, selector("tile", t.as_str())))
        .max_by(|a, b| {
            (a.bottom(), a.right())
                .partial_cmp(&(b.bottom(), b.right()))
                .expect("finite")
        })
        .expect("a work tile");
    switch_to(&browser, cx, &home);
    browser.redraw(cx);
    wait_out_paging(&browser, cx);
    let home_grid = browser
        .bounds(cx, selector("tile", home_tile.as_str()))
        .expect("the home tile");
    let resting = point(low_tile.right() - px(3.), low_tile.center().y);
    assert!(
        resting.y > home_grid.bottom() + px(40.),
        "the work tile sits over home's list: {resting:?} below {home_grid:?}"
    );
    let from = browser
        .bounds(cx, selector("tab-row", d.as_str()))
        .expect("row d");
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_down(from.center(), MouseButton::Left, Modifiers::none());
    visual.simulate_mouse_move(
        from.center() + point(px(0.), px(12.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    visual.run_until_parked();
    for _ in 0..3 {
        visual.simulate_mouse_move(resting, MouseButton::Left, Modifiers::none());
        visual.run_until_parked();
    }
    let window = browser.window.as_str().to_owned();
    assert_eq!(
        crate::sidebar::drag::with_drag(&window, |s| (s.edge, s.over_tiles)),
        (Some(crate::sidebar::drag::Edge::Right), false),
        "over home's list the edge arms"
    );
    page_to(&browser, &work);
    wait_out_paging(&browser, cx);
    assert_eq!(
        crate::sidebar::drag::with_drag(&window, |s| (s.edge, s.over_tiles)),
        (None, true),
        "the page brought Top Apps under the pointer, so the edge lets go"
    );
    next_frames(&browser, cx, crate::sidebar::drag::EDGE_HOLD_MS + 200);
    assert_eq!(
        home_profile(&browser),
        work,
        "the held edge never pages away from the tile drop"
    );
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_up(resting, MouseButton::Left, Modifiers::none());
    visual.run_until_parked();
    let state = browser.state();
    let tab = state.tab(d.as_str()).expect("d");
    assert_eq!(tab.profile_id, work);
    assert!(
        tab.pin.as_ref().is_some_and(TabPin::is_tile),
        "{:?}",
        tab.pin
    );
}

#[gpui::test]
fn a_row_dragged_far_past_a_docked_sidebars_window_edge_arms_no_edge(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let d = browser.new_tab(cx, "https://d.test/");
    browser.new_tab(cx, "https://e.test/");
    work_profile(&browser, cx);
    browser.redraw(cx);
    browser.settle_rows(cx);
    let from = browser
        .bounds(cx, selector("tab-row", d.as_str()))
        .expect("row d");
    let sidebar = browser
        .bounds(cx, "sidebar-list")
        .expect("the sidebar list");
    let window = browser.window.as_str().to_owned();
    let edge_at = |visual: &mut VisualTestContext, x: f32| {
        for _ in 0..3 {
            visual.simulate_mouse_move(
                point(px(x), from.center().y),
                MouseButton::Left,
                Modifiers::none(),
            );
            visual.run_until_parked();
        }
        crate::sidebar::drag::with_drag(&window, |s| s.edge)
    };
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_down(from.center(), MouseButton::Left, Modifiers::none());
    visual.simulate_mouse_move(
        from.center() + point(px(0.), px(12.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    visual.run_until_parked();
    assert!(
        f32::from(sidebar.left()) < crate::sidebar::drag::EDGE_REACH,
        "the sidebar is docked to the window's left edge: {sidebar:?}"
    );
    assert_eq!(
        edge_at(&mut visual, -400.),
        None,
        "a pointer over another window never arms the edge"
    );
    assert_eq!(
        edge_at(&mut visual, -10.),
        Some(crate::sidebar::drag::Edge::Left),
        "just past the window's edge still arms"
    );
    assert_eq!(edge_at(&mut visual, -400.), None, "and lets go far outside");
    visual.simulate_mouse_up(from.center(), MouseButton::Left, Modifiers::none());
    visual.run_until_parked();
}

fn profile_order(browser: &Browser, profile: &ardia_state::ProfileId) -> Vec<TabId> {
    let state = browser.state();
    order(browser)
        .into_iter()
        .filter(|t| {
            state
                .tab(t.as_str())
                .is_some_and(|t| &t.profile_id == profile)
        })
        .collect()
}

struct GroupHop {
    browser: Browser,
    members: [TabId; 2],
    work: ardia_state::ProfileId,
    pinned: [TabId; 2],
    listed: [TabId; 3],
}

fn a_home_group_and_a_work_page(cx: &mut TestAppContext) -> GroupHop {
    let browser = Browser::open(cx);
    let a = browser.new_tab(cx, "https://a.test/");
    let b = browser.new_tab(cx, "https://b.test/");
    group(&browser, cx, &[&a, &b], "Trip");
    browser.new_tab(cx, "https://home-list.test/");
    let home = home_profile(&browser);
    let work = work_profile(&browser, cx);
    switch_to(&browser, cx, &work);
    let p1 = browser.new_tab(cx, "https://p1.test/");
    set_pin(&browser, cx, &p1, TabPin::Row);
    let p2 = browser.new_tab(cx, "https://p2.test/");
    set_pin(&browser, cx, &p2, TabPin::Row);
    let w1 = browser.new_tab(cx, "https://w1.test/");
    let w2 = browser.new_tab(cx, "https://w2.test/");
    let w3 = browser.new_tab(cx, "https://w3.test/");
    switch_to(&browser, cx, &home);
    browser.redraw(cx);
    wait_out_paging(&browser, cx);
    GroupHop {
        browser,
        members: [a, b],
        work,
        pinned: [p1, p2],
        listed: [w1, w2, w3],
    }
}

fn drop_the_group_in_work(
    hop: &GroupHop,
    cx: &mut TestAppContext,
    over: &TabId,
) -> Option<crate::sidebar::drag::DropSpot> {
    let browser = &hop.browser;
    let header = browser.bounds(cx, "group-header").expect("the group");
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_down(header.center(), MouseButton::Left, Modifiers::none());
    visual.simulate_mouse_move(
        header.center() + point(px(0.), px(12.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    visual.run_until_parked();
    page_to(browser, &hop.work);
    wait_out_paging(browser, cx);
    let row = browser
        .bounds(cx, selector("tab-row", over.as_str()))
        .expect("the aimed row");
    let at = point(row.center().x, row.top() + px(3.));
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    for _ in 0..3 {
        visual.simulate_mouse_move(at, MouseButton::Left, Modifiers::none());
        visual.run_until_parked();
    }
    let aimed = crate::sidebar::drag::with_drag(browser.window.as_str(), |s| s.spot.clone());
    visual.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    visual.run_until_parked();
    next_frames(browser, cx, 400);
    aimed
}

fn moved_group(hop: &GroupHop) -> std::sync::Arc<ardia_state::groups::TabGroup> {
    let state = hop.browser.state();
    let group = state
        .group_of(hop.members[0].as_str())
        .expect("the members stay grouped");
    assert_eq!(group.profile_id, hop.work, "the group moves to work");
    group.clone()
}

#[gpui::test]
fn a_group_dropped_between_another_profiles_rows_lands_between_them(cx: &mut TestAppContext) {
    let _clock = SteppedClock::start();
    let hop = a_home_group_and_a_work_page(cx);
    let [w1, w2, w3] = hop.listed.clone();
    let aimed = drop_the_group_in_work(&hop, cx, &w3);
    assert!(aimed.is_some(), "the drop aims at a slot");
    let group = moved_group(&hop);
    assert!(!group.pinned, "a list drop keeps the group in the list");
    let order = profile_order(&hop.browser, &hop.work);
    let at = order.iter().position(|t| *t == w1).expect("w1");
    assert_eq!(
        order[at..],
        [w1, w2, hop.members[0].clone(), hop.members[1].clone(), w3],
        "the group lands where the drop aimed ({aimed:?})"
    );
}

#[gpui::test]
fn a_list_group_dropped_among_another_profiles_pinned_rows_pins_there(cx: &mut TestAppContext) {
    let _clock = SteppedClock::start();
    let hop = a_home_group_and_a_work_page(cx);
    let [p1, p2] = hop.pinned.clone();
    let aimed = drop_the_group_in_work(&hop, cx, &p2);
    assert!(aimed.is_some(), "the drop aims at a slot");
    let group = moved_group(&hop);
    assert!(group.pinned, "a drop among pinned rows pins the group");
    let order = profile_order(&hop.browser, &hop.work);
    let at = order.iter().position(|t| *t == p1).expect("p1");
    assert_eq!(
        order[at..at + 4],
        [p1, hop.members[0].clone(), hop.members[1].clone(), p2],
        "the group lands where the drop aimed ({aimed:?})"
    );
}

#[gpui::test]
fn a_tab_dropped_on_another_profiles_folded_group_moves_into_it(cx: &mut TestAppContext) {
    let _clock = SteppedClock::start();
    let browser = Browser::open(cx);
    let d = browser.new_tab(cx, "https://d.test/");
    browser.new_tab(cx, "https://e.test/");
    let home = home_profile(&browser);
    let work = work_profile(&browser, cx);
    switch_to(&browser, cx, &work);
    let w1 = browser.new_tab(cx, "https://w1.test/");
    let w2 = browser.new_tab(cx, "https://w2.test/");
    let g = group(&browser, cx, &[&w1, &w2], "W");
    browser.act(
        cx,
        Action::UpdateGroup {
            group: g.clone(),
            patch: ardia_state::actions::GroupPatch {
                collapsed: Some(true),
                ..Default::default()
            },
        },
    );
    browser.new_tab(cx, "https://w-list.test/");
    switch_to(&browser, cx, &home);
    browser.redraw(cx);
    wait_out_paging(&browser, cx);
    let from = browser
        .bounds(cx, selector("tab-row", d.as_str()))
        .expect("row d");
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_down(from.center(), MouseButton::Left, Modifiers::none());
    visual.simulate_mouse_move(
        from.center() + point(px(0.), px(12.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    visual.run_until_parked();
    page_to(&browser, &work);
    wait_out_paging(&browser, cx);
    let header = browser
        .bounds(cx, "group-header")
        .expect("the folded group");
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    for _ in 0..3 {
        visual.simulate_mouse_move(header.center(), MouseButton::Left, Modifiers::none());
        visual.run_until_parked();
    }
    visual.simulate_mouse_up(header.center(), MouseButton::Left, Modifiers::none());
    visual.run_until_parked();
    let state = browser.state();
    assert_eq!(
        state.tab(d.as_str()).map(|t| t.profile_id.clone()),
        Some(work),
        "the tab moves to the group's profile"
    );
    assert_eq!(state.group_of(d.as_str()).map(|g| g.id.clone()), Some(g));
}

fn bar_urls(browser: &Browser, profile: &ardia_state::ProfileId) -> Vec<String> {
    let state = browser.state();
    let Some(tree) = state.bookmarks_of(profile) else {
        return Vec::new();
    };
    tree.children(tree.bar().as_str())
        .iter()
        .filter_map(|id| match tree.get(id.as_str()) {
            Some(ardia_state::bookmarks::BookmarkNode::Url { url, .. }) => Some(url.clone()),
            _ => None,
        })
        .collect()
}

fn lift_row(visual: &mut VisualTestContext, from: gpui::Point<gpui::Pixels>) {
    visual.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    visual.simulate_mouse_move(
        from + point(px(12.), px(0.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    visual.run_until_parked();
}

#[gpui::test]
fn a_cancelled_drag_over_the_bookmarks_bar_leaves_no_spot_for_the_next_page_drop(
    cx: &mut TestAppContext,
) {
    let browser = Browser::open(cx);
    browser.act(
        cx,
        Action::UpdateSettings {
            patch: ardia_state::settings::SettingsPatch::new()
                .set("addressBar", "toolbar")
                .set("bookmarksBar", "always"),
            from_sync: false,
        },
    );
    let a = browser.new_tab(cx, "https://a.test/");
    let b = browser.new_tab(cx, "https://b.test/");
    browser.new_tab(cx, "https://shown.test/");
    let profile = home_profile(&browser);
    crate::pages::bookmarks::edits::add_url_to_bar(
        crate::UiHost::store(&*browser.host),
        &profile,
        "Alpha",
        "https://alpha.example/",
    )
    .expect("a bar bookmark");
    browser.redraw(cx);
    browser.settle_rows(cx);
    let row_a = browser
        .bounds(cx, selector("tab-row", a.as_str()))
        .expect("row a");
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    lift_row(&mut visual, row_a.center());
    let bar = visual
        .debug_bounds("bookmarks-bar")
        .expect("the bookmarks bar");
    let over_bar = point(bar.right() - px(30.), bar.center().y);
    for _ in 0..3 {
        visual.simulate_mouse_move(over_bar, MouseButton::Left, Modifiers::none());
        visual.run_until_parked();
    }
    browser.keys(cx, "escape");
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_up(over_bar, MouseButton::Left, Modifiers::none());
    visual.run_until_parked();
    assert_eq!(bar_urls(&browser, &profile), ["https://alpha.example/"]);
    browser.act(
        cx,
        Action::UpdateSettings {
            patch: ardia_state::settings::SettingsPatch::new().set("bookmarksBar", "never"),
            from_sync: false,
        },
    );
    browser.redraw(cx);
    browser.settle_rows(cx);
    assert!(
        browser.bounds(cx, "bookmarks-bar").is_none(),
        "the bar is hidden"
    );
    let row_b = browser
        .bounds(cx, selector("tab-row", b.as_str()))
        .expect("row b");
    let page = browser.bounds(cx, "content-card").expect("the page");
    let on_page = point(page.center().x, page.bottom() - px(80.));
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    lift_row(&mut visual, row_b.center());
    for _ in 0..3 {
        visual.simulate_mouse_move(on_page, MouseButton::Left, Modifiers::none());
        visual.run_until_parked();
    }
    visual.simulate_mouse_up(on_page, MouseButton::Left, Modifiers::none());
    visual.run_until_parked();
    assert_eq!(
        bar_urls(&browser, &profile),
        ["https://alpha.example/"],
        "a page drop never lands on the bar"
    );
}

#[gpui::test]
fn a_lone_split_pane_scrolled_far_away_keeps_its_selected_pill(cx: &mut TestAppContext) {
    let _clock = SteppedClock::start();
    let browser = Browser::open(cx);
    for i in 0..200 {
        crate::UiHost::store(&*browser.host)
            .dispatch(Action::NewTab {
                window: browser.window.clone(),
                tab: ardia_state::NewTab {
                    url: Some(format!("https://t{i}.test/")),
                    background: true,
                    ..ardia_state::NewTab::default()
                },
            })
            .expect("a tab");
    }
    let a = browser.new_tab(cx, "https://a.test/");
    let b = browser.new_tab(cx, "https://b.test/");
    let c = browser.new_tab(cx, "https://c.test/");
    split(&browser, cx, &[&a, &b, &c]);
    set_pin(&browser, cx, &a, TabPin::Row);
    set_pin(&browser, cx, &b, TabPin::Row);
    browser.act(cx, Action::ActivateTab { tab: c.clone() });
    browser.redraw(cx);
    browser.settle_rows(cx);
    let list = browser.bounds(cx, "sidebar-list").expect("the list");
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    for _ in 0..4 {
        visual.simulate_event(gpui::ScrollEvent {
            position: list.center(),
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-1500.))),
            ..Default::default()
        });
        visual.run_until_parked();
    }
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    for _ in 0..2 {
        visual.simulate_event(gpui::ScrollEvent {
            position: list.center(),
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(1500.))),
            ..Default::default()
        });
        visual.run_until_parked();
    }
    next_frames(
        &browser,
        cx,
        crate::sidebar::selected_pill::SETTLE_MS + 50 + 300,
    );
    let pill = browser
        .bounds(cx, "selected-row-pill")
        .expect("the pill points at the selected pane");
    assert!(
        pill.center().y > list.center().y,
        "the pill sits at the bottom, toward the pane: {pill:?} in {list:?}"
    );
}

#[gpui::test]
fn the_outgoing_page_of_a_swipe_keeps_its_own_live_folders(cx: &mut TestAppContext) {
    let _clock = SteppedClock::start();
    use crate::sidebar::live_folders::rows::fixtures::{folder, pr};
    use crate::sidebar::live_folders::rows::{FetchState, FolderData, FolderKind, Section, Status};
    let browser = Browser::open(cx);
    browser.act(
        cx,
        Action::UpdateSettings {
            patch: ardia_state::settings::SettingsPatch::new().set("showClearButton", false),
            from_sync: false,
        },
    );
    browser.new_tab(cx, "https://home.test/");
    let home = home_profile(&browser);
    let work = work_profile(&browser, cx);
    switch_to(&browser, cx, &work);
    browser.new_tab(cx, "https://work.test/");
    let mut live = folder(FolderKind::PullRequests);
    live.after = Some(None);
    live.profile_id = work.clone();
    let data = FolderData {
        items: vec![pr("1", Section::Authored, None)],
        status: Some(Status {
            state: FetchState::Idle,
            last_fetch: Some(0),
            error: None,
        }),
        ..FolderData::default()
    };
    crate::sidebar::live_folders::publish(crate::sidebar::live_folders::LiveFeed {
        folders: vec![(live, data)],
    });
    browser.redraw(cx);
    wait_out_paging(&browser, cx);
    let before = browser.bounds(cx, "live-folder-header");
    let divider_before = browser.bounds(cx, "clear-divider");
    page_to(&browser, &home);
    browser.redraw(cx);
    let paging = crate::sidebar::pager::paging(browser.window.as_str());
    let during = browser.bounds(cx, "live-folder-header");
    let divider_during = browser.bounds(cx, "clear-divider");
    crate::sidebar::live_folders::publish(crate::sidebar::live_folders::LiveFeed::default());
    assert!(before.is_some(), "work shows its Live Folder");
    assert!(divider_before.is_some(), "and its divider");
    assert!(paging, "mid swipe");
    assert!(
        during.is_some(),
        "the outgoing page keeps its own Live Folder while it slides away"
    );
    assert!(divider_during.is_some(), "and its divider");
}
