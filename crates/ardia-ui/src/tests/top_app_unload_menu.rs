use ardia_state::TabId;
use ardia_state::actions::Action;
use ardia_state::model::TabPin;
use ardia_state::settings::SettingsPatch;
use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext};

use super::support::Browser;

const UNLOAD: &str = "menu-unloadTopApp";

fn tile_icon(tab: &TabId) -> &'static str {
    Box::leak(format!("tile-icon:{}", tab.as_str()).into_boxed_str())
}

fn with_tile(cx: &mut TestAppContext, keep_running: bool) -> (Browser, TabId, TabId) {
    let browser = Browser::open(cx);
    let regular = browser.active();
    let tile = browser.new_tab(cx, "https://mail.example/");
    browser.act(
        cx,
        Action::SetPin {
            tab: tile.clone(),
            pin: Some(TabPin::Tile { folder: None }),
        },
    );
    browser.act(
        cx,
        Action::UpdateSettings {
            patch: SettingsPatch::new().set("keepTopAppsRunning", keep_running),
            from_sync: false,
        },
    );
    browser.act(cx, Action::ActivateTab { tab: tile.clone() });
    browser.redraw(cx);
    (browser, tile, regular)
}

fn right_click_tile(browser: &Browser, cx: &mut TestAppContext, tile: &TabId) {
    let at = browser
        .bounds(cx, tile_icon(tile))
        .expect("the Top App is on screen")
        .center();
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    visual.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    visual.run_until_parked();
    browser.redraw(cx);
    assert!(
        browser.bounds(cx, "context-menu").is_some(),
        "right-clicking the Top App opens its menu"
    );
}

fn loaded(browser: &Browser, tab: &TabId) -> bool {
    browser
        .state()
        .tab(tab.as_str())
        .is_some_and(|t| t.page.has_page())
}

fn still_a_top_app(browser: &Browser, tab: &TabId) -> bool {
    browser
        .state()
        .tab(tab.as_str())
        .is_some_and(|t| matches!(t.pin, Some(TabPin::Tile { .. })))
}

fn unload_from_menu_matches_close_tab(cx: &mut TestAppContext, keep_running: bool) {
    let (browser, tile, regular) = with_tile(cx, keep_running);
    assert!(loaded(&browser, &tile));
    right_click_tile(&browser, cx, &tile);
    browser.click(cx, UNLOAD);
    assert!(browser.bounds(cx, "context-menu").is_none());
    assert!(!loaded(&browser, &tile), "Unload drops the Top App's page");
    assert!(still_a_top_app(&browser, &tile), "Unload keeps it pinned");
    assert_eq!(
        browser.active(),
        regular,
        "the window moves off the Top App"
    );
    right_click_tile(&browser, cx, &tile);
    assert!(
        browser.bounds(cx, UNLOAD).is_none(),
        "an unloaded Top App offers no Unload"
    );
}

#[gpui::test]
fn a_loaded_top_app_unloads_from_its_menu_with_keep_running_off(cx: &mut TestAppContext) {
    unload_from_menu_matches_close_tab(cx, false);
}

#[gpui::test]
fn a_loaded_top_app_unloads_from_its_menu_with_keep_running_on(cx: &mut TestAppContext) {
    unload_from_menu_matches_close_tab(cx, true);
}

#[gpui::test]
fn a_loaded_top_app_in_the_background_offers_unload_not_sleep(cx: &mut TestAppContext) {
    let (browser, tile, regular) = with_tile(cx, false);
    browser.act(
        cx,
        Action::ActivateTab {
            tab: regular.clone(),
        },
    );
    browser.redraw(cx);
    right_click_tile(&browser, cx, &tile);
    assert!(browser.bounds(cx, "menu-sleep").is_none());
    browser.click(cx, UNLOAD);
    assert!(!loaded(&browser, &tile));
    assert!(still_a_top_app(&browser, &tile));
    assert_eq!(browser.active(), regular);
}

#[gpui::test]
fn close_tab_and_unload_leave_a_top_app_in_the_same_state(cx: &mut TestAppContext) {
    let (by_key, key_tile, _) = with_tile(cx, false);
    by_key
        .handle
        .update(cx, |view, window, cx| {
            view.run_command("closeTab", window, cx)
        })
        .expect("run");
    cx.run_until_parked();
    let (by_menu, menu_tile, _) = with_tile(cx, false);
    right_click_tile(&by_menu, cx, &menu_tile);
    by_menu.click(cx, UNLOAD);
    let key = by_key.state();
    let menu = by_menu.state();
    let key_tab = key.tab(key_tile.as_str()).expect("kept");
    let menu_tab = menu.tab(menu_tile.as_str()).expect("kept");
    assert_eq!(key_tab.pin, menu_tab.pin);
    assert_eq!(key_tab.page.has_page(), menu_tab.page.has_page());
    assert_eq!(key_tab.url, menu_tab.url);
}

fn unload_hint(browser: &Browser, tile: &TabId) -> Option<String> {
    let state = browser.state();
    let window = state
        .window(browser.window.as_str())
        .map(|w| w.as_ref().clone())
        .expect("window");
    let menu = crate::popovers::menu_items::tab_or_selection(&state, &window, tile);
    match crate::popovers::context_menu::find(&menu, &["Unload"]) {
        Some(crate::popovers::context_menu::MenuEntry::Item(item)) => item.shortcut.clone(),
        other => panic!("no Unload item: {other:?}"),
    }
}

#[gpui::test]
fn unload_shows_the_close_tab_hint_only_where_close_tab_unloads(cx: &mut TestAppContext) {
    let (browser, tile, regular) = with_tile(cx, false);
    let close_tab = crate::keybindings::hint(&browser.state(), "closeTab");
    assert!(close_tab.is_some());
    assert_eq!(unload_hint(&browser, &tile), close_tab);
    browser.act(cx, Action::ActivateTab { tab: regular });
    assert_eq!(unload_hint(&browser, &tile), None);
    let (kept, kept_tile, _) = with_tile(cx, true);
    assert_eq!(unload_hint(&kept, &kept_tile), None);
}
