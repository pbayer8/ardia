use std::sync::Arc;

use ardia_state::model::Orientation;
use ardia_state::tabs::FindState;
use ardia_state::windows::WindowKind;
use ardia_state::{Action, PageUpdate, TabId, WindowId};
use gpui::{Focusable, Modifiers, TestAppContext, VisualTestContext, WindowHandle};

use super::support::{Browser, CLICK_REACH};
use crate::little_ardia::LittleArdiaWindowView;
use crate::mock::MockUiHost;
use crate::{OpenWindowTarget, UiHost, open_little_ardia_window};

fn little(
    cx: &mut TestAppContext,
) -> (
    Arc<MockUiHost>,
    WindowId,
    WindowHandle<LittleArdiaWindowView>,
) {
    cx.update(crate::bind_global_keybindings);
    let host = MockUiHost::fresh();
    let id = host
        .open_window(WindowKind::LittleArdia, Some("https://news.example/story"))
        .expect("a little window");
    let shared: Arc<dyn UiHost> = host.clone();
    let handle = cx
        .update(|cx| {
            open_little_ardia_window(
                shared,
                OpenWindowTarget {
                    window_id: id.clone(),
                    ..OpenWindowTarget::default()
                },
                cx,
            )
        })
        .expect("little ardia opens")
        .downcast::<LittleArdiaWindowView>()
        .expect("a little ardia window");
    handle
        .update(cx, |_, window, _| window.activate_window())
        .expect("open");
    cx.run_until_parked();
    (host, id, handle)
}

fn little_tab(host: &MockUiHost, id: &WindowId) -> TabId {
    host.store()
        .snapshot()
        .active_tab(id.as_str())
        .map(|t| t.id.clone())
        .expect("a tab")
}

fn open_little_bar(cx: &mut TestAppContext, handle: WindowHandle<LittleArdiaWindowView>) {
    cx.simulate_keystrokes(handle.into(), &crate::tests::support::chord("cmd-l"));
    cx.run_until_parked();
    assert!(
        handle
            .read_with(cx, |v, _| v.panel().is_open())
            .expect("open")
    );
}

fn handle_of(raw: usize) -> ardia_engine::NativeViewHandle {
    ardia_engine::NativeViewHandle(raw as *mut std::ffi::c_void)
}

fn find_of(browser: &Browser, tab: &TabId) -> FindState {
    browser
        .state()
        .tab(tab.as_str())
        .expect("tab")
        .live
        .find
        .clone()
}

#[gpui::test]
fn the_quit_shortcut_dispatches_through_the_browser_window(cx: &mut TestAppContext) {
    use crate::mock::HostCall;
    let browser = Browser::open(cx);
    browser.host.take_calls();
    browser.keys(
        cx,
        if cfg!(target_os = "macos") {
            "cmd-q"
        } else {
            "ctrl-shift-q"
        },
    );
    let quit_calls = browser
        .host
        .take_calls()
        .into_iter()
        .filter(
            |call| matches!(call, HostCall::AppCommand { command, .. } if command == "std:quit:"),
        )
        .count();
    assert_eq!(quit_calls, usize::from(!cfg!(target_os = "macos")));
}

#[gpui::test]
#[cfg(not(target_os = "macos"))]
fn a_custom_desktop_quit_shortcut_replaces_the_default(cx: &mut TestAppContext) {
    use crate::mock::HostCall;
    let browser = Browser::open_with(cx, |host| {
        host.dispatch(Action::UpdateSettings {
            patch: ardia_state::settings::SettingsPatch::new().set(
                "shortcuts",
                serde_json::json!({"std:quit:": ["q", "command", "option"]}),
            ),
            from_sync: false,
        });
    });
    let quit_calls = || {
        browser.host.take_calls().into_iter().filter(|call| {
        matches!(call, HostCall::AppCommand { command, .. } if command == "std:quit:")
    }).count()
    };
    quit_calls();
    browser.keys(cx, "ctrl-shift-q");
    assert_eq!(quit_calls(), 0);
    browser.keys(cx, "ctrl-alt-q");
    assert_eq!(quit_calls(), 1);
}

#[gpui::test]
#[cfg(not(target_os = "macos"))]
fn assigning_ctrl_shift_q_to_settings_opens_settings_instead_of_quitting(cx: &mut TestAppContext) {
    use crate::host::UtilityWindowKind;
    use crate::mock::HostCall;
    let browser = Browser::open_with(cx, |host| {
        host.dispatch(Action::UpdateSettings {
            patch: ardia_state::settings::SettingsPatch::new().set(
                "shortcuts",
                serde_json::json!({"openSettings": ["q", "command", "shift"]}),
            ),
            from_sync: false,
        });
    });
    browser.host.take_calls();
    browser.keys(cx, "ctrl-shift-q");
    let calls = browser.host.take_calls();
    let quit_calls = calls
        .iter()
        .filter(
            |call| matches!(call, HostCall::AppCommand { command, .. } if command == "std:quit:"),
        )
        .count();
    let settings_calls = calls
        .iter()
        .filter(|call| matches!(call, HostCall::Utility(UtilityWindowKind::Settings)))
        .count();
    assert_eq!(quit_calls, 0);
    assert_eq!(settings_calls, 1);
}

#[gpui::test]
fn close_tab_dismisses_an_open_command_bar_first(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    browser.new_tab(cx, "https://two.example");
    browser
        .handle
        .update(cx, |view, window, cx| {
            view.run_command("focusCommandBar", window, cx)
        })
        .expect("open");
    cx.run_until_parked();
    assert!(browser.view(cx, |v| v.panel().is_open() && !v.panel().is_hero()));
    browser.keys(cx, "cmd-w");
    assert_eq!(browser.tab_count(), 2);
    assert!(!browser.view(cx, |v| v.panel().is_open()));
    browser.keys(cx, "cmd-w");
    assert_eq!(browser.tab_count(), 1);
}

#[gpui::test]
fn close_tab_in_little_ardia_dismisses_its_bar_before_the_window(cx: &mut TestAppContext) {
    let (host, id, handle) = little(cx);
    open_little_bar(cx, handle);
    cx.simulate_keystrokes(handle.into(), &crate::tests::support::chord("cmd-w"));
    cx.run_until_parked();
    assert!(host.store().snapshot().window(id.as_str()).is_some());
    assert!(
        !handle
            .read_with(cx, |v, _| v.panel().is_open())
            .expect("open")
    );
}

#[gpui::test]
fn dismissing_little_ardias_bar_gives_the_page_the_keyboard(cx: &mut TestAppContext) {
    let (host, id, handle) = little(cx);
    let tab = little_tab(&host, &id);
    let raw = std::ptr::NonNull::<u64>::dangling().as_ptr() as usize;
    host.set_native_views(tab, Some(handle_of(raw)), None);
    handle
        .update(cx, |_, window, _| window.refresh())
        .expect("open");
    cx.run_until_parked();
    open_little_bar(cx, handle);
    cx.simulate_keystrokes(handle.into(), "escape");
    cx.run_until_parked();
    let (focused, root) = handle
        .update(cx, |view, window, cx| {
            (window.focused(cx), view.focus_handle(cx))
        })
        .expect("open");
    assert!(focused.is_some());
    assert_ne!(
        focused,
        Some(root),
        "the page view holds focus, not the window root"
    );
}

#[gpui::test]
fn find_in_page_opens_a_find_bar_in_little_ardia(cx: &mut TestAppContext) {
    let (host, id, handle) = little(cx);
    cx.simulate_keystrokes(handle.into(), &crate::tests::support::chord("cmd-f"));
    cx.run_until_parked();
    let tab = little_tab(&host, &id);
    let find = |host: &MockUiHost| {
        host.store()
            .snapshot()
            .tab(tab.as_str())
            .expect("tab")
            .live
            .find
            .clone()
    };
    assert!(find(&host).open);
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.run_until_parked();
    assert!(visual.debug_bounds("find-bar").is_some());
    cx.simulate_input(handle.into(), "docs");
    cx.run_until_parked();
    assert_eq!(find(&host).query, "docs");
    cx.simulate_keystrokes(handle.into(), "escape");
    cx.run_until_parked();
    assert!(!find(&host).open);
    assert!(host.store().snapshot().window(id.as_str()).is_some());
    cx.simulate_keystrokes(handle.into(), &crate::tests::support::chord("alt-cmd-f"));
    cx.run_until_parked();
    assert!(find(&host).open && find(&host).replace);
}

#[gpui::test]
fn use_selection_for_find_searches_the_selection_only(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let tab = browser.active();
    browser.keys(cx, "cmd-f");
    browser.typed(cx, "old");
    browser.keys(cx, "escape");
    browser.keys(cx, "cmd-e");
    assert!(
        !find_of(&browser, &tab).open,
        "no selection leaves Find closed"
    );
    let long = format!("  {}  ", "x".repeat(600));
    browser.host.set_page_selection(
        tab.clone(),
        Some(crate::site::model::PageSelection {
            text: long,
            rect: crate::site::model::SelectionRect {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            },
        }),
    );
    browser.keys(cx, "cmd-e");
    let find = find_of(&browser, &tab);
    assert!(find.open);
    assert_eq!(find.query, "x".repeat(500));
}

#[gpui::test]
fn an_inactive_panes_find_bar_closes_its_own_find(cx: &mut TestAppContext) {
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
    browser.act(
        cx,
        Action::SetFind {
            tab: second.clone(),
            find: FindState {
                open: true,
                query: "q".into(),
                ..FindState::default()
            },
        },
    );
    browser.act(cx, Action::ActivateTab { tab: first.clone() });
    cx.executor().advance_clock(CLICK_REACH);
    browser.redraw(cx);
    let bar = browser
        .bounds(cx, "find-bar-pane")
        .expect("the other pane's bar");
    let close = gpui::point(
        bar.right() - crate::scale::px(4. + 13.),
        bar.top() + crate::scale::px(crate::content::find_bar::FIND_HEIGHT / 2.),
    );
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_click(close, Modifiers::none());
    visual.run_until_parked();
    assert!(!find_of(&browser, &second).open);
    assert_eq!(browser.active(), first);
}

#[gpui::test]
fn one_held_escape_clears_an_empty_pane_but_does_not_close_it(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    browser.act(
        cx,
        Action::OpenSplitPane {
            window: browser.window.clone(),
            side: ardia_state::splits::SplitSide::Right,
            url: None,
        },
    );
    browser.redraw(cx);
    let empty = browser.active();
    browser.typed(cx, "abc");
    browser.keys(cx, "escape");
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    for _ in 0..2 {
        visual.simulate_event(gpui::KeyDownEvent {
            keystroke: gpui::Keystroke::parse("escape").expect("a key"),
            is_held: true,
            prefer_character_input: false,
        });
    }
    visual.run_until_parked();
    assert!(browser.state().tab(empty.as_str()).is_some());
    visual.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("escape").expect("a key"),
    });
    visual.run_until_parked();
    browser.keys(cx, "escape");
    assert!(browser.state().tab(empty.as_str()).is_none());
}

#[gpui::test]
fn arrow_keys_stay_on_the_rows_an_empty_pane_shows(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    for i in 0..14 {
        browser.new_tab(cx, &format!("https://match-{i}.example/"));
    }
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
    browser.typed(cx, "match");
    browser.redraw(cx);
    let shown = (0..64)
        .take_while(|i| {
            browser
                .bounds(
                    cx,
                    Box::leak(format!("split-empty-item-{i}").into_boxed_str()),
                )
                .is_some()
        })
        .count();
    let (picked, ranked) = browser.view(cx, |view| {
        let pane = view.split_empty.panes.get(&empty).expect("a pane");
        let ids = view
            .state
            .split_of(empty.as_str())
            .map(|s| s.tab_ids())
            .unwrap_or_default();
        let ranked: Vec<String> =
            crate::content::split_empty::ranked(&pane.panel.result.items, &ids, &pane.typed())
                .iter()
                .map(|s| s.key())
                .collect();
        (pane.picked.clone(), ranked)
    });
    assert!(
        shown > 0 && ranked.len() > shown,
        "{shown} of {}",
        ranked.len()
    );
    browser.keys(cx, "up");
    let picked_after = browser.view(cx, |view| {
        view.split_empty
            .panes
            .get(&empty)
            .and_then(|p| p.picked.clone())
    });
    assert_ne!(picked_after, picked);
    let at = ranked
        .iter()
        .position(|k| Some(k) == picked_after.as_ref())
        .expect("a ranked row");
    assert_eq!(
        at,
        shown - 1,
        "up from the first row wraps to the last shown row"
    );
}

#[gpui::test]
fn escape_closes_an_open_pinned_folder_panel(cx: &mut TestAppContext) {
    use ardia_state::model::TabPin;
    let browser = Browser::open(cx);
    let a = browser.new_tab(cx, "https://a.example/");
    let b = browser.new_tab(cx, "https://b.example/");
    for tab in [&a, &b] {
        browser.act(
            cx,
            Action::SetPin {
                tab: tab.clone(),
                pin: Some(TabPin::TILE),
            },
        );
    }
    browser.act(
        cx,
        Action::AddToTileFolder {
            tabs: vec![b],
            onto: a.clone(),
            before: None,
        },
    );
    let folder = browser
        .state()
        .tab(a.as_str())
        .and_then(|t| t.pin.as_ref().and_then(TabPin::folder).cloned())
        .expect("a folder");
    let window = browser.window.clone();
    let active = browser.active();
    crate::sidebar::folders::toggle_folder_panel(window, folder.id, Some(active));
    browser.redraw(cx);
    assert!(browser.bounds(cx, "folder-panel").is_some());
    browser.keys(cx, "escape");
    assert!(browser.bounds(cx, "folder-panel").is_none());
}

#[gpui::test]
fn releasing_a_pane_drag_outside_the_window_ends_it(cx: &mut TestAppContext) {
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
                modifiers: Modifiers::none(),
                click_count: 1,
                first_mouse: false,
            };
            crate::content::pane_drag::press(first.clone(), look, &down, window, cx);
        })
        .expect("open");
    cx.run_until_parked();
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_move(
        gpui::point(crate::scale::px(1100.), crate::scale::px(400.)),
        Some(gpui::MouseButton::Left),
        Modifiers::none(),
    );
    visual.run_until_parked();
    assert!(browser.bounds(cx, "pane-drag-ghost").is_some());
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_up(
        gpui::point(crate::scale::px(-40.), crate::scale::px(-40.)),
        gpui::MouseButton::Left,
        Modifiers::none(),
    );
    visual.run_until_parked();
    assert!(browser.bounds(cx, "pane-drag-layer").is_none());
    let split = browser
        .state()
        .split_of(first.as_str())
        .cloned()
        .expect("split");
    assert_eq!(split.tab_ids(), vec![first, second]);
}

fn page_full_screen(browser: &Browser, cx: &mut TestAppContext, tab: &TabId, on: bool) {
    browser.act(
        cx,
        Action::UpdatePage {
            tab: tab.clone(),
            update: PageUpdate {
                fullscreen: Some(on),
                ..PageUpdate::default()
            },
        },
    );
    browser.redraw(cx);
}

fn window_full(browser: &Browser, cx: &mut TestAppContext) -> bool {
    browser
        .handle
        .update(cx, |_, window, _| window.is_fullscreen())
        .expect("open")
}

#[gpui::test]
fn a_page_that_leaves_full_screen_while_covered_keeps_the_window(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let tab = browser.active();
    browser.host.hold_covers();
    page_full_screen(&browser, cx, &tab, true);
    assert!(!window_full(&browser, cx));
    page_full_screen(&browser, cx, &tab, false);
    browser.host.release_covers();
    browser.host.hold_covers();
    browser.redraw(cx);
    assert!(!window_full(&browser, cx), "a stale enter is dropped");
    page_full_screen(&browser, cx, &tab, true);
    browser.host.release_covers();
    browser.redraw(cx);
    assert!(
        window_full(&browser, cx),
        "the next request still takes the window"
    );
}

#[gpui::test]
fn a_page_that_never_answers_the_draw_probe_still_takes_the_window(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let tab = browser.active();
    browser.host.leave_draw_probes_unanswered();
    page_full_screen(&browser, cx, &tab, true);
    assert!(!window_full(&browser, cx));
    cx.executor()
        .advance_clock(crate::window::page_full_screen::DRAW_WAIT);
    browser.redraw(cx);
    assert!(
        window_full(&browser, cx),
        "the draw wait ends at its deadline even when the page never answers"
    );
}

#[gpui::test]
fn find_without_replace_closes_the_replace_row_and_searches_again(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let tab = browser.active();
    browser.keys(cx, "alt-cmd-f");
    browser.typed(cx, "docs");
    let find = find_of(&browser, &tab);
    assert!(find.open && find.replace);
    assert_eq!(find.count, Some(3));
    let searches = |browser: &Browser| {
        browser
            .host
            .calls()
            .into_iter()
            .filter(
                |call| matches!(call, crate::mock::HostCall::Find { query, .. } if query == "docs"),
            )
            .count()
    };
    let before = searches(&browser);
    browser.keys(cx, "cmd-f");
    let find = find_of(&browser, &tab);
    assert!(find.open);
    assert!(!find.replace, "Find on its own drops the Replace row");
    assert_eq!(find.query, "docs");
    assert_eq!(
        searches(&browser),
        before + 1,
        "reopening Find searches the page again"
    );
    browser.keys(cx, "alt-cmd-f");
    assert!(find_of(&browser, &tab).replace);
    browser.keys(cx, "cmd-g");
    let find = find_of(&browser, &tab);
    assert!(find.replace, "stepping keeps the Replace row");
}

#[gpui::test]
fn a_cover_taken_for_one_pane_is_dropped_when_the_other_pane_goes_full_screen(
    cx: &mut TestAppContext,
) {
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
    browser.redraw(cx);
    let full = |tab: &TabId, on: bool| Action::UpdatePage {
        tab: tab.clone(),
        update: PageUpdate {
            fullscreen: Some(on),
            ..PageUpdate::default()
        },
    };
    browser.host.hold_covers();
    page_full_screen(&browser, cx, &first, true);
    let host = browser.host.clone();
    let (left, right) = (full(&first, false), full(&second, true));
    browser.host.before_covers_settle(move || {
        host.leave_draw_probes_unanswered();
        let _ = host.store().dispatch(left);
        let _ = host.store().dispatch(right);
    });
    browser.host.release_covers();
    cx.run_until_parked();
    assert!(
        !window_full(&browser, cx),
        "the first pane's cover doesn't take the window before the second pane draws"
    );
    let stale = browser.host.uncovered();
    assert_eq!(stale.len(), 1, "{stale:?}");
    assert_eq!(stale[0].0, first);
    browser.redraw(cx);
    assert!(!window_full(&browser, cx));
    for _ in 0..3 {
        cx.executor()
            .advance_clock(crate::window::page_full_screen::DRAW_WAIT);
        browser.redraw(cx);
    }
    assert!(
        window_full(&browser, cx),
        "the second pane still takes the window"
    );
    assert_eq!(
        browser.host.uncovered(),
        stale,
        "nothing else is lifted by the stale request"
    );
}

#[gpui::test]
fn a_private_windows_page_full_screen_takes_the_window(cx: &mut TestAppContext) {
    cx.update(crate::bind_global_keybindings);
    let host = MockUiHost::fresh();
    let id = host
        .open_window(WindowKind::Incognito, Some("https://video.example"))
        .expect("a private window");
    let shared: Arc<dyn UiHost> = host.clone();
    let handle = cx
        .update(|cx| {
            crate::open_browser_window(
                shared,
                OpenWindowTarget {
                    window_id: id.clone(),
                    ..OpenWindowTarget::default()
                },
                cx,
            )
        })
        .expect("opens")
        .downcast::<crate::BrowserWindowView>()
        .expect("a browser window");
    cx.run_until_parked();
    let browser = Browser {
        host,
        window: id,
        handle,
    };
    let tab = browser.active();
    page_full_screen(&browser, cx, &tab, true);
    browser.redraw(cx);
    assert!(window_full(&browser, cx));
}

#[gpui::test]
fn use_selection_for_find_reads_a_keyboard_selection_from_the_page(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let tab = browser.active();
    browser
        .host
        .set_live_selection(tab.clone(), "  typed words  ");
    browser.keys(cx, "cmd-e");
    let find = find_of(&browser, &tab);
    assert!(
        find.open,
        "a selection the popover never saw still opens Find"
    );
    assert_eq!(find.query, "typed words");
    assert_eq!(find.count, Some(3));
}

#[gpui::test]
fn reopening_find_with_a_kept_query_searches_again(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let tab = browser.active();
    browser.keys(cx, "cmd-f");
    browser.typed(cx, "docs");
    assert_eq!(find_of(&browser, &tab).count, Some(3));
    browser.keys(cx, "escape");
    assert_eq!(find_of(&browser, &tab).count, None);
    browser.keys(cx, "cmd-f");
    let find = find_of(&browser, &tab);
    assert!(find.open);
    assert_eq!(find.query, "docs");
    assert_eq!(
        find.count,
        Some(3),
        "the kept query shows its matches again"
    );
    browser.host.set_live_selection(tab.clone(), "docs");
    browser.keys(cx, "escape");
    browser.keys(cx, "cmd-e");
    assert_eq!(
        find_of(&browser, &tab).count,
        Some(3),
        "the same selection searches again"
    );
}

#[gpui::test]
fn little_ardia_reopens_find_with_its_matches(cx: &mut TestAppContext) {
    let (host, id, handle) = little(cx);
    let tab = little_tab(&host, &id);
    let find = |host: &MockUiHost| {
        host.store()
            .snapshot()
            .tab(tab.as_str())
            .expect("tab")
            .live
            .find
            .clone()
    };
    cx.simulate_keystrokes(handle.into(), &crate::tests::support::chord("cmd-f"));
    cx.run_until_parked();
    cx.simulate_input(handle.into(), "news");
    cx.run_until_parked();
    assert_eq!(find(&host).count, Some(3));
    cx.simulate_keystrokes(handle.into(), "escape");
    cx.run_until_parked();
    cx.simulate_keystrokes(handle.into(), &crate::tests::support::chord("cmd-f"));
    cx.run_until_parked();
    assert_eq!(find(&host).count, Some(3));
    host.set_live_selection(tab.clone(), "story");
    cx.simulate_keystrokes(handle.into(), &crate::tests::support::chord("cmd-e"));
    cx.run_until_parked();
    assert_eq!(find(&host).query, "story");
}

#[gpui::test]
fn a_pane_drag_released_while_its_split_is_hidden_never_comes_back(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let first = browser.active();
    let second = browser.new_tab(cx, "https://second.example");
    browser.act(
        cx,
        Action::SplitTabs {
            tabs: vec![first.clone(), second],
            orientation: Orientation::Horizontal,
        },
    );
    browser.act(cx, Action::ActivateTab { tab: first.clone() });
    let away = browser.new_tab(cx, "https://away.example");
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
                modifiers: Modifiers::none(),
                click_count: 1,
                first_mouse: false,
            };
            crate::content::pane_drag::press(first.clone(), look, &down, window, cx);
        })
        .expect("open");
    cx.run_until_parked();
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_move(
        gpui::point(crate::scale::px(1100.), crate::scale::px(400.)),
        Some(gpui::MouseButton::Left),
        Modifiers::none(),
    );
    visual.run_until_parked();
    assert!(browser.bounds(cx, "pane-drag-ghost").is_some());
    browser.act(cx, Action::ActivateTab { tab: away });
    browser.redraw(cx);
    browser.act(cx, Action::ActivateTab { tab: first });
    browser.redraw(cx);
    assert!(
        browser.bounds(cx, "pane-drag-layer").is_none(),
        "the drag from before the switch is gone"
    );
}

#[gpui::test]
fn the_find_menu_focuses_the_find_field_in_the_main_window(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let tab = browser.active();
    browser.act(
        cx,
        Action::SetPopover {
            window: browser.window.clone(),
            popover: Some(ardia_state::windows::Popover::Custom(
                "command:findInPage".into(),
            )),
        },
    );
    assert!(find_of(&browser, &tab).open);
    let focused = browser
        .handle
        .update(cx, |view, window, cx| {
            view.find_input.focus_handle(cx).is_focused(window)
        })
        .expect("open");
    assert!(focused, "the find field takes the keyboard");
}

#[gpui::test]
fn little_ardia_runs_find_and_replace_from_the_menu(cx: &mut TestAppContext) {
    let (host, id, handle) = little(cx);
    let tab = little_tab(&host, &id);
    host.dispatch(Action::SetPopover {
        window: id.clone(),
        popover: Some(ardia_state::windows::Popover::Custom(
            "command:findAndReplace".into(),
        )),
    });
    cx.run_until_parked();
    let find = host
        .store()
        .snapshot()
        .tab(tab.as_str())
        .expect("tab")
        .live
        .find
        .clone();
    assert!(find.open && find.replace);
    let focused = handle
        .update(cx, |view, window, cx| {
            view.find.input.focus_handle(cx).is_focused(window)
        })
        .expect("open");
    assert!(focused);
    assert_eq!(
        host.store()
            .snapshot()
            .window(id.as_str())
            .unwrap()
            .chrome
            .popover,
        None
    );
}

#[gpui::test]
fn closing_the_last_tab_with_the_command_bar_on_keeps_the_window(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    browser.act(
        cx,
        Action::UpdateSettings {
            patch: ardia_state::settings::SettingsPatch::new().set("newTabOpens", "commandBar"),
            from_sync: false,
        },
    );
    let tab = browser.active();
    assert!(browser.state().leaves_empty_window(&tab));
    browser
        .handle
        .update(cx, |view, window, cx| {
            view.run_command("closeTab", window, cx)
        })
        .expect("open");
    cx.run_until_parked();
    let state = browser.state();
    assert!(state.tab(tab.as_str()).is_none(), "the page closes");
    assert!(
        state.window(browser.window.as_str()).is_some(),
        "the window stays behind the command bar"
    );
}

#[gpui::test]
fn closing_the_last_page_beside_pinned_tabs_keeps_the_window(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let pinned = browser.active();
    browser.act(
        cx,
        Action::SetPin {
            tab: pinned.clone(),
            pin: Some(ardia_state::model::TabPin::Row),
        },
    );
    let page = browser.new_tab(cx, "https://page.example");
    browser.act(cx, Action::ActivateTab { tab: page.clone() });
    browser.act(cx, Action::SleepTabs { tabs: vec![pinned] });
    browser
        .handle
        .update(cx, |view, window, cx| {
            view.run_command("closeTab", window, cx)
        })
        .expect("open");
    cx.run_until_parked();
    let state = browser.state();
    assert!(state.tab(page.as_str()).is_none());
    assert!(state.window(browser.window.as_str()).is_some());
}

#[gpui::test]
fn a_find_aimed_at_a_background_tab_opens_there_and_leaves_the_front_tab_alone(
    cx: &mut TestAppContext,
) {
    let browser = Browser::open(cx);
    let background = browser.active();
    let front = browser.new_tab(cx, "https://front.example/");
    assert_eq!(browser.active(), front);
    let aim = |cx: &mut TestAppContext, command: &str| {
        browser.act(
            cx,
            Action::SetPopover {
                window: browser.window.clone(),
                popover: Some(ardia_state::windows::Popover::Custom(format!(
                    "command:{command}:{}",
                    background.as_str()
                ))),
            },
        );
    };
    aim(cx, "findInPage");
    assert!(find_of(&browser, &background).open);
    assert!(!find_of(&browser, &background).replace);
    assert!(!find_of(&browser, &front).open);
    assert_eq!(browser.active(), front);
    let field_taken = browser
        .handle
        .update(cx, |view, window, cx| {
            view.find_input.focus_handle(cx).is_focused(window)
        })
        .expect("open");
    assert!(!field_taken, "the front tab's find field keeps out of it");
    aim(cx, "findAndReplace");
    assert!(find_of(&browser, &background).replace);
    assert!(!find_of(&browser, &front).open);
    browser
        .host
        .set_live_selection(background.clone(), "picked words");
    aim(cx, "useSelectionForFind");
    cx.run_until_parked();
    assert_eq!(find_of(&browser, &background).query, "picked words");
    assert!(!find_of(&browser, &front).open);
    let field = browser
        .handle
        .update(cx, |view, _, cx| view.find_input.read(cx).text().to_owned())
        .expect("open");
    assert!(
        field.is_empty(),
        "the field still shows the front tab's find"
    );
}

#[gpui::test]
fn a_blank_little_ardia_opens_with_its_search_bar_focused_and_escape_closes_it(
    cx: &mut TestAppContext,
) {
    cx.update(crate::bind_global_keybindings);
    let host = MockUiHost::fresh();
    let id = host
        .open_window(WindowKind::LittleArdia, None)
        .expect("a blank little window");
    let shared: Arc<dyn UiHost> = host.clone();
    let handle = cx
        .update(|cx| {
            open_little_ardia_window(
                shared,
                OpenWindowTarget {
                    window_id: id.clone(),
                    ..OpenWindowTarget::default()
                },
                cx,
            )
        })
        .expect("little ardia opens")
        .downcast::<LittleArdiaWindowView>()
        .expect("a little ardia window");
    handle
        .update(cx, |_, window, _| window.activate_window())
        .expect("open");
    cx.run_until_parked();
    let (panel_open, input_focused) = handle
        .update(cx, |view, window, cx| {
            (
                view.panel().is_open(),
                view.panel().input.focus_handle(cx).is_focused(window),
            )
        })
        .expect("open");
    assert!(panel_open, "blank Little Ardia opens its search bar");
    assert!(
        input_focused,
        "blank Little Ardia focuses its search bar on open"
    );
    cx.simulate_keystrokes(handle.into(), "hello");
    cx.run_until_parked();
    let typed = handle
        .update(cx, |view, _, cx| {
            view.panel().input.read(cx).text().to_owned()
        })
        .expect("open");
    assert_eq!(typed, "hello");
    cx.simulate_keystrokes(handle.into(), "escape");
    cx.run_until_parked();
    assert!(
        host.store().snapshot().window(id.as_str()).is_none(),
        "Escape closes a blank Little Ardia window"
    );
}

#[gpui::test]
fn link_loaded_and_reopened_little_ardia_windows_keep_search_closed(cx: &mut TestAppContext) {
    let host = MockUiHost::fresh();
    let link_id = host
        .open_window(WindowKind::LittleArdia, None)
        .expect("blank little window for link");
    let link_tab = host
        .store()
        .snapshot()
        .active_tab(link_id.as_str())
        .expect("tab")
        .id
        .clone();
    let shared: Arc<dyn UiHost> = host.clone();
    let handle = cx
        .update(|cx| {
            open_little_ardia_window(
                shared,
                OpenWindowTarget {
                    window_id: link_id,
                    ..OpenWindowTarget::default()
                },
                cx,
            )
        })
        .expect("little ardia opens")
        .downcast::<LittleArdiaWindowView>()
        .expect("a little ardia window");
    cx.run_until_parked();
    assert!(
        handle
            .update(cx, |view, _, _| view.panel().is_open())
            .expect("open")
    );
    host.dispatch(Action::UpdatePage {
        tab: link_tab,
        update: ardia_state::PageUpdate {
            url: Some("https://clicked.example/".into()),
            ..ardia_state::PageUpdate::default()
        },
    });
    cx.run_until_parked();
    assert!(
        !handle
            .update(cx, |view, _, _| view.panel().is_open())
            .expect("open"),
        "assigning a URL to a blank Little Ardia closes its auto-opened search bar"
    );

    let saved_id = host
        .open_window(WindowKind::LittleArdia, Some("https://restored.example/"))
        .expect("saved little window");
    host.dispatch(Action::CloseWindow { window: saved_id });
    host.dispatch(Action::ReopenClosed { window: None });
    let state = host.store().snapshot();
    let reopened = state
        .windows
        .values()
        .find(|w| {
            w.kind == WindowKind::LittleArdia
                && state
                    .active_tab(w.id.as_str())
                    .is_some_and(|t| t.url == "https://restored.example/")
        })
        .expect("reopened little window");
    assert!(
        !reopened.chrome.command_bar.open,
        "reopening a closed Little Ardia with a URL keeps search closed"
    );
}

#[gpui::test]
fn little_ardia_escape_stays_open_in_window_fullscreen(cx: &mut TestAppContext) {
    cx.update(crate::bind_global_keybindings);
    let host = MockUiHost::fresh();
    let id = host
        .open_window(WindowKind::LittleArdia, Some("https://full.example/"))
        .expect("little window");
    host.dispatch(Action::SetFullScreen {
        window: id.clone(),
        on: true,
        display: None,
    });
    let shared: Arc<dyn UiHost> = host.clone();
    let handle = cx
        .update(|cx| {
            open_little_ardia_window(
                shared,
                OpenWindowTarget {
                    window_id: id.clone(),
                    ..OpenWindowTarget::default()
                },
                cx,
            )
        })
        .expect("little ardia opens")
        .downcast::<LittleArdiaWindowView>()
        .expect("a little ardia window");
    handle
        .update(cx, |_, window, _| window.activate_window())
        .expect("open");
    cx.run_until_parked();
    cx.simulate_keystrokes(handle.into(), "escape");
    cx.run_until_parked();
    assert!(
        host.store().snapshot().window(id.as_str()).is_some(),
        "Escape does not close a window-fullscreen Little Ardia"
    );
}

#[gpui::test]
#[cfg(not(target_os = "macos"))]
fn ctrl_comma_opens_settings_and_ctrl_t_opens_the_command_bar_on_windows_and_linux(
    cx: &mut TestAppContext,
) {
    use crate::host::UtilityWindowKind;
    use crate::mock::HostCall;
    let browser = Browser::open(cx);
    browser.host.take_calls();
    cx.simulate_keystrokes(browser.handle.into(), "ctrl-,");
    cx.run_until_parked();
    let settings_calls = browser
        .host
        .take_calls()
        .into_iter()
        .filter(|call| matches!(call, HostCall::Utility(UtilityWindowKind::Settings)))
        .count();
    assert_eq!(settings_calls, 1, "Ctrl+, opens Settings");
    assert!(!browser.view(cx, |view| view.panel().is_open()));
    cx.simulate_keystrokes(browser.handle.into(), "ctrl-t");
    cx.run_until_parked();
    assert!(
        browser.view(cx, |view| view.panel().is_open()),
        "Ctrl+T opens the command bar for a new tab"
    );
}

#[gpui::test]
#[cfg(not(target_os = "macos"))]
fn ctrl_n_from_the_command_bar_opens_a_new_window_on_windows_and_linux(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let before = browser.state().window_order.len();
    cx.simulate_keystrokes(browser.handle.into(), "ctrl-l");
    cx.run_until_parked();
    assert!(browser.view(cx, |view| view.panel().is_open()));
    cx.simulate_keystrokes(browser.handle.into(), "ctrl-n");
    cx.run_until_parked();
    assert_eq!(
        browser.state().window_order.len(),
        before + 1,
        "Ctrl+N opens a new window, as in other browsers on Windows and Linux"
    );
}

#[gpui::test]
#[cfg(not(target_os = "macos"))]
fn the_ctrl_tab_switcher_stays_open_through_shift_and_commits_when_ctrl_goes_up(
    cx: &mut TestAppContext,
) {
    let browser = Browser::open(cx);
    browser.act(
        cx,
        Action::UpdateSettings {
            patch: ardia_state::settings::SettingsPatch::new().set("tabSwitcherOrder", "inOrder"),
            from_sync: false,
        },
    );
    let first = browser.active();
    for i in 0..3 {
        browser.new_tab(cx, &format!("https://switch{i}.example/"));
    }
    browser.act(cx, Action::ActivateTab { tab: first.clone() });
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_modifiers_change(Modifiers::control());
    cx.simulate_keystrokes(browser.handle.into(), "ctrl-tab");
    cx.run_until_parked();
    let window = browser.window.as_str().to_owned();
    assert!(crate::sidebar::tab_switcher::is_open(&window));
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_modifiers_change(Modifiers {
        control: true,
        shift: true,
        ..Modifiers::none()
    });
    visual.run_until_parked();
    assert!(
        crate::sidebar::tab_switcher::is_open(&window),
        "Shift with Ctrl still held keeps the switcher open"
    );
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_modifiers_change(Modifiers::none());
    visual.run_until_parked();
    assert!(
        !crate::sidebar::tab_switcher::is_open(&window),
        "releasing Ctrl takes the pick"
    );
    assert_ne!(browser.active(), first, "the picked tab is shown");
}
