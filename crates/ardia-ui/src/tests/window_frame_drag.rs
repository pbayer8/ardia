use std::sync::Arc;

use ardia_state::settings::SettingsPatch;
use ardia_state::windows::WindowKind;
use ardia_state::{Action, PageUpdate};
use gpui::{MouseButton, TestAppContext, VisualTestContext, WindowHandle, point, px};

use super::sharing::on as sharing_on;
use super::support::{Browser, CLICK_REACH};
use crate::little_ardia::LittleArdiaWindowView;
use crate::mock::MockUiHost;
use crate::{OpenWindowTarget, UiHost, open_little_ardia_window};

fn press_left(browser: &Browser, cx: &mut TestAppContext, at: gpui::Point<gpui::Pixels>) {
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_down(at, MouseButton::Left, gpui::Modifiers::none());
    visual.simulate_mouse_up(at, MouseButton::Left, gpui::Modifiers::none());
    visual.run_until_parked();
}

fn configure(browser: &Browser, cx: &mut TestAppContext, patch: SettingsPatch) {
    browser.act(
        cx,
        Action::UpdateSettings {
            patch,
            from_sync: false,
        },
    );
    browser.redraw(cx);
}

#[gpui::test]
fn pressing_any_eight_px_frame_edge_with_collapsed_sidebar_starts_a_window_drag(
    cx: &mut TestAppContext,
) {
    let sharing = sharing_on("frame-drag-collapsed-8px");
    let browser = Browser::open_with(cx, |host| {
        host.dispatch(Action::UpdateSettings {
            patch: SettingsPatch::new()
                .set("pageFrame", 8)
                .set("addressBar", "sidebar")
                .set("autoHideTabs", true),
            from_sync: false,
        });
    });
    let _tab = browser.new_tab(cx, "https://example.com");
    browser.redraw(cx);
    let _ = sharing.taken("window_drags_native");

    assert!(browser.bounds(cx, "sidebar").is_none());
    assert!(browser.bounds(cx, "toolbar").is_none());

    for selector in [
        "window-frame-drag-top",
        "window-frame-drag-bottom",
        "window-frame-drag-left",
        "window-frame-drag-right",
    ] {
        let bounds = browser
            .bounds(cx, selector)
            .unwrap_or_else(|| panic!("{selector} should be present with an 8px frame"));
        press_left(&browser, cx, bounds.center());
        assert_eq!(
            sharing.taken("window_drags_native"),
            1,
            "{selector} should start a native window drag"
        );
    }

    let card = browser
        .bounds(cx, "content-card")
        .expect("content-card is present");
    press_left(&browser, cx, card.center());
    assert_eq!(
        sharing.taken("window_drags_native"),
        0,
        "pressing inside the page card must not start a window drag"
    );
}

#[gpui::test]
fn docked_sidebar_header_outer_edge_drags_while_buttons_and_resize_handle_do_not(
    cx: &mut TestAppContext,
) {
    let sharing = sharing_on("frame-drag-docked-sidebar");
    let browser = Browser::open(cx);
    let _tab = browser.new_tab(cx, "https://example.com");
    configure(
        &browser,
        cx,
        SettingsPatch::new()
            .set("pageFrame", 8)
            .set("addressBar", "sidebar")
            .set("showSidebarButton", true),
    );
    let _ = sharing.taken("window_drags_native");

    let header = browser
        .bounds(cx, "sidebar-header")
        .expect("sidebar-header is present");
    assert_eq!(f32::from(header.origin.x), 0.0);
    press_left(
        &browser,
        cx,
        point(header.origin.x + px(4.0), header.origin.y + px(4.0)),
    );
    assert_eq!(
        sharing.taken("window_drags_native"),
        1,
        "pressing the outer 10px edge of sidebar-header should drag"
    );

    let top_frame = browser
        .bounds(cx, "window-frame-drag-top")
        .expect("top frame strip above card is present");
    press_left(&browser, cx, top_frame.center());
    assert_eq!(sharing.taken("window_drags_native"), 1);

    let resize = browser
        .bounds(cx, "sidebar-resize")
        .expect("sidebar-resize is present");
    press_left(&browser, cx, resize.center());
    assert_eq!(
        sharing.taken("window_drags_native"),
        0,
        "pressing the sidebar resize handle must not start a window drag"
    );

    let toggle = browser
        .bounds(cx, "arc-sidebar-toggle")
        .expect("arc-sidebar-toggle is present");
    press_left(&browser, cx, toggle.center());
    assert_eq!(
        sharing.taken("window_drags_native"),
        0,
        "pressing a header button must not start a window drag"
    );
}

fn double_click(browser: &Browser, cx: &mut TestAppContext, at: gpui::Point<gpui::Pixels>) {
    cx.executor().advance_clock(CLICK_REACH);
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    for click_count in [1, 2] {
        visual.simulate_event(gpui::MouseDownEvent {
            button: MouseButton::Left,
            position: at,
            modifiers: gpui::Modifiers::none(),
            click_count,
            first_mouse: false,
        });
        visual.simulate_event(gpui::MouseUpEvent {
            button: MouseButton::Left,
            position: at,
            modifiers: gpui::Modifiers::none(),
            click_count,
        });
    }
    visual.run_until_parked();
}

#[gpui::test]
fn double_clicking_any_frame_edge_moves_the_window_and_never_zooms(cx: &mut TestAppContext) {
    let sharing = sharing_on("frame-drag-double-click");
    let browser = Browser::open_with(cx, |host| {
        host.dispatch(Action::UpdateSettings {
            patch: SettingsPatch::new()
                .set("pageFrame", 8)
                .set("addressBar", "sidebar")
                .set("autoHideTabs", true),
            from_sync: false,
        });
    });
    let _tab = browser.new_tab(cx, "https://example.com");
    browser.redraw(cx);
    let _ = sharing.taken("window_drags_native");
    let zooms =
        VisualTestContext::from_window(browser.handle.into(), cx).titlebar_double_click_counter();

    for selector in [
        "window-frame-drag-top",
        "window-frame-drag-bottom",
        "window-frame-drag-left",
        "window-frame-drag-right",
    ] {
        let bounds = browser
            .bounds(cx, selector)
            .unwrap_or_else(|| panic!("{selector} should be present with an 8px frame"));
        let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
        visual.simulate_mouse_move(bounds.center(), None, gpui::Modifiers::none());
        assert_eq!(
            visual.window_control_under_mouse(),
            None,
            "{selector} must not be a native caption, whose double-click Windows turns into a zoom"
        );
        let before = zooms();
        double_click(&browser, cx, bounds.center());
        assert_eq!(
            zooms() - before,
            0,
            "double-clicking {selector} must not zoom the window"
        );
        assert_eq!(
            sharing.taken("window_drags_native"),
            2,
            "each press on {selector} hands the move to the system"
        );
    }
}

#[gpui::test]
fn borderless_and_page_fullscreen_remove_frame_drag_strips(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let tab = browser.new_tab(cx, "https://example.com");
    configure(&browser, cx, SettingsPatch::new().set("pageFrame", 0));
    assert!(browser.bounds(cx, "window-frame-drag-top").is_none());
    assert!(browser.bounds(cx, "window-frame-drag-bottom").is_none());

    configure(&browser, cx, SettingsPatch::new().set("pageFrame", 8));
    assert!(browser.bounds(cx, "window-frame-drag-top").is_some());

    browser.act(
        cx,
        Action::UpdatePage {
            tab,
            update: PageUpdate {
                fullscreen: Some(true),
                ..PageUpdate::default()
            },
        },
    );
    browser.redraw(cx);
    assert!(browser.bounds(cx, "window-frame-drag-top").is_none());
    assert!(browser.bounds(cx, "window-frame-drag-bottom").is_none());
    assert!(browser.bounds(cx, "window-frame-drag-left").is_none());
    assert!(browser.bounds(cx, "window-frame-drag-right").is_none());
}

fn open_little_ardia(cx: &mut TestAppContext) -> WindowHandle<LittleArdiaWindowView> {
    cx.update(crate::bind_global_keybindings);
    let host = MockUiHost::fresh();
    host.dispatch(Action::UpdateSettings {
        patch: SettingsPatch::new().set("pageFrame", 8),
        from_sync: false,
    });
    let id = host
        .open_window(WindowKind::LittleArdia, Some("https://example.com"))
        .expect("little ardia window");
    let shared: Arc<dyn UiHost> = host;
    let handle = cx
        .update(|cx| {
            open_little_ardia_window(
                shared,
                OpenWindowTarget {
                    window_id: id,
                    ..OpenWindowTarget::default()
                },
                cx,
            )
        })
        .expect("little ardia opens")
        .downcast::<LittleArdiaWindowView>()
        .expect("little ardia view");
    handle
        .update(cx, |_, window, _| window.activate_window())
        .expect("open");
    cx.run_until_parked();
    handle
}

#[gpui::test]
fn little_ardia_side_and_bottom_frame_edges_start_a_window_drag(cx: &mut TestAppContext) {
    let sharing = sharing_on("frame-drag-little-ardia");
    let handle = open_little_ardia(cx);
    let _ = sharing.taken("window_drags_native");

    for selector in [
        "window-frame-drag-bottom",
        "window-frame-drag-left",
        "window-frame-drag-right",
    ] {
        let mut visual = VisualTestContext::from_window(handle.into(), cx);
        let bounds = visual
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} should be present in Little Ardia"));
        visual.simulate_mouse_down(bounds.center(), MouseButton::Left, gpui::Modifiers::none());
        visual.simulate_mouse_up(bounds.center(), MouseButton::Left, gpui::Modifiers::none());
        visual.run_until_parked();
        assert_eq!(
            sharing.taken("window_drags_native"),
            1,
            "{selector} in Little Ardia should start a native window drag"
        );
    }
}

const SLOP_JITTER: f32 = 2.0;
const DRAG_TRAVEL: f32 = 40.0;

fn address_field(visual: &mut VisualTestContext) -> gpui::Bounds<gpui::Pixels> {
    visual.run_until_parked();
    let field = visual
        .debug_bounds("little-ardia-address")
        .expect("the address field is drawn");
    assert!(
        f32::from(field.size.width) > 3.0 * DRAG_TRAVEL,
        "the field is wide enough to keep the pointer on it while dragging: {field:?}"
    );
    field
}

fn bar_open(handle: &WindowHandle<LittleArdiaWindowView>, visual: &VisualTestContext) -> bool {
    handle
        .read_with(visual, |view, _| view.panel().is_open())
        .expect("open")
}

fn travel(visual: &mut VisualTestContext, from: gpui::Point<gpui::Pixels>, dx: f32) {
    visual.simulate_mouse_move(
        from + point(px(dx), px(0.0)),
        MouseButton::Left,
        gpui::Modifiers::none(),
    );
}

#[gpui::test]
fn dragging_little_ardias_address_field_moves_the_window_without_opening_the_bar(
    cx: &mut TestAppContext,
) {
    let sharing = sharing_on("frame-drag-little-address-drag");
    let handle = open_little_ardia(cx);
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let from = address_field(&mut visual).center();
    let _ = sharing.taken("window_drags_native");

    visual.simulate_mouse_down(from, MouseButton::Left, gpui::Modifiers::none());
    assert_eq!(
        sharing.taken("window_drags_native"),
        0,
        "a press alone must wait: a native move started on the press would swallow the click"
    );
    travel(&mut visual, from, DRAG_TRAVEL / 4.0);
    travel(&mut visual, from, DRAG_TRAVEL / 2.0);
    travel(&mut visual, from, DRAG_TRAVEL);
    visual.simulate_mouse_up(
        from + point(px(DRAG_TRAVEL), px(0.0)),
        MouseButton::Left,
        gpui::Modifiers::none(),
    );
    visual.run_until_parked();

    assert_eq!(
        sharing.taken("window_drags_native"),
        1,
        "moving the pointer past the slop with the button held starts one native window drag"
    );
    assert!(
        !bar_open(&handle, &visual),
        "a release that ends a drag is not a click on the address"
    );
}

#[gpui::test]
fn a_fast_drag_that_leaves_the_address_field_on_its_first_move_still_moves_the_window(
    cx: &mut TestAppContext,
) {
    let sharing = sharing_on("frame-drag-little-address-flick");
    let handle = open_little_ardia(cx);
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let field = address_field(&mut visual);
    let from = field.center();
    let _ = sharing.taken("window_drags_native");

    visual.simulate_mouse_down(from, MouseButton::Left, gpui::Modifiers::none());
    let below = from + point(px(0.0), field.size.height * 4.0);
    visual.simulate_mouse_move(below, MouseButton::Left, gpui::Modifiers::none());
    visual.simulate_mouse_move(
        below + point(px(DRAG_TRAVEL), px(0.0)),
        MouseButton::Left,
        gpui::Modifiers::none(),
    );
    visual.simulate_mouse_up(below, MouseButton::Left, gpui::Modifiers::none());
    visual.run_until_parked();

    assert_eq!(
        sharing.taken("window_drags_native"),
        1,
        "one native window drag, even though the pointer left the field at once"
    );
    assert!(
        !bar_open(&handle, &visual),
        "the release that ends the drag opens nothing"
    );
}

#[gpui::test]
fn a_click_on_little_ardias_address_with_a_couple_of_points_of_jitter_still_opens_the_bar(
    cx: &mut TestAppContext,
) {
    let sharing = sharing_on("frame-drag-little-address-click");
    let handle = open_little_ardia(cx);
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let from = address_field(&mut visual).center();
    let _ = sharing.taken("window_drags_native");

    visual.simulate_mouse_down(from, MouseButton::Left, gpui::Modifiers::none());
    travel(&mut visual, from, SLOP_JITTER);
    visual.simulate_mouse_up(
        from + point(px(SLOP_JITTER), px(0.0)),
        MouseButton::Left,
        gpui::Modifiers::none(),
    );
    visual.run_until_parked();

    assert_eq!(
        sharing.taken("window_drags_native"),
        0,
        "jitter inside the slop is still a click"
    );
    assert!(
        bar_open(&handle, &visual),
        "a click on the address opens the command bar from the field"
    );
}

#[gpui::test]
fn a_press_that_ended_just_off_the_address_does_not_lend_its_origin_to_the_next_press(
    cx: &mut TestAppContext,
) {
    let sharing = sharing_on("frame-drag-little-address-stale");
    let handle = open_little_ardia(cx);
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let field = address_field(&mut visual);
    let card = visual
        .debug_bounds("little-ardia-card")
        .expect("the page card is drawn");
    let _ = sharing.taken("window_drags_native");

    let on_edge = point(field.center().x, field.bottom() - px(1.0));
    let just_off = on_edge + point(px(0.0), px(SLOP_JITTER));
    visual.simulate_mouse_down(on_edge, MouseButton::Left, gpui::Modifiers::none());
    visual.simulate_mouse_move(just_off, MouseButton::Left, gpui::Modifiers::none());
    visual.simulate_mouse_up(just_off, MouseButton::Left, gpui::Modifiers::none());
    visual.run_until_parked();
    assert!(
        !bar_open(&handle, &visual),
        "a release outside the field is not a click on it"
    );

    let on_card = card.center();
    visual.simulate_mouse_down(on_card, MouseButton::Left, gpui::Modifiers::none());
    travel(&mut visual, on_card, 1.0);
    visual.simulate_mouse_up(
        on_card + point(px(1.0), px(0.0)),
        MouseButton::Left,
        gpui::Modifiers::none(),
    );
    visual.run_until_parked();

    assert_eq!(
        sharing.taken("window_drags_native"),
        0,
        "a press on the page measures from where it began, not from the earlier press on the address"
    );
}

#[gpui::test]
fn a_drag_that_began_off_the_address_or_lost_its_button_never_moves_little_ardia(
    cx: &mut TestAppContext,
) {
    let sharing = sharing_on("frame-drag-little-address-stray");
    let handle = open_little_ardia(cx);
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    let field = address_field(&mut visual);
    let card = visual
        .debug_bounds("little-ardia-card")
        .expect("the page card is drawn");
    let _ = sharing.taken("window_drags_native");

    let on_card = card.center();
    visual.simulate_mouse_down(on_card, MouseButton::Left, gpui::Modifiers::none());
    visual.simulate_mouse_move(field.center(), MouseButton::Left, gpui::Modifiers::none());
    visual.simulate_mouse_up(field.center(), MouseButton::Left, gpui::Modifiers::none());
    visual.run_until_parked();
    assert_eq!(
        sharing.taken("window_drags_native"),
        0,
        "a press on the page that moves over the address field is not a field drag"
    );

    let from = field.center();
    visual.simulate_mouse_down(from, MouseButton::Left, gpui::Modifiers::none());
    visual.simulate_mouse_move(
        from + point(px(DRAG_TRAVEL), px(0.0)),
        None,
        gpui::Modifiers::none(),
    );
    visual.simulate_mouse_up(from, MouseButton::Left, gpui::Modifiers::none());
    visual.run_until_parked();
    assert_eq!(
        sharing.taken("window_drags_native"),
        0,
        "pointer travel after the button came up is not a drag"
    );
}
