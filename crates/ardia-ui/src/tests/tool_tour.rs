use ardia_state::settings::SettingsPatch;
use ardia_state::{Action, NewTab, TabId};
use gpui::{Bounds, Pixels, TestAppContext};

use super::support::Browser;
use crate::UiHost as _;
use crate::mock::HostCall;
use crate::onboarding::tour::{self, Rect, Shown};

fn settings(browser: &Browser, cx: &mut TestAppContext, patch: SettingsPatch) {
    browser.act(
        cx,
        Action::UpdateSettings {
            patch,
            from_sync: false,
        },
    );
    browser.redraw(cx);
}

fn new_tab_page(browser: &Browser, cx: &mut TestAppContext) -> TabId {
    let tab = browser
        .host
        .store()
        .dispatch(Action::NewTab {
            window: browser.window.clone(),
            tab: NewTab::default(),
        })
        .expect("a new tab")
        .tab
        .expect("a tab id");
    cx.run_until_parked();
    browser.redraw(cx);
    tab
}

fn run(browser: &Browser, cx: &mut TestAppContext, id: &str) {
    browser
        .handle
        .update(cx, |view, window, cx| view.run_command(id, window, cx))
        .expect("the window is open");
    cx.run_until_parked();
    browser.redraw(cx);
    browser.redraw(cx);
}

fn shown(cx: &mut TestAppContext) -> Option<Shown> {
    cx.update(|cx| tour::shown(cx))
}

fn take_tour(browser: &Browser, cx: &mut TestAppContext) -> Vec<&'static str> {
    run(browser, cx, "toolTour");
    let shown = shown(cx).expect("the tour shows");
    assert_eq!(shown.window, browser.window);
    shown.stops
}

fn fade_out(browser: &Browser, cx: &mut TestAppContext) {
    std::thread::sleep(tour::TOUR_OUT + std::time::Duration::from_millis(50));
    browser.redraw(cx);
    browser.redraw(cx);
}

fn end(browser: &Browser, cx: &mut TestAppContext) {
    cx.update(tour::skip);
    fade_out(browser, cx);
}

fn same(rect: Rect, bounds: Bounds<Pixels>) -> bool {
    (rect.x - f32::from(bounds.origin.x)).abs() < 0.5
        && (rect.y - f32::from(bounds.origin.y)).abs() < 0.5
        && (rect.w - f32::from(bounds.size.width)).abs() < 0.5
        && (rect.h - f32::from(bounds.size.height)).abs() < 0.5
}

#[gpui::test]
fn the_tool_tour_command_starts_the_tour_in_its_window(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    browser.host.take_calls();
    run(&browser, cx, "toolTour");
    let forwarded =
        browser.host.take_calls().into_iter().any(
            |call| matches!(call, HostCall::AppCommand { command, .. } if command == "toolTour"),
        );
    assert!(!forwarded, "the window runs the tour itself");
    let shown = shown(cx).expect("the tour shows");
    assert_eq!(shown.window, browser.window);
    assert_eq!(shown.index, 0);
    end(&browser, cx);
}

#[gpui::test]
fn on_the_new_tab_page_with_the_docked_sidebar_every_stop_shows(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    new_tab_page(&browser, cx);
    assert_eq!(
        take_tour(&browser, cx),
        ["commandBar", "tabs", "sidebar", "split", "done"]
    );
    end(&browser, cx);
}

#[gpui::test]
fn on_a_site_the_command_bar_and_split_stops_are_left_out_like_the_old_tour(
    cx: &mut TestAppContext,
) {
    let browser = Browser::open(cx);
    browser.new_tab(cx, "https://news.example/story");
    browser.redraw(cx);
    assert_eq!(take_tour(&browser, cx), ["tabs", "sidebar", "done"]);
    end(&browser, cx);
}

#[gpui::test]
fn horizontal_tabs_leave_out_the_sidebar_stops(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    new_tab_page(&browser, cx);
    settings(&browser, cx, SettingsPatch::new().set("tabLayout", "top"));
    assert_eq!(take_tour(&browser, cx), ["commandBar", "split", "done"]);
    end(&browser, cx);
}

#[gpui::test]
fn a_floating_sidebar_leaves_out_the_tabs_stop_even_while_it_peeks(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    new_tab_page(&browser, cx);
    settings(&browser, cx, SettingsPatch::new().set("autoHideTabs", true));
    browser.open_peek_fully(cx);
    assert_eq!(
        take_tour(&browser, cx),
        ["commandBar", "sidebar", "split", "done"]
    );
    end(&browser, cx);
}

#[gpui::test]
fn the_address_bar_in_the_sidebar_leaves_out_the_sidebar_button_stop(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    new_tab_page(&browser, cx);
    settings(
        &browser,
        cx,
        SettingsPatch::new().set("addressBar", "sidebar"),
    );
    assert_eq!(
        take_tour(&browser, cx),
        ["commandBar", "tabs", "split", "done"]
    );
    end(&browser, cx);
}

#[gpui::test]
fn each_stop_spotlights_the_element_it_names(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let tab = new_tab_page(&browser, cx);
    let stops = take_tour(&browser, cx);
    let row = format!("tab-row:{}", tab.as_str());
    let row: &'static str = Box::leak(row.into_boxed_str());
    for (index, id) in stops.iter().enumerate() {
        let now = shown(cx).expect("the tour shows");
        assert_eq!(now.index, index);
        let selector = match *id {
            "commandBar" => Some("ntp-bar"),
            "tabs" => Some(row),
            "sidebar" => Some("toolbar-sidebar"),
            "split" => Some("new-tab-page"),
            _ => None,
        };
        match selector {
            Some(selector) => {
                let bounds = browser
                    .bounds(cx, selector)
                    .unwrap_or_else(|| panic!("{selector} is on screen"));
                let target = now.target.unwrap_or_else(|| panic!("{id} has a target"));
                assert!(same(target, bounds), "{id}: {target:?} vs {bounds:?}");
            }
            None => assert_eq!(now.target, None, "{id}"),
        }
        browser.click(cx, "tour-next");
        browser.redraw(cx);
    }
    fade_out(&browser, cx);
    assert_eq!(shown(cx), None, "Done ends the tour");
}

#[gpui::test]
fn skip_and_back_work_like_the_old_coach_mark(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    new_tab_page(&browser, cx);
    take_tour(&browser, cx);
    assert!(browser.bounds(cx, "tour-skip").is_some());
    browser.click(cx, "tour-next");
    browser.redraw(cx);
    assert_eq!(shown(cx).map(|s| s.index), Some(1));
    run(&browser, cx, "toolTour");
    assert_eq!(
        shown(cx).map(|s| s.index),
        Some(0),
        "starting again begins at the first stop"
    );
    browser.click(cx, "tour-skip");
    fade_out(&browser, cx);
    assert_eq!(shown(cx), None);
}

#[gpui::test]
fn tours_are_counted_when_started_finished_and_skipped(cx: &mut TestAppContext) {
    let dir = std::env::temp_dir().join(format!("ardia-ui-tool-tour-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    std::fs::write(
        dir.join("telemetry.json"),
        serde_json::json!({"version": 2, "sharing": true, "installId": "11111111-2222-4333-8444-555555555557", "decidedAt": 1, "askDoneAt": 1, "epoch": "tool-tour-on"}).to_string(),
    )
    .expect("doc");
    let _telemetry = ardia_telemetry::scope::isolated();
    let _ = ardia_telemetry::client::start(ardia_telemetry::Config {
        data_dir: dir.clone(),
        info: ardia_telemetry::AppInfo {
            isolated: true,
            ..ardia_telemetry::AppInfo::default()
        },
        url: None,
        poster: None,
        continuing: true,
        launch_props: serde_json::Map::new(),
        io_dir: None,
    });
    let on = ardia_telemetry::consent_now();
    assert!(on.is_some(), "sharing is on for this test");
    let browser = Browser::open(cx);
    let stops = take_tour(&browser, cx);
    for _ in 0..stops.len() {
        browser.click(cx, "tour-next");
        browser.redraw(cx);
    }
    fade_out(&browser, cx);
    take_tour(&browser, cx);
    browser.click(cx, "tour-skip");
    cx.update(tour::skip);
    let fields = ardia_telemetry::counts::take(on.as_ref());
    ardia_telemetry::client::stop();
    let _ = std::fs::remove_dir_all(&dir);
    let field = |name: &str| fields.get(name).and_then(|v| v.as_u64()).unwrap_or(0);
    assert_eq!(field("tool_tours_started_from_command"), 2, "{fields:?}");
    assert_eq!(field("tool_tours_finished"), 1, "{fields:?}");
    assert_eq!(field("tool_tours_skipped"), 1, "{fields:?}");
}

#[gpui::test]
fn a_minimalism_blank_tab_is_an_empty_card_with_no_new_tab_stops(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    new_tab_page(&browser, cx);
    settings(
        &browser,
        cx,
        SettingsPatch::new().set("minimalismMode", true),
    );
    assert_eq!(take_tour(&browser, cx), ["tabs", "done"]);
    end(&browser, cx);
}

#[gpui::test]
fn closing_a_window_drops_its_anchors_and_its_tour(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    new_tab_page(&browser, cx);
    take_tour(&browser, cx);
    assert!(
        tour::anchored(&browser.window) > 0,
        "the window drew its anchors"
    );
    browser
        .handle
        .update(cx, |_, window, _| window.remove_window())
        .expect("the window is open");
    cx.run_until_parked();
    assert_eq!(
        tour::anchored(&browser.window),
        0,
        "a closed window keeps no anchors"
    );
    assert_eq!(shown(cx), None, "a closed window keeps no tour");
}

fn to_last_stop(browser: &Browser, cx: &mut TestAppContext) {
    new_tab_page(browser, cx);
    let stops = take_tour(browser, cx);
    for _ in 1..stops.len() {
        cx.update(|cx| tour::step(1, cx));
        browser.redraw(cx);
    }
    assert_eq!(shown(cx).map(|s| s.index), Some(stops.len() - 1));
}

#[gpui::test]
fn the_last_stop_offers_the_video_tour_only_when_the_build_has_one(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    to_last_stop(&browser, cx);
    assert!(browser.bounds(cx, "tour-video").is_none());
    end(&browser, cx);

    browser.host.stage(|staged| staged.video_tour = true);
    to_last_stop(&browser, cx);
    browser.click(cx, "tour-video");
    fade_out(&browser, cx);
    assert_eq!(shown(cx), None, "watching the video ends the tour");
    assert!(
        browser.host.calls().iter().any(
            |call| matches!(call, HostCall::AppCommand { command, .. } if command == "videoTour")
        ),
        "and opens the video tour"
    );
}
