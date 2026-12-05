use ardia_state::model::{EffectiveLayout, Orientation};
use ardia_state::settings::SettingsPatch;
use ardia_state::{Action, TabId};
use gpui::accesskit::Role;
use gpui::{Modifiers, MouseButton, Pixels, Point, TestAppContext, VisualTestContext, point};

use super::a11y_scenes::tree;
use super::support::{Browser, CLICK_REACH};
use super::usage_sharing::{Sharing, sharing_on};
use crate::content::pane_handle::USES;
use crate::msg::MenuTarget;

fn selector(prefix: &str, tab: &TabId) -> &'static str {
    Box::leak(format!("{prefix}:{tab}").into_boxed_str())
}

fn setting(
    browser: &Browser,
    cx: &mut TestAppContext,
    key: &str,
    value: impl Into<serde_json::Value>,
) {
    browser.act(
        cx,
        Action::UpdateSettings {
            patch: SettingsPatch::new().set(key, value.into()),
            from_sync: false,
        },
    );
    browser.redraw(cx);
}

fn on_screen(browser: &Browser, cx: &mut TestAppContext, prefix: &str, tab: &TabId) -> bool {
    browser.bounds(cx, selector(prefix, tab)).is_some()
}

fn split_pair(browser: &Browser, cx: &mut TestAppContext) -> (TabId, TabId) {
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
    browser.redraw(cx);
    (first, second)
}

fn toolbarless_split(
    cx: &mut TestAppContext,
    key: &str,
    value: impl Into<serde_json::Value>,
) -> (Browser, TabId, TabId) {
    let browser = Browser::open(cx);
    setting(&browser, cx, key, value);
    assert_eq!(
        browser.state().effective_layout(browser.window.as_str()),
        EffectiveLayout::ArcSidebar
    );
    let (first, second) = split_pair(&browser, cx);
    (browser, first, second)
}

fn pane_centre(browser: &Browser, cx: &mut TestAppContext, index: usize) -> Point<Pixels> {
    let split = browser
        .bounds(cx, "split-view")
        .expect("the split is on screen");
    let share = 0.25 + 0.5 * index as f32;
    point(
        split.origin.x + split.size.width * share,
        split.origin.y + split.size.height * 0.5,
    )
}

fn move_to(
    browser: &Browser,
    cx: &mut TestAppContext,
    at: Point<Pixels>,
    held: Option<MouseButton>,
) {
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_move(at, held, Modifiers::none());
    visual.run_until_parked();
    browser.redraw(cx);
}

fn hover_pane(browser: &Browser, cx: &mut TestAppContext, index: usize) {
    let at = pane_centre(browser, cx, index);
    move_to(browser, cx, at, None);
}

fn press_label(nodes: &[super::a11y_scenes::Node], label: &str) -> usize {
    nodes
        .iter()
        .filter(|node| node.role == Role::Button && node.label == label && node.presses)
        .count()
}

fn the_hovered_pane_alone_shows_its_handle(
    cx: &mut TestAppContext,
    key: &str,
    value: impl Into<serde_json::Value>,
) {
    let (browser, first, second) = toolbarless_split(cx, key, value);
    assert!(!on_screen(&browser, cx, "toolbar-pane-split", &first));
    assert!(!on_screen(&browser, cx, "pane-handle", &first));
    let before = tree(cx, browser.handle.into());

    hover_pane(&browser, cx, 0);
    let handle = browser
        .bounds(cx, selector("pane-handle", &first))
        .expect("the hovered pane shows its handle");
    assert!(on_screen(&browser, cx, "pane-handle-split", &first));
    assert!(on_screen(&browser, cx, "pane-handle-close", &first));
    assert!(!on_screen(&browser, cx, "pane-handle", &second));
    let split = browser
        .bounds(cx, "split-view")
        .expect("the split is on screen");
    let pane_mid = f32::from(split.origin.x + split.size.width * 0.25);
    let split_width = f32::from(split.size.width);
    assert!((f32::from(handle.center().x) - pane_mid).abs() < split_width * 0.02);
    let below_top = f32::from(handle.origin.y - split.origin.y);
    assert!(below_top > 0.0 && below_top < f32::from(split.size.height) * 0.1);
    let after = tree(cx, browser.handle.into());
    assert_eq!(
        press_label(&after, "Split View"),
        press_label(&before, "Split View") + 1
    );
    assert_eq!(
        press_label(&after, "Close Pane"),
        press_label(&before, "Close Pane") + 1
    );

    hover_pane(&browser, cx, 1);
    assert!(!on_screen(&browser, cx, "pane-handle", &first));
    assert!(on_screen(&browser, cx, "pane-handle", &second));
}

#[gpui::test]
fn with_the_address_bar_in_the_sidebar_a_hovered_split_pane_shows_its_handle(
    cx: &mut TestAppContext,
) {
    the_hovered_pane_alone_shows_its_handle(cx, "addressBar", "sidebar");
}

#[gpui::test]
fn with_minimalism_on_a_hovered_split_pane_shows_its_handle(cx: &mut TestAppContext) {
    the_hovered_pane_alone_shows_its_handle(cx, "minimalismMode", true);
}

#[gpui::test]
fn split_panes_with_a_toolbar_keep_their_buttons_there_and_show_no_handle(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    assert_ne!(
        browser.state().effective_layout(browser.window.as_str()),
        EffectiveLayout::ArcSidebar
    );
    let (first, second) = split_pair(&browser, cx);
    hover_pane(&browser, cx, 0);
    assert!(on_screen(&browser, cx, "toolbar-pane-split", &first));
    assert!(on_screen(&browser, cx, "toolbar-pane-close", &second));
    assert!(!on_screen(&browser, cx, "pane-handle", &first));
    assert!(!on_screen(&browser, cx, "pane-handle", &second));
}

fn click_at(browser: &Browser, cx: &mut TestAppContext, at: Point<Pixels>) {
    cx.executor().advance_clock(CLICK_REACH);
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    visual.run_until_parked();
    browser.redraw(cx);
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    visual.run_until_parked();
    browser.redraw(cx);
}

#[gpui::test]
fn the_handle_opens_the_split_menu_and_closes_its_pane(cx: &mut TestAppContext) {
    let sharing = sharing_on("split-pane-handle-menu");
    let (browser, first, second) = toolbarless_split(cx, "addressBar", "sidebar");
    let _ = sharing.taken();

    hover_pane(&browser, cx, 0);
    let split = browser
        .bounds(cx, selector("pane-handle-split", &first))
        .expect("the handle's Split View button");
    click_at(&browser, cx, split.center());
    let menu = browser.view(cx, |view| view.ui().menu.clone());
    assert!(matches!(menu, Some((MenuTarget::SplitPane(tab), _)) if tab == first));
    assert_eq!(sharing.take_one(USES), 1);
    browser
        .handle
        .update(cx, |view, window, cx| {
            view.handle(crate::msg::Msg::Menu(None), window, cx)
        })
        .expect("the window is open");
    cx.run_until_parked();

    hover_pane(&browser, cx, 1);
    let close = browser
        .bounds(cx, selector("pane-handle-close", &second))
        .expect("the handle's Close Pane button");
    click_at(&browser, cx, close.center());
    assert!(browser.state().tab(second.as_str()).is_none());
    let counts = sharing.taken();
    assert_eq!(Sharing::count_of(&counts, "split_pane_closes"), 1);
    assert_eq!(Sharing::count_of(&counts, USES), 0);
}

#[gpui::test]
fn a_drag_from_the_handle_keeps_it_and_hides_the_other_panes_handle(cx: &mut TestAppContext) {
    let sharing = sharing_on("split-pane-handle-drag");
    let (browser, first, second) = toolbarless_split(cx, "minimalismMode", true);
    let _ = sharing.taken();

    hover_pane(&browser, cx, 0);
    let split = browser
        .bounds(cx, selector("pane-handle-split", &first))
        .expect("the handle's Split View button");
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_down(split.center(), MouseButton::Left, Modifiers::none());
    visual.run_until_parked();
    browser.redraw(cx);
    let far = pane_centre(&browser, cx, 1);
    move_to(&browser, cx, far, Some(MouseButton::Left));
    assert!(browser.bounds(cx, "pane-drag-ghost").is_some());
    assert!(on_screen(&browser, cx, "pane-handle", &first));
    assert!(!on_screen(&browser, cx, "pane-handle", &second));
    assert_eq!(sharing.take_one(USES), 1);

    browser.keys(cx, "escape");
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_up(far, MouseButton::Left, Modifiers::none());
    visual.run_until_parked();
    browser.redraw(cx);
    assert!(browser.bounds(cx, "pane-drag-ghost").is_none());
    assert!(!on_screen(&browser, cx, "pane-handle", &first));
    assert!(on_screen(&browser, cx, "pane-handle", &second));
    let state = browser.state();
    let split = state.split_of(first.as_str()).expect("still split");
    assert_eq!(split.tab_ids(), vec![first, second]);
}
