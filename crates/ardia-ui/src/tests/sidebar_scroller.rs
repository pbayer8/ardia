use std::time::Duration;

use ardia_state::{Action, TabId};
use gpui::{Bounds, Modifiers, MouseButton, Pixels, TestAppContext, VisualTestContext, point, px};

use super::support::{Browser, creep, release};
use super::usage_sharing::sharing_on;
use crate::primitives::scroll_bar::{FADE, HOLD, THUMB_EDGE, THUMB_WIDTH};
use crate::sidebar::{SCROLLER_CLEARANCE, motion_clock, scroll_edge};

fn leak(text: String) -> &'static str {
    Box::leak(text.into_boxed_str())
}

struct Scroller {
    key: String,
    thumb: &'static str,
    strip: &'static str,
}

fn long_list(browser: &Browser, cx: &mut TestAppContext) -> (Scroller, TabId) {
    let tabs: Vec<TabId> = (0..40)
        .map(|i| browser.new_tab(cx, &format!("https://long{i}.test/page")))
        .collect();
    browser.act(
        cx,
        Action::ActivateTab {
            tab: tabs[0].clone(),
        },
    );
    browser.redraw(cx);
    browser.settle_rows(cx);
    browser.redraw(cx);
    let profile = browser
        .state()
        .window(browser.window.as_str())
        .expect("the window")
        .profile_id
        .clone();
    let key = format!("{}:{profile}", browser.window.as_str());
    let scroller = Scroller {
        thumb: leak(format!("scroll-bar-thumb:sidebar-scroller:{key}")),
        strip: leak(format!("scroll-bar-strip:sidebar-scroller:{key}")),
        key,
    };
    (scroller, tabs[0].clone())
}

fn scroll_list(browser: &Browser, cx: &mut TestAppContext, by: f32) {
    let list = browser.bounds(cx, "sidebar-list").expect("the list");
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_event(gpui::ScrollEvent {
        position: list.center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-by))),
        ..Default::default()
    });
    visual.run_until_parked();
    browser.redraw(cx);
}

fn offset(key: &str) -> f32 {
    -f32::from(scroll_edge::handle(key).offset().y)
}

fn shown(
    browser: &Browser,
    cx: &mut TestAppContext,
    scroller: &Scroller,
) -> Option<Bounds<Pixels>> {
    browser.bounds(cx, scroller.thumb)
}

#[gpui::test]
fn the_tab_list_shows_a_draggable_scroll_bar_while_it_scrolls(cx: &mut TestAppContext) {
    let sharing = sharing_on("sidebar-scroller");
    let browser = Browser::open(cx);
    let (scroller, active) = long_list(&browser, cx);
    let list = browser.bounds(cx, "sidebar-list").expect("the list");
    let strip = browser
        .bounds(cx, scroller.strip)
        .expect("a list taller than the sidebar has a scroll strip");
    assert!(
        f32::from(list.right() - strip.right()) >= SCROLLER_CLEARANCE - 0.5,
        "the strip keeps clear of the resize grip: {list:?} {strip:?}"
    );
    scroll_list(&browser, cx, 120.0);
    let thumb = shown(&browser, cx, &scroller).expect("the bar shows while the list scrolls");
    assert!((f32::from(thumb.size.width) - THUMB_WIDTH).abs() < 0.5);
    assert!((f32::from(strip.right() - thumb.right()) - THUMB_EDGE).abs() < 0.5);
    assert!(thumb.size.height < list.size.height);
    let _ = sharing.taken();

    let before = offset(&scroller.key);
    let grab = thumb.center();
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_move(grab, None, Modifiers::none());
    visual.run_until_parked();
    visual.simulate_mouse_down(grab, MouseButton::Left, Modifiers::none());
    visual.run_until_parked();
    let to = point(grab.x, grab.y + px(60.0));
    creep(&mut visual, grab, to);
    release(&mut visual, to);
    browser.redraw(cx);
    let after = offset(&scroller.key);
    assert!(
        after > before + 60.0,
        "dragging the handle down scrolls further than the pointer moved: {before} -> {after}"
    );
    assert_eq!(browser.active(), active, "the press never picked a row");
    assert_eq!(sharing.take_one("sidebar_scroller_drags"), 1);

    let thumb = shown(&browser, cx, &scroller).expect("still shown after the drag");
    let below = point(thumb.center().x, strip.bottom() - px(4.0));
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_down(below, MouseButton::Left, Modifiers::none());
    visual.run_until_parked();
    release(&mut visual, below);
    browser.redraw(cx);
    let jumped = offset(&scroller.key);
    let room = f32::from(scroll_edge::handle(&scroller.key).max_offset().y);
    assert!(
        (jumped - room / crate::scale::current()).abs() < 1.0,
        "a press at the bottom of the track jumps to the end: {jumped} of {room}"
    );
    assert_eq!(browser.active(), active);
    assert_eq!(sharing.take_one("sidebar_scroller_drags"), 1);
}

#[gpui::test]
fn the_scroll_bar_only_fades_when_the_system_auto_hides_bars(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let (scroller, _) = long_list(&browser, cx);
    motion_clock::step_by_hand();
    scroll_list(&browser, cx, 80.0);
    assert!(shown(&browser, cx, &scroller).is_some());
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_move(point(px(900.0), px(400.0)), None, Modifiers::none());
    visual.run_until_parked();
    let wait = HOLD + FADE + Duration::from_millis(20);
    motion_clock::advance(wait);
    cx.executor().advance_clock(wait);
    cx.run_until_parked();
    browser.redraw(cx);
    let gone = shown(&browser, cx, &scroller).is_none();
    motion_clock::run_freely();
    assert_eq!(
        gone,
        cx.update(|cx| cx.should_auto_hide_scrollbars()),
        "the bar only fades away if the system auto-hides scroll bars"
    );
}

#[gpui::test]
fn the_systems_persistent_bar_can_be_dragged_without_a_scroll_gesture(cx: &mut TestAppContext) {
    assert!(!cx.update(|cx| cx.should_auto_hide_scrollbars()));
    let browser = Browser::open(cx);
    let (scroller, active) = long_list(&browser, cx);
    let thumb = shown(&browser, cx, &scroller)
        .expect("the system's persistent bar shows before any pointer or scroll event");
    let grab = thumb.center();
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_move(grab, None, Modifiers::none());
    visual.run_until_parked();
    visual.simulate_mouse_down(grab, MouseButton::Left, Modifiers::none());
    visual.run_until_parked();
    let to = point(grab.x, grab.y + px(60.0));
    creep(&mut visual, grab, to);
    release(&mut visual, to);
    browser.redraw(cx);
    assert!(offset(&scroller.key) > 60.0);
    assert_eq!(browser.active(), active);
}

#[gpui::test]
fn a_list_that_fits_has_no_scroll_bar(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    browser.new_tab(cx, "https://short.test/");
    browser.redraw(cx);
    browser.settle_rows(cx);
    browser.redraw(cx);
    let profile = browser
        .state()
        .window(browser.window.as_str())
        .expect("the window")
        .profile_id
        .clone();
    let strip = leak(format!(
        "scroll-bar-strip:sidebar-scroller:{}:{profile}",
        browser.window.as_str()
    ));
    assert!(browser.bounds(cx, strip).is_none());
}

#[gpui::test]
fn a_folder_panel_follows_the_live_window_after_its_native_frame_changes(cx: &mut TestAppContext) {
    use crate::sidebar::folders;
    use ardia_state::model::{TabPin, TileFolder};

    let browser = Browser::open(cx);
    let active = browser.active();
    let tabs = (0..30)
        .map(|i| browser.new_tab(cx, &format!("https://folder{i}.test/")))
        .collect();
    browser.act(
        cx,
        Action::PinTabs {
            tabs,
            pin: Some(TabPin::Tile {
                folder: Some(TileFolder {
                    id: "resize-folder".into(),
                    name: "Resize folder".into(),
                    renamed_at: None,
                }),
            }),
        },
    );
    browser.act(
        cx,
        Action::ActivateTab {
            tab: active.clone(),
        },
    );
    cx.simulate_window_resize(browser.handle.into(), gpui::size(px(1000.0), px(600.0)));
    cx.run_until_parked();
    folders::toggle_folder_panel(
        browser.window.clone(),
        "resize-folder".into(),
        Some(active.clone()),
    );
    browser.redraw(cx);
    let before = browser
        .bounds(cx, "folder-panel-members")
        .expect("the folder list");
    let handle = scroll_edge::handle(&folders::panel_scroll_key(&browser.window));
    let room_before = f32::from(handle.max_offset().y);
    browser
        .handle
        .update(cx, |_, window, _| {
            window.resize(gpui::size(px(1000.0), px(460.0)));
            assert_eq!(window.bounds().size.height, px(460.0));
            assert_eq!(window.viewport_size().height, px(600.0));
        })
        .expect("the native frame changed before the drawable viewport");
    browser.redraw(cx);
    assert_eq!(
        browser.view(cx, |view| view.layout.expect("the saved layout").height),
        600.0
    );
    for reopened in [false, true] {
        if reopened {
            folders::close_folder_panel();
            browser.redraw(cx);
            folders::toggle_folder_panel(
                browser.window.clone(),
                "resize-folder".into(),
                Some(active.clone()),
            );
            browser.redraw(cx);
        }
        let list = browser
            .bounds(cx, "folder-panel-members")
            .expect("the resized folder list");
        assert!(
            f32::from(list.bottom()) <= 460.0 - folders::PANEL_GAP,
            "the folder list stays inside the live window (reopened={reopened}): {list:?}"
        );
        assert!(list.size.height < before.size.height);
        assert!(f32::from(handle.max_offset().y) > room_before);
    }
    browser
        .handle
        .update(cx, |_, window, _| {
            window.resize(gpui::size(px(1000.0), px(600.0)));
        })
        .expect("the native window expands again");
    browser.redraw(cx);
    let expanded = browser
        .bounds(cx, "folder-panel-members")
        .expect("the expanded folder list");
    assert!((f32::from(expanded.size.height - before.size.height)).abs() < 0.5);
    folders::close_folder_panel();
}

fn open_collapsed_group_panel(
    cx: &mut TestAppContext,
    count: usize,
    scale: f64,
    window_size: Option<(f32, f32)>,
) -> (Browser, ardia_state::GroupId, Vec<TabId>) {
    use ardia_state::GroupPatch;
    use ardia_state::settings::SettingsPatch;

    let browser = Browser::open(cx);
    if (scale - 1.0).abs() > f64::EPSILON {
        browser.act(
            cx,
            Action::UpdateSettings {
                patch: SettingsPatch::new().set("interfaceScale", serde_json::json!(scale)),
                from_sync: false,
            },
        );
    }
    if let Some((w, h)) = window_size {
        cx.simulate_window_resize(browser.handle.into(), gpui::size(px(w), px(h)));
        cx.run_until_parked();
    }
    let tabs: Vec<TabId> = (0..count)
        .map(|i| browser.new_tab(cx, &format!("https://group-tab-{i}.test/")))
        .collect();
    browser.act(
        cx,
        Action::CreateGroup {
            tabs,
            name: "Many".into(),
        },
    );
    let group = browser
        .state()
        .groups
        .keys()
        .next()
        .cloned()
        .expect("a group");
    let other = browser.new_tab(cx, "https://outside.test/");
    browser.act(cx, Action::ActivateTab { tab: other });
    browser.act(
        cx,
        Action::UpdateGroup {
            group: group.clone(),
            patch: GroupPatch {
                collapsed: Some(true),
                ..GroupPatch::default()
            },
        },
    );
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    std::thread::sleep(Duration::from_millis(
        crate::sidebar::list_motion::SLIDE_MS + 60,
    ));
    visual.update(|window, _| window.refresh());
    visual.run_until_parked();
    let header = browser.bounds(cx, "group-header").expect("the header");
    visual.simulate_mouse_move(header.center(), None, Modifiers::none());
    visual.executor().advance_clock(Duration::from_millis(
        ardia_theme::motion::HOVER_CARD_DELAY_MS + 100,
    ));
    visual.run_until_parked();
    assert!(
        visual.debug_bounds("group-panel").is_some(),
        "the group panel opened"
    );
    let ordered = crate::sidebar::group_list::panel::panel_rows(&browser.state(), group.as_str())
        .into_iter()
        .map(|row| row.id)
        .collect();
    (browser, group, ordered)
}

#[gpui::test]
fn dragging_a_group_panel_thumb_outside_the_card_keeps_it_open_until_release(
    cx: &mut TestAppContext,
) {
    let (browser, _, ordered) = open_collapsed_group_panel(cx, 20, 1.0, None);
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    let panel = visual
        .debug_bounds("group-panel")
        .expect("the group panel bounds");
    let strip = visual
        .debug_bounds("scroll-bar-strip:group-panel-scroller")
        .expect("the group panel scroll strip");
    let grab = point(strip.center().x, strip.top() + px(16.0));
    visual.simulate_mouse_move(grab, None, Modifiers::none());
    visual.run_until_parked();
    visual.simulate_mouse_down(grab, MouseButton::Left, Modifiers::none());
    visual.run_until_parked();
    let first_selector = leak(format!("group-panel-row:{}", ordered[0]));
    let first_before = visual
        .debug_bounds(first_selector)
        .expect("first row bounds before drag");
    let outside = point(panel.right() + px(80.0), grab.y + px(80.0));
    visual.simulate_mouse_move(outside, Some(MouseButton::Left), Modifiers::none());
    visual.run_until_parked();
    let wait = Duration::from_millis(ardia_theme::motion::HOVER_CARD_FADE_MS + 100);
    visual.executor().advance_clock(wait);
    visual.run_until_parked();
    assert!(
        visual.debug_bounds("group-panel").is_some(),
        "the group panel stays open past the exit fade while dragging outside"
    );
    assert!(
        crate::sidebar::hover_card::shown_tab(browser.window.as_str()).is_some(),
        "the hover card remains shown during an outside thumb drag"
    );
    let further = point(panel.right() + px(120.0), grab.y + px(160.0));
    visual.simulate_mouse_move(further, Some(MouseButton::Left), Modifiers::none());
    visual.run_until_parked();
    let first_after = visual
        .debug_bounds(first_selector)
        .expect("first row bounds after drag");
    assert!(
        first_after.top() < first_before.top(),
        "continuing the drag outside still scrolls the group list: {first_before:?} -> {first_after:?}"
    );
    let back_inside = panel.center();
    visual.simulate_mouse_move(back_inside, Some(MouseButton::Left), Modifiers::none());
    visual.run_until_parked();
    visual.simulate_mouse_up(back_inside, MouseButton::Left, Modifiers::none());
    visual.run_until_parked();
    visual.executor().advance_clock(wait);
    visual.run_until_parked();
    assert!(
        visual.debug_bounds("group-panel").is_some(),
        "returning inside the card before release keeps the group panel open"
    );

    let strip = visual
        .debug_bounds("scroll-bar-strip:group-panel-scroller")
        .expect("the group panel scroll strip stays available");
    let regrab = point(strip.center().x, strip.top() + px(24.0));
    visual.simulate_mouse_move(regrab, None, Modifiers::none());
    visual.run_until_parked();
    visual.simulate_mouse_down(regrab, MouseButton::Left, Modifiers::none());
    visual.run_until_parked();
    visual.simulate_mouse_move(further, Some(MouseButton::Left), Modifiers::none());
    visual.run_until_parked();
    visual.simulate_mouse_up(further, MouseButton::Left, Modifiers::none());
    visual.run_until_parked();
    visual.executor().advance_clock(wait);
    visual.run_until_parked();
    assert!(
        visual.debug_bounds("group-panel").is_none(),
        "releasing outside the card cleanly dismisses the group panel"
    );
}

struct ScaleReset;

impl Drop for ScaleReset {
    fn drop(&mut self) {
        crate::scale::set(1.0);
    }
}

#[gpui::test]
fn group_panel_at_150_percent_scale_in_400pt_window_reaches_the_last_row(cx: &mut TestAppContext) {
    use ardia_state::settings::SettingsPatch;

    let _reset = ScaleReset;
    let (browser, _, ordered) = open_collapsed_group_panel(cx, 7, 1.5, Some((1000.0, 400.0)));
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    let panel = visual
        .debug_bounds("group-panel")
        .expect("the scaled group panel");
    let list = visual
        .debug_bounds("group-panel-list")
        .expect("the scaled group list");
    assert!(
        f32::from(panel.top()) >= 0.0 && f32::from(panel.bottom()) <= 400.0 + 0.5,
        "the 150%-scaled group panel fits within a 400pt window: {panel:?}"
    );
    assert!(
        f32::from(list.bottom()) <= 400.0 + 0.5,
        "the group list fits within the 400pt window: {list:?}"
    );
    let strip = visual
        .debug_bounds("scroll-bar-strip:group-panel-scroller")
        .expect("a 7-row panel at 150% scale in a 400pt window has a scroll strip");
    let bottom = point(strip.center().x, strip.bottom() - px(4.0));
    visual.simulate_mouse_move(bottom, None, Modifiers::none());
    visual.run_until_parked();
    visual.simulate_mouse_down(bottom, MouseButton::Left, Modifiers::none());
    visual.run_until_parked();
    visual.simulate_mouse_up(bottom, MouseButton::Left, Modifiers::none());
    visual.run_until_parked();
    let last_selector = leak(format!(
        "group-panel-row:{}",
        ordered.last().expect("last row")
    ));
    let last = visual
        .debug_bounds(last_selector)
        .expect("the last row has layout bounds");
    browser.act(
        cx,
        Action::UpdateSettings {
            patch: SettingsPatch::new().set("interfaceScale", serde_json::json!(1.0)),
            from_sync: false,
        },
    );
    assert!(
        f32::from(last.top()) >= f32::from(list.top()) - 0.5
            && f32::from(last.bottom()) <= f32::from(list.bottom()) + 0.5,
        "scrolling to the end exposes the entire last row inside the list viewport: {last:?} in {list:?}"
    );
    assert!(
        f32::from(last.bottom()) <= 400.0 + 0.5,
        "the last row sits inside the 400pt window: {last:?}"
    );
}

#[gpui::test]
fn hovering_the_group_panel_scroll_bar_keeps_the_keyboard_selection(cx: &mut TestAppContext) {
    let (browser, _, ordered) = open_collapsed_group_panel(cx, 20, 1.0, None);
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    let strip = visual
        .debug_bounds("scroll-bar-strip:group-panel-scroller")
        .expect("the group panel scroll strip");
    let third_selector = leak(format!("group-panel-row:{}", ordered[3]));
    let third = visual
        .debug_bounds(third_selector)
        .expect("a lower visible row");
    let over_strip = point(strip.center().x, third.center().y);
    visual.simulate_mouse_move(over_strip, None, Modifiers::none());
    visual.run_until_parked();
    visual.simulate_keystrokes("enter");
    visual.run_until_parked();
    assert_eq!(
        browser.active(),
        ordered[0],
        "hovering the scroll strip over another row must not move the keyboard selection"
    );
}
