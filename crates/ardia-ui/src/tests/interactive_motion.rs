use ardia_state::{Action, ProfileId};
use gpui::{Modifiers, TestAppContext, VisualTestContext, point, px};

use super::support::Browser;

fn with_work_profile(cx: &mut TestAppContext) -> (Browser, ProfileId, ProfileId) {
    let browser = Browser::open(cx);
    let home = browser
        .state()
        .window(browser.window.as_str())
        .expect("window")
        .profile_id
        .clone();
    browser.new_tab(cx, "https://home.test/");
    browser.act(
        cx,
        Action::CreateProfile {
            name: "Work".into(),
            color: Some(ardia_theme::ProfileColor::Green),
            icon: None,
        },
    );
    let work = browser
        .state()
        .profile_order
        .iter()
        .find(|p| **p != home)
        .cloned()
        .expect("the work profile");
    browser.redraw(cx);
    browser.settle_rows(cx);
    (browser, home, work)
}

fn end_input_hold(browser: &Browser, cx: &mut TestAppContext) {
    browser
        .handle
        .update(cx, |_, window, _| window.end_interactive_motion())
        .expect("open");
}

fn holds_interactive_motion(browser: &Browser, cx: &mut TestAppContext) -> bool {
    browser
        .handle
        .update(cx, |_, window, _| window.holds_interactive_motion())
        .expect("open")
}

#[gpui::test]
fn a_profile_switch_from_the_keyboard_slides_on_interactive_frames(cx: &mut TestAppContext) {
    let (browser, _, work) = with_work_profile(cx);
    end_input_hold(&browser, cx);
    browser.act(
        cx,
        Action::SwitchProfile {
            window: browser.window.clone(),
            profile: work,
        },
    );
    browser.redraw(cx);
    assert!(
        holds_interactive_motion(&browser, cx),
        "the profile slide and the sidebar page it follows draw past the power caps"
    );
}

#[gpui::test]
fn a_released_partial_sidebar_swipe_settles_on_interactive_frames(cx: &mut TestAppContext) {
    let (browser, home, _) = with_work_profile(cx);
    let at = browser.bounds(cx, "sidebar").expect("the sidebar").center();
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    let swipe = |dx: f32, phase, step: u64| gpui::ScrollEvent {
        position: at,
        delta: gpui::ScrollDelta::Pixels(point(px(dx), px(0.))),
        gesture_phase: phase,
        modifiers: Modifiers::none(),
        timestamp: Some(std::time::Duration::from_millis(200 * step)),
        ..gpui::ScrollEvent::default()
    };
    visual.simulate_mouse_move(at, None, Modifiers::none());
    visual.simulate_event(swipe(0.0, gpui::ScrollPhase::Began, 1));
    for step in 2..5 {
        visual.simulate_event(swipe(-20.0, gpui::ScrollPhase::Changed, step));
    }
    visual.simulate_event(swipe(0.0, gpui::ScrollPhase::Ended, 5));
    visual.run_until_parked();
    assert_eq!(
        browser
            .state()
            .window(browser.window.as_str())
            .expect("window")
            .profile_id,
        home,
        "a slow partial swipe springs back to the page it started on"
    );
    let window = browser.window.as_str().to_owned();
    assert!(
        crate::sidebar::pager::with_pager(&window, |pager| pager.animating()),
        "the released swipe springs back"
    );
    end_input_hold(&browser, cx);
    browser.redraw(cx);
    assert!(
        holds_interactive_motion(&browser, cx),
        "the pager's spring after a released swipe draws past the power caps"
    );
}

#[gpui::test]
fn dock_slide_clips_the_native_page_without_resizing_it_each_frame(cx: &mut TestAppContext) {
    use crate::sidebar::motion_clock;
    use ardia_state::model::SidebarSide;
    use std::time::Duration;

    struct RestoreClock;
    impl Drop for RestoreClock {
        fn drop(&mut self) {
            motion_clock::run_freely();
        }
    }

    motion_clock::step_by_hand();
    let _clock = RestoreClock;
    for side in [SidebarSide::Left, SidebarSide::Right] {
        let browser = Browser::open(cx);
        browser.act(
            cx,
            Action::UpdateSettings {
                patch: ardia_state::settings::SettingsPatch::new().set("sidebarSide", side),
                from_sync: false,
            },
        );
        browser.host.set_native_views(
            browser.active(),
            Some(ardia_engine::NativeViewHandle(
                0x4400_0100 as *mut std::ffi::c_void,
            )),
            None,
        );
        let render = |cx: &mut TestAppContext| {
            browser.redraw(cx);
            browser
                .handle
                .update(cx, |_, window, _| {
                    let scene = window.rendered_scene().flatten_groups();
                    let page = scene.attached_native_views().next().expect("native page");
                    (
                        page.layout_size.width.0,
                        page.bounds
                            .intersect(&page.content_mask.bounds)
                            .size
                            .width
                            .0,
                    )
                })
                .expect("open")
        };
        let toggle = |cx: &mut TestAppContext| {
            browser.act(
                cx,
                Action::ToggleSidebar {
                    window: browser.window.clone(),
                },
            );
        };
        let docked = render(cx);
        assert_eq!(docked.0, docked.1);
        toggle(cx);
        let expanded = render(cx).0;
        let mut last_visible = docked.1;
        for _ in 0..3 {
            motion_clock::advance(Duration::from_millis(28));
            let (width, visible) = render(cx);
            assert!(visible > last_visible);
            assert_eq!(width, expanded, "the outgoing slide changed its viewport");
            assert!(visible < width);
            last_visible = visible;
        }
        let page = browser.bounds(cx, "page").expect("page clip");
        let (covered, exposed) = if side == SidebarSide::Left {
            (page.left() - px(5.0), page.left() + px(5.0))
        } else {
            (page.right() + px(5.0), page.right() - px(5.0))
        };
        assert!(
            cx.hit_test_native_view(browser.handle.into(), point(covered, page.center().y))
                .is_none()
        );
        assert!(
            cx.hit_test_native_view(browser.handle.into(), point(exposed, page.center().y))
                .is_some()
        );
        let corner = if side == SidebarSide::Left {
            page.left() + px(1.0)
        } else {
            page.right() - px(1.0)
        };
        assert!(
            cx.hit_test_native_view(
                browser.handle.into(),
                point(corner, page.bottom() - px(1.0))
            )
            .is_none()
        );
        toggle(cx);
        assert_eq!(render(cx), (expanded, last_visible));
        motion_clock::advance(Duration::from_millis(90));
        let (width, visible) = render(cx);
        assert_eq!(width, expanded, "the reversal changed its viewport early");
        assert!(visible < last_visible);
        motion_clock::advance(Duration::from_millis(200));
        assert_eq!(render(cx), docked);
        toggle(cx);
        motion_clock::advance(Duration::from_millis(200));
        assert_eq!(render(cx), (expanded, expanded));
        browser
            .handle
            .update(cx, |_, window, _| window.remove_window())
            .expect("open");
    }
}

#[gpui::test]
fn dock_slide_keeps_split_viewports_stable_and_follows_live_window_resize(cx: &mut TestAppContext) {
    use crate::sidebar::motion_clock;
    use ardia_state::model::Orientation;
    use std::time::Duration;

    struct RestoreClock;
    impl Drop for RestoreClock {
        fn drop(&mut self) {
            motion_clock::run_freely();
        }
    }
    motion_clock::step_by_hand();
    let _clock = RestoreClock;
    let browser = Browser::open(cx);
    let first = browser.active();
    let second = browser.new_tab(cx, "https://second.test/");
    for (i, tab) in [first.clone(), second.clone()].into_iter().enumerate() {
        browser.host.set_native_views(
            tab,
            Some(ardia_engine::NativeViewHandle(
                (0x4400_0300 + i * 32) as *mut std::ffi::c_void,
            )),
            None,
        );
    }
    browser.act(
        cx,
        Action::SplitTabs {
            tabs: vec![first, second],
            orientation: Orientation::Horizontal,
        },
    );
    let visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_resize(gpui::size(px(1150.0), px(820.0)));
    visual.simulate_scale_factor_change(1.5);
    let widths = |cx: &mut TestAppContext| {
        browser.redraw(cx);
        browser
            .handle
            .update(cx, |_, window, _| {
                let scene = window.rendered_scene().flatten_groups();
                scene
                    .attached_native_views()
                    .map(|page| page.layout_size.width.0)
                    .collect::<Vec<_>>()
            })
            .expect("open")
    };
    let toggle = |cx: &mut TestAppContext| {
        browser.act(
            cx,
            Action::ToggleSidebar {
                window: browser.window.clone(),
            },
        );
    };
    let docked = widths(cx);
    assert_eq!(docked.len(), 2);
    toggle(cx);
    let expanded = widths(cx);
    assert!(expanded.iter().zip(&docked).all(|(full, dock)| full > dock));
    motion_clock::advance(Duration::from_millis(55));
    assert_eq!(widths(cx), expanded);
    visual.simulate_resize(gpui::size(px(1030.0), px(730.0)));
    let resized = widths(cx);
    assert!(resized.iter().zip(&expanded).all(|(new, old)| new < old));
    motion_clock::advance(Duration::from_millis(55));
    assert_eq!(widths(cx), resized);
    motion_clock::advance(Duration::from_millis(150));
    assert_eq!(widths(cx), resized);
    toggle(cx);
    motion_clock::advance(Duration::from_millis(55));
    assert_eq!(widths(cx), resized);
    motion_clock::advance(Duration::from_millis(200));
    assert!(
        widths(cx)
            .iter()
            .zip(&resized)
            .all(|(dock, full)| dock < full)
    );
}
