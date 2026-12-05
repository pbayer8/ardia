use ardia_engine::PageFrame;
use ardia_state::{Action, TabId};
use gpui::{AppContext as _, NativeViewId, TestAppContext};

use super::support::Browser;
use crate::host::UiHost;
use crate::window::switch_hold::{SWITCH_ACTIVATE_AFTER, SWITCH_HOLD_MAX};

fn handle_of(raw: usize) -> ardia_engine::NativeViewHandle {
    ardia_engine::NativeViewHandle(raw as *mut std::ffi::c_void)
}

fn cold(mark: u64) -> Option<PageFrame> {
    Some(PageFrame {
        mark,
        widget_hidden: true,
    })
}

fn drawn(mark: u64) -> Option<PageFrame> {
    Some(PageFrame {
        mark,
        widget_hidden: false,
    })
}

fn view_id(browser: &Browser, cx: &mut TestAppContext, tab: &TabId) -> NativeViewId {
    browser
        .handle
        .update(cx, |view, window, cx| {
            let me = window.window_handle().window_id();
            view.natives.view_of(tab, me, cx).map(|view| view.id())
        })
        .expect("open")
        .expect("the tab's page is attached")
}

fn painted(browser: &Browser, cx: &mut TestAppContext) -> Vec<(NativeViewId, f32)> {
    cx.update_window(browser.handle.into(), |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        window
            .rendered_scene()
            .attached_native_views()
            .map(|view| (view.id, view.opacity))
            .collect()
    })
    .expect("open")
}

fn two_pages(cx: &mut TestAppContext) -> (Browser, TabId, TabId) {
    crate::sidebar::motion_clock::step_by_hand();
    let browser = Browser::open(cx);
    let first = browser.new_tab(cx, "https://first.example/a");
    let second = browser.new_tab(cx, "https://second.example/b");
    browser
        .host
        .set_native_views(first.clone(), Some(handle_of(0x4100_0100)), None);
    browser
        .host
        .set_native_views(second.clone(), Some(handle_of(0x4100_0200)), None);
    browser.act(
        cx,
        Action::ActivateTab {
            tab: second.clone(),
        },
    );
    browser.redraw(cx);
    browser.act(cx, Action::ActivateTab { tab: first.clone() });
    browser.redraw(cx);
    (browser, first, second)
}

#[gpui::test]
fn switching_to_a_cold_page_keeps_the_outgoing_page_up_until_the_new_one_draws(
    cx: &mut TestAppContext,
) {
    let (browser, first, second) = two_pages(cx);
    let first_view = view_id(&browser, cx, &first);
    let second_view = view_id(&browser, cx, &second);
    browser.host.set_page_frame(second.clone(), cold(11));

    browser.act(
        cx,
        Action::ActivateTab {
            tab: second.clone(),
        },
    );
    assert_eq!(
        painted(&browser, cx),
        [(second_view, 0.0), (first_view, 1.0)],
        "the outgoing page stays up over the new one until the new one draws"
    );

    let page = browser.bounds(cx, "page").expect("the page slot");
    let middle = page.center();
    assert_eq!(
        cx.hit_test_native_view(browser.handle.into(), middle),
        None,
        "a click on the held page reaches neither the tab you left nor the hidden new one"
    );

    browser.host.set_page_frame(second.clone(), drawn(11));
    assert_eq!(
        painted(&browser, cx),
        [(second_view, 0.0), (first_view, 1.0)],
        "an unhidden page that hasn't drawn a new frame is still held"
    );

    browser.host.set_page_frame(second.clone(), drawn(12));
    assert_eq!(
        painted(&browser, cx),
        [(second_view, 1.0)],
        "the new page's first frame swaps it in, in the same frame"
    );
    assert_eq!(
        cx.hit_test_native_view(browser.handle.into(), middle),
        Some(second_view),
        "once swapped in, the new page takes clicks"
    );
    crate::sidebar::motion_clock::run_freely();
}

#[gpui::test]
fn a_page_that_never_draws_is_shown_once_the_hold_runs_out(cx: &mut TestAppContext) {
    let (browser, first, second) = two_pages(cx);
    let first_view = view_id(&browser, cx, &first);
    let second_view = view_id(&browser, cx, &second);
    browser.host.set_page_frame(second.clone(), cold(21));
    browser.act(
        cx,
        Action::ActivateTab {
            tab: second.clone(),
        },
    );
    assert_eq!(
        painted(&browser, cx),
        [(second_view, 0.0), (first_view, 1.0)]
    );
    crate::sidebar::motion_clock::advance(SWITCH_HOLD_MAX);
    assert_eq!(painted(&browser, cx), [(second_view, 1.0)]);
    crate::sidebar::motion_clock::run_freely();
}

#[gpui::test]
fn a_page_that_was_already_drawing_is_shown_at_once(cx: &mut TestAppContext) {
    let (browser, _, second) = two_pages(cx);
    let second_view = view_id(&browser, cx, &second);
    browser.host.set_page_frame(second.clone(), drawn(31));
    browser.act(
        cx,
        Action::ActivateTab {
            tab: second.clone(),
        },
    );
    assert_eq!(painted(&browser, cx), [(second_view, 1.0)]);
}

#[gpui::test]
fn a_link_status_bubble_leaves_with_its_tab(cx: &mut TestAppContext) {
    let (browser, first, second) = two_pages(cx);
    browser.host.set_page_overlay(
        first,
        crate::window::page_overlays::PageOverlay {
            status: Some("https://www.youtube.com/watch?v=aqz-KE-bpKQ".into()),
            ..Default::default()
        },
    );
    browser.redraw(cx);
    assert!(browser.bounds(cx, "status-bubble").is_some());
    browser.act(cx, Action::ActivateTab { tab: second });
    browser.redraw(cx);
    assert!(
        browser.bounds(cx, "status-bubble").is_none(),
        "the tab you left takes its link status with it"
    );
    crate::sidebar::motion_clock::run_freely();
}

#[gpui::test]
fn switching_to_a_cold_page_wakes_it_behind_the_outgoing_page_before_draw(cx: &mut TestAppContext) {
    let (browser, first, second) = two_pages(cx);
    let first_view = view_id(&browser, cx, &first);
    let second_view = view_id(&browser, cx, &second);
    let third = browser.new_tab(cx, "https://third.example/c");
    browser
        .host
        .set_native_views(third.clone(), Some(handle_of(0x4100_0300)), None);
    browser.act(cx, Action::ActivateTab { tab: first.clone() });
    browser.redraw(cx);
    let _ = cx.take_woken_native_views(browser.handle.into());

    browser.host.set_page_frame(second.clone(), cold(41));
    browser.act(
        cx,
        Action::ActivateTab {
            tab: second.clone(),
        },
    );
    assert_eq!(
        cx.take_woken_native_views(browser.handle.into()),
        vec![(second_view, first_view)],
        "a switch to a cold page wakes its native view behind the outgoing page before GPUI draws"
    );

    browser.host.set_page_frame(third.clone(), cold(42));
    browser.act(cx, Action::ActivateTab { tab: third.clone() });
    let third_view = view_id(&browser, cx, &third);
    assert_eq!(
        cx.take_woken_native_views(browser.handle.into()),
        vec![(third_view, first_view)],
        "a rapid second switch keeps waking behind the held outgoing page"
    );
    assert_eq!(
        painted(&browser, cx),
        [(third_view, 0.0), (first_view, 1.0)],
        "the skipped intermediate page is left out of the painted scene so it hides cleanly"
    );

    browser.host.set_page_frame(third.clone(), drawn(43));
    assert_eq!(painted(&browser, cx), [(third_view, 1.0)]);

    browser.host.set_page_frame(first.clone(), drawn(44));
    browser.act(cx, Action::ActivateTab { tab: first });
    assert_eq!(
        cx.take_woken_native_views(browser.handle.into()),
        Vec::new(),
        "an already-drawing page needs no switch hold or background wake"
    );
    crate::sidebar::motion_clock::run_freely();
}

#[gpui::test]
fn sync_store_applies_external_tab_switch_before_the_window_draws(cx: &mut TestAppContext) {
    let (browser, first, second) = two_pages(cx);
    let first_view = view_id(&browser, cx, &first);
    let second_view = view_id(&browser, cx, &second);
    let _ = cx.take_woken_native_views(browser.handle.into());

    browser.host.set_page_frame(second.clone(), cold(51));
    browser
        .host
        .store()
        .dispatch(Action::ActivateTab {
            tab: second.clone(),
        })
        .expect("activated");
    browser
        .handle
        .update(cx, |view, window, cx| view.sync_store(window, cx))
        .expect("open");
    assert_eq!(
        cx.take_woken_native_views(browser.handle.into()),
        vec![(second_view, first_view)],
        "sync_store wakes the switched-to page immediately without waiting for the async store task"
    );
    assert_eq!(
        painted(&browser, cx),
        [(second_view, 0.0), (first_view, 1.0)],
        "the first frame after sync_store already paints the new tab instead of a stale frame"
    );
    crate::sidebar::motion_clock::run_freely();
}

#[gpui::test]
fn window_title_waits_for_switch_hold_to_settle(cx: &mut TestAppContext) {
    let (browser, first, second) = two_pages(cx);
    browser.act(cx, Action::ActivateTab { tab: first });
    browser.redraw(cx);
    let mut visual = gpui::VisualTestContext::from_window(browser.handle.into(), cx);
    let before_title = visual.window_title();

    browser.host.set_page_frame(second.clone(), cold(61));
    browser.act(
        cx,
        Action::ActivateTab {
            tab: second.clone(),
        },
    );
    browser.redraw(cx);
    assert_eq!(
        visual.window_title(),
        before_title,
        "window title stays put while switch hold keeps the outgoing page on screen"
    );

    browser.host.set_page_frame(second, drawn(62));
    browser.redraw(cx);
    assert_ne!(
        visual.window_title(),
        before_title,
        "window title updates as soon as switch hold settles"
    );
    crate::sidebar::motion_clock::run_freely();
}

#[gpui::test]
fn a_refused_wake_releases_the_engine_switch_at_once_and_still_holds(cx: &mut TestAppContext) {
    let (browser, first, second) = two_pages(cx);
    let first_view = view_id(&browser, cx, &first);
    let second_view = view_id(&browser, cx, &second);
    browser.act(cx, Action::ActivateTab { tab: first.clone() });
    browser.redraw(cx);
    let _ = browser.host.take_finished_tab_switches();
    cx.set_refuses_native_view_wakes(browser.handle.into(), true);

    browser.host.set_page_frame(second.clone(), cold(71));
    browser.act(
        cx,
        Action::ActivateTab {
            tab: second.clone(),
        },
    );
    assert_eq!(
        browser.host.take_finished_tab_switches(),
        vec![(browser.window.clone(), second.clone())],
        "a page that couldn't be woken behind the outgoing one is shown by the engine at once, not after a timer"
    );
    assert_eq!(
        painted(&browser, cx),
        [(second_view, 0.0), (first_view, 1.0)],
        "the outgoing page stays up until the new one draws"
    );

    browser.host.set_page_frame(second.clone(), drawn(72));
    assert_eq!(painted(&browser, cx), [(second_view, 1.0)]);
    assert_eq!(
        browser.host.take_finished_tab_switches(),
        Vec::new(),
        "a hold releases the engine switch once"
    );
    cx.set_refuses_native_view_wakes(browser.handle.into(), false);
    crate::sidebar::motion_clock::run_freely();
}

#[gpui::test]
fn a_woken_page_that_has_not_drawn_releases_the_engine_switch_from_the_frame_at_its_deadline(
    cx: &mut TestAppContext,
) {
    let (browser, first, second) = two_pages(cx);
    let first_view = view_id(&browser, cx, &first);
    let second_view = view_id(&browser, cx, &second);
    browser.act(cx, Action::ActivateTab { tab: first.clone() });
    browser.redraw(cx);
    let _ = browser.host.take_finished_tab_switches();

    browser.host.set_page_frame(second.clone(), cold(81));
    browser.act(
        cx,
        Action::ActivateTab {
            tab: second.clone(),
        },
    );
    assert_eq!(
        cx.take_woken_native_views(browser.handle.into()),
        vec![(second_view, first_view)]
    );
    assert_eq!(
        painted(&browser, cx),
        [(second_view, 0.0), (first_view, 1.0)]
    );
    assert_eq!(
        browser.host.take_finished_tab_switches(),
        Vec::new(),
        "a woken page gets its chance to draw before the engine switches"
    );

    crate::sidebar::motion_clock::advance(SWITCH_ACTIVATE_AFTER);
    assert_eq!(
        painted(&browser, cx),
        [(second_view, 0.0), (first_view, 1.0)]
    );
    assert_eq!(
        browser.host.take_finished_tab_switches(),
        vec![(browser.window.clone(), second.clone())],
        "the first frame past the deadline releases the engine switch without waiting on a timer"
    );

    browser.host.set_page_frame(second.clone(), drawn(82));
    assert_eq!(painted(&browser, cx), [(second_view, 1.0)]);
    assert_eq!(browser.host.take_finished_tab_switches(), Vec::new());
    crate::sidebar::motion_clock::run_freely();
}

#[gpui::test]
fn closing_the_outgoing_page_during_a_hold_shows_and_releases_the_incoming_page(
    cx: &mut TestAppContext,
) {
    let (browser, first, second) = two_pages(cx);
    let second_view = view_id(&browser, cx, &second);
    browser.act(cx, Action::ActivateTab { tab: first.clone() });
    browser.redraw(cx);
    let _ = browser.host.take_finished_tab_switches();

    browser.host.set_page_frame(second.clone(), cold(91));
    browser.act(
        cx,
        Action::ActivateTab {
            tab: second.clone(),
        },
    );
    assert_eq!(browser.host.take_finished_tab_switches(), Vec::new());

    browser.act(
        cx,
        Action::CloseTabs {
            tabs: vec![first],
            last_closes_window: false,
        },
    );
    assert_eq!(
        painted(&browser, cx),
        [(second_view, 1.0)],
        "with the outgoing page gone the incoming page is shown at once"
    );
    assert_eq!(
        browser.host.take_finished_tab_switches(),
        vec![(browser.window.clone(), second.clone())],
        "and the engine is told to show it"
    );
    let second_title = browser
        .host
        .store()
        .snapshot()
        .tab(second.as_str())
        .map(|tab| tab.display_title());
    let mut visual = gpui::VisualTestContext::from_window(browser.handle.into(), cx);
    assert_eq!(
        visual.window_title(),
        second_title,
        "the title names the page on screen, not the closed one"
    );
    crate::sidebar::motion_clock::run_freely();
}

#[gpui::test]
fn sync_store_leaves_a_progress_tick_to_its_scoped_store_batch(cx: &mut TestAppContext) {
    let (browser, first, _second) = two_pages(cx);
    browser.act(cx, Action::ActivateTab { tab: first.clone() });
    browser.redraw(cx);
    let applied = |browser: &Browser, cx: &mut TestAppContext| {
        browser
            .handle
            .update(cx, |view, _, _| std::sync::Arc::clone(&view.state))
            .expect("open")
    };
    let before = applied(&browser, cx);

    browser
        .host
        .store()
        .dispatch(Action::UpdatePage {
            tab: first,
            update: ardia_state::PageUpdate {
                loading: Some(true),
                ..Default::default()
            },
        })
        .expect("updated");
    browser
        .handle
        .update(cx, |view, window, cx| view.sync_store(window, cx))
        .expect("open");
    assert!(
        std::sync::Arc::ptr_eq(&before, &applied(&browser, cx)),
        "a change that shows no other page waits for its own batch, keeping its topics and quiet flag"
    );

    cx.run_until_parked();
    assert!(!std::sync::Arc::ptr_eq(&before, &applied(&browser, cx)));
    crate::sidebar::motion_clock::run_freely();
}

#[gpui::test]
fn reselecting_a_woken_page_that_has_not_drawn_still_holds_the_outgoing_page(
    cx: &mut TestAppContext,
) {
    let (browser, first, second) = two_pages(cx);
    let first_view = view_id(&browser, cx, &first);
    let second_view = view_id(&browser, cx, &second);
    let third = browser.new_tab(cx, "https://third.example/c");
    browser
        .host
        .set_native_views(third.clone(), Some(handle_of(0x4100_0300)), None);
    browser.act(cx, Action::ActivateTab { tab: first.clone() });
    browser.redraw(cx);
    let _ = cx.take_woken_native_views(browser.handle.into());

    browser.host.set_page_frame(second.clone(), cold(101));
    browser.act(
        cx,
        Action::ActivateTab {
            tab: second.clone(),
        },
    );
    assert_eq!(
        cx.take_woken_native_views(browser.handle.into()),
        vec![(second_view, first_view)]
    );
    browser.host.set_page_frame(
        second.clone(),
        Some(PageFrame {
            mark: 101,
            widget_hidden: false,
        }),
    );

    browser.host.set_page_frame(third.clone(), drawn(102));
    browser.act(cx, Action::ActivateTab { tab: third.clone() });
    browser.redraw(cx);
    let third_view = view_id(&browser, cx, &third);

    browser.act(
        cx,
        Action::ActivateTab {
            tab: second.clone(),
        },
    );
    assert_eq!(
        painted(&browser, cx),
        [(second_view, 0.0), (third_view, 1.0)],
        "a woken page whose container is up but hasn't drawn is held like a cold one"
    );

    browser.host.set_page_frame(second.clone(), drawn(103));
    assert_eq!(painted(&browser, cx), [(second_view, 1.0)]);
    crate::sidebar::motion_clock::run_freely();
}
