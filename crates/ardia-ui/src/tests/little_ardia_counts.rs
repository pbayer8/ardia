use std::sync::Arc;

use ardia_state::Action;
use ardia_state::TabId;
use ardia_state::windows::WindowKind;
use gpui::{TestAppContext, WindowHandle};

use crate::little_ardia::LittleArdiaWindowView;
use crate::mock::MockUiHost;
use crate::{OpenWindowTarget, UiHost, open_little_ardia_window};

struct Sharing {
    dir: std::path::PathBuf,
    on: Option<ardia_telemetry::consent::Consent>,
    _scope: ardia_telemetry::scope::Entered,
}

impl Drop for Sharing {
    fn drop(&mut self) {
        ardia_telemetry::client::stop();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn sharing_on(tag: &str) -> Sharing {
    let scope = ardia_telemetry::scope::isolated();
    let dir = std::env::temp_dir().join(format!("ardia-ui-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    std::fs::write(
        dir.join("telemetry.json"),
        serde_json::json!({"version": 2, "sharing": true, "installId": "11111111-2222-4333-8444-555555555559", "decidedAt": 1, "askDoneAt": 1, "epoch": tag}).to_string(),
    )
    .expect("doc");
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
    });
    let on = ardia_telemetry::consent_now();
    assert!(on.is_some(), "sharing is on for this test");
    Sharing {
        dir,
        on,
        _scope: scope,
    }
}

fn taken(sharing: &Sharing) -> impl Fn(&str) -> u64 {
    let counts = ardia_telemetry::counts::take(sharing.on.as_ref());
    move |field| {
        counts
            .get(field)
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0)
    }
}

fn little_ardia(
    cx: &mut TestAppContext,
    host: &Arc<MockUiHost>,
    page_view: bool,
) -> (WindowHandle<LittleArdiaWindowView>, TabId) {
    cx.update(crate::bind_global_keybindings);
    let id = host
        .open_window(WindowKind::LittleArdia, Some("https://news.example/story"))
        .expect("a little window");
    let tab = host
        .store()
        .snapshot()
        .active_tab(id.as_str())
        .map(|tab| tab.id.clone())
        .expect("a tab");
    if page_view {
        host.set_native_views(
            tab.clone(),
            Some(ardia_engine::NativeViewHandle(
                std::ptr::NonNull::<u8>::dangling().as_ptr().cast(),
            )),
            None,
        );
    }
    let shared: Arc<dyn UiHost> = host.clone();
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
        .expect("a little ardia window");
    handle
        .update(cx, |_, window, _| window.activate_window())
        .expect("open");
    cx.run_until_parked();
    (handle, tab)
}

#[gpui::test]
fn escape_with_nothing_focused_counts_an_unfocused_close(cx: &mut TestAppContext) {
    let sharing = sharing_on("little-escape-unfocused");
    let host = MockUiHost::fresh();
    let (handle, _) = little_ardia(cx, &host, false);
    let _ = ardia_telemetry::counts::take(sharing.on.as_ref());
    cx.simulate_keystrokes(handle.into(), "escape");
    cx.run_until_parked();
    let field = taken(&sharing);
    assert_eq!(field("little_ardia_escape_closes_unfocused"), 1);
    assert_eq!(field("little_ardia_escape_closes"), 0);
    assert_eq!(field("little_ardia_escape_closes_blank"), 0);
}

#[gpui::test]
fn copy_url_in_little_ardia_shows_a_toast_that_expires(cx: &mut TestAppContext) {
    let sharing = sharing_on("little-copy-url-toast");
    let host = MockUiHost::fresh();
    let (handle, _) = little_ardia(cx, &host, false);
    let window = handle
        .read_with(cx, |view, _| view.window_id().clone())
        .expect("open");
    let _ = ardia_telemetry::counts::take(sharing.on.as_ref());
    cx.simulate_keystrokes(handle.into(), &crate::tests::support::chord("shift-cmd-c"));
    cx.run_until_parked();
    let toasts = |host: &MockUiHost| {
        host.store()
            .snapshot()
            .window(window.as_str())
            .expect("window")
            .chrome
            .toasts
            .clone()
    };
    let shown = toasts(&host);
    assert_eq!(shown.len(), 1);
    let copied_id = shown[0].id;
    assert_eq!(shown[0].message, "Copied Current URL");
    assert_eq!(
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .as_deref(),
        Some("https://news.example/story")
    );
    let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
    visual.run_until_parked();
    let bounds = visual.debug_bounds("toasts").expect("toasts layer");
    let viewport = visual.update(|window, _| window.viewport_size());
    assert!(
        f32::from(bounds.top()) > f32::from(viewport.height) * 0.5,
        "toasts should anchor at the bottom of the card, got top={:?} in height={:?}",
        bounds.top(),
        viewport.height
    );
    assert_eq!(taken(&sharing)("little_ardia_url_copies"), 1);
    visual
        .executor()
        .advance_clock(std::time::Duration::from_millis(
            crate::popovers::toast::TOAST_MS as u64 + 1,
        ));
    visual.run_until_parked();
    assert!(
        handle
            .read_with(&visual, |view, _| view.toast_leaving_since(copied_id))
            .expect("open")
            .is_some()
    );
    visual
        .executor()
        .advance_clock(std::time::Duration::from_millis(
            crate::popovers::toast_motion::LEAVE_MS as u64 + 100,
        ));
    visual.run_until_parked();
    assert!(toasts(&host).is_empty());

    let reveal = format!("{}/tmp/report.pdf", crate::popovers::toast::REVEAL_ACTION);
    host.dispatch(Action::PushToast {
        window: window.clone(),
        toast: crate::popovers::toast::toast(
            "Saved report.pdf",
            ardia_state::windows::ToastKind::Info,
            Some(&reveal),
            ardia_state::store::now_ms(),
        ),
    });
    visual.run_until_parked();
    visual.simulate_keystrokes(&crate::tests::support::chord("shift-cmd-c"));
    visual.run_until_parked();
    assert_eq!(toasts(&host).len(), 2);
    let button = visual
        .debug_bounds("toast-action")
        .expect("the toast's button");
    host.take_calls();
    visual.simulate_click(button.center(), gpui::Modifiers::none());
    visual.run_until_parked();
    assert!(
        host.calls()
            .contains(&crate::mock::HostCall::Reveal("/tmp/report.pdf".into()))
    );
    assert_eq!(toasts(&host).len(), 1);
    assert_eq!(toasts(&host)[0].message, "Copied Current URL");
}

#[gpui::test]
fn little_ardia_toast_rearms_expiry_from_first_paint(cx: &mut TestAppContext) {
    let host = MockUiHost::fresh();
    let (handle, _) = little_ardia(cx, &host, false);
    let window = handle
        .read_with(cx, |view, _| view.window_id().clone())
        .expect("open");
    let created = ardia_state::store::now_ms() - 2_000;
    let delayed = crate::popovers::toast::toast(
        "Delayed toast",
        ardia_state::windows::ToastKind::Info,
        None,
        created,
    );
    let delayed_id = delayed.id;
    host.dispatch(Action::PushToast {
        window: window.clone(),
        toast: delayed,
    });
    let visual = gpui::VisualTestContext::from_window(handle.into(), cx);
    visual.run_until_parked();
    visual
        .executor()
        .advance_clock(std::time::Duration::from_millis(1_000));
    visual.run_until_parked();
    let live = host
        .store()
        .snapshot()
        .window(window.as_str())
        .expect("window")
        .chrome
        .toasts
        .iter()
        .any(|toast| toast.id == delayed_id);
    assert!(live, "first paint should rearm the full toast lifetime");
    visual
        .executor()
        .advance_clock(std::time::Duration::from_millis(
            crate::popovers::toast::TOAST_MS as u64,
        ));
    visual.run_until_parked();
    visual
        .executor()
        .advance_clock(std::time::Duration::from_millis(
            crate::popovers::toast_motion::LEAVE_MS as u64 + 100,
        ));
    visual.run_until_parked();
    assert!(
        host.store()
            .snapshot()
            .window(window.as_str())
            .expect("window")
            .chrome
            .toasts
            .is_empty()
    );
}

#[gpui::test]
fn escape_from_the_page_counts_a_page_close(cx: &mut TestAppContext) {
    let sharing = sharing_on("little-escape-page");
    let host = MockUiHost::fresh();
    let (handle, tab) = little_ardia(cx, &host, true);
    cx.simulate_keystrokes(handle.into(), &crate::tests::support::chord("cmd-l"));
    cx.run_until_parked();
    cx.simulate_keystrokes(handle.into(), "escape");
    cx.run_until_parked();
    let page_focused = handle
        .update(cx, |view, window, cx| {
            view.page_focus_handle(&tab, cx)
                .is_some_and(|handle| handle.is_focused(window))
        })
        .expect("open");
    assert!(
        page_focused,
        "closing the bar hands the keyboard to the page"
    );
    let _ = ardia_telemetry::counts::take(sharing.on.as_ref());
    cx.simulate_keystrokes(handle.into(), "escape");
    cx.run_until_parked();
    let field = taken(&sharing);
    assert_eq!(field("little_ardia_escape_closes"), 1);
    assert_eq!(field("little_ardia_escape_closes_unfocused"), 0);
}

#[gpui::test]
fn a_little_ardia_fitted_below_its_saved_size_is_counted(cx: &mut TestAppContext) {
    let sharing = sharing_on("little-fit-below-saved");
    let host = MockUiHost::fresh();
    let _ = little_ardia(cx, &host, false);
    assert_eq!(
        taken(&sharing)("little_ardia_fits_below_saved_size"),
        0,
        "the default size fits the screen"
    );
    host.store()
        .dispatch(Action::UpdateSettings {
            patch: ardia_state::settings::SettingsPatch::new()
                .set("littleArdiaSize", serde_json::json!([5000, 640])),
            from_sync: false,
        })
        .expect("saved size");
    let _ = little_ardia(cx, &host, false);
    assert_eq!(taken(&sharing)("little_ardia_fits_below_saved_size"), 1);
}

#[gpui::test]
fn a_press_on_the_bar_leaves_keyboard_focus_on_the_page(cx: &mut TestAppContext) {
    let host = MockUiHost::fresh();
    let (handle, tab) = little_ardia(cx, &host, true);
    cx.simulate_keystrokes(handle.into(), &crate::tests::support::chord("cmd-l"));
    cx.run_until_parked();
    cx.simulate_keystrokes(handle.into(), "escape");
    cx.run_until_parked();
    let page_focused = |cx: &mut TestAppContext| {
        handle
            .update(cx, |view, window, cx| {
                view.page_focus_handle(&tab, cx)
                    .is_some_and(|handle| handle.is_focused(window))
            })
            .expect("open")
    };
    assert!(page_focused(cx), "the page holds the keys before the press");
    let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
    visual.run_until_parked();
    let bar = visual
        .debug_bounds("little-ardia-bar")
        .expect("the bar is drawn");
    let address = visual
        .debug_bounds("little-ardia-address")
        .expect("the address is drawn");
    let at = gpui::point(address.center().x, bar.origin.y + gpui::px(2.));
    visual.simulate_mouse_down(at, gpui::MouseButton::Middle, gpui::Modifiers::none());
    visual.simulate_mouse_up(at, gpui::MouseButton::Middle, gpui::Modifiers::none());
    visual.run_until_parked();
    assert!(
        page_focused(cx),
        "a press on Little Ardia's bar keeps page keys and full screen requests working"
    );
}

struct SteppedClock;

impl SteppedClock {
    fn start() -> Self {
        crate::sidebar::motion_clock::step_by_hand();
        Self
    }

    fn settle(&self, visual: &mut gpui::VisualTestContext) {
        let step = std::time::Duration::from_millis(200);
        visual.update(|window, _| window.refresh());
        visual.run_until_parked();
        crate::sidebar::motion_clock::advance(step);
        visual.executor().advance_clock(step);
        visual.update(|window, _| window.refresh());
        visual.run_until_parked();
    }
}

impl Drop for SteppedClock {
    fn drop(&mut self) {
        crate::sidebar::motion_clock::run_freely();
    }
}

#[gpui::test]
fn clicking_the_address_drops_the_bar_down_from_the_field_as_the_old_little_ardia_did(
    cx: &mut TestAppContext,
) {
    let clock = SteppedClock::start();
    let sharing = sharing_on("little-address-bar");
    let host = MockUiHost::fresh();
    let (handle, tab) = little_ardia(cx, &host, true);
    let _ = ardia_telemetry::counts::take(sharing.on.as_ref());
    let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
    visual.run_until_parked();
    let field = visual
        .debug_bounds("little-ardia-address")
        .expect("the address field");
    visual.simulate_click(field.center(), gpui::Modifiers::none());
    visual.run_until_parked();
    clock.settle(&mut visual);
    let panel = visual
        .debug_bounds("command-panel")
        .expect("clicking the address opens the bar");
    let near = |a: gpui::Pixels, b: gpui::Pixels| (f32::from(a) - f32::from(b)).abs() < 0.5;
    assert!(
        near(panel.origin.x, field.origin.x) && near(panel.origin.y, field.origin.y),
        "the bar drops down from the field itself, not from the main window's toolbar: bar {panel:?}, field {field:?}"
    );
    let window_width = handle
        .update(&mut visual, |_, window, _| {
            f32::from(window.viewport_size().width)
        })
        .expect("open");
    let wanted = (f32::from(field.size.width) + crate::omnibox::frame::DROPDOWN_PAST_FIELD)
        .max(crate::omnibox::frame::DROPDOWN_MIN_WIDTH);
    let room = window_width - f32::from(field.origin.x) - crate::omnibox::frame::WINDOW_MARGIN;
    let expected_width = wanted.min(room);
    assert!(
        (f32::from(panel.size.width) - expected_width).abs() < 0.5,
        "width matches 0.2.49's min(max(350, field + 137), room): got {panel:?}, expected width {expected_width}"
    );
    let expected_height = crate::omnibox::view::DROPDOWN_ROW + 2.0 * crate::omnibox::view::HAIRLINE;
    assert!(
        (f32::from(panel.size.height) - expected_height).abs() < 0.5,
        "compact dropdown row height without a bottom row: got {panel:?}, expected height {expected_height}"
    );
    assert!(
        visual.debug_bounds("command-add").is_none(),
        "the dropdown has no Open a tab or file chip"
    );
    assert!(
        visual.debug_bounds("command-go").is_none(),
        "the dropdown has no Go button"
    );
    assert!(
        visual.debug_bounds("command-site-controls").is_none(),
        "Little Ardia omits the Site Controls button until it renders that popover"
    );
    assert_eq!(taken(&sharing)("little_ardia_address_bar_opens"), 1);

    let card = visual
        .debug_bounds("little-ardia-card")
        .expect("the page card");
    visual.simulate_click(
        gpui::point(card.center().x, card.bottom() - gpui::px(24.)),
        gpui::Modifiers::none(),
    );
    visual.run_until_parked();
    clock.settle(&mut visual);
    assert!(
        !handle
            .read_with(&visual, |view, _| view.panel().is_open())
            .expect("open"),
        "clicking outside the dropdown closes it"
    );
    assert!(
        visual.debug_bounds("command-panel").is_none(),
        "the closed dropdown leaves the screen after its exit motion"
    );
    let page_focused = handle
        .update(&mut visual, |view, window, cx| {
            view.page_focus_handle(&tab, cx)
                .is_some_and(|handle| handle.is_focused(window))
        })
        .expect("open");
    assert!(
        page_focused,
        "closing by clicking outside refocuses the page"
    );
}

#[gpui::test]
fn clicking_a_suggestion_in_little_ardias_dropdown_navigates_and_closes(cx: &mut TestAppContext) {
    let clock = SteppedClock::start();
    let host = MockUiHost::fresh();
    let (handle, tab) = little_ardia(cx, &host, true);
    let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
    visual.run_until_parked();
    let field = visual
        .debug_bounds("little-ardia-address")
        .expect("the address field");
    visual.simulate_click(field.center(), gpui::Modifiers::none());
    visual.run_until_parked();
    clock.settle(&mut visual);
    visual.simulate_input("docs.example");
    visual.run_until_parked();
    clock.settle(&mut visual);
    let row = visual
        .debug_bounds("suggestion-0")
        .expect("typing shows a suggestion row in the dropdown");
    visual.simulate_click(row.center(), gpui::Modifiers::none());
    visual.run_until_parked();
    assert!(
        !handle
            .read_with(&visual, |view, _| view.panel().is_open())
            .expect("open"),
        "picking a suggestion closes the dropdown"
    );
    let navigated = host.calls().into_iter().any(|call| {
        matches!(
            call,
            crate::mock::HostCall::Navigate { tab: target, input, .. }
                if target == tab && input.contains("docs.example")
        )
    });
    assert!(
        navigated,
        "picking a suggestion navigates Little Ardia's tab"
    );
}

const SUGGESTION_SELECTORS: [&str; 8] = [
    "suggestion-0",
    "suggestion-1",
    "suggestion-2",
    "suggestion-3",
    "suggestion-4",
    "suggestion-5",
    "suggestion-6",
    "suggestion-7",
];

#[gpui::test]
fn clicking_calc_and_command_rows_in_little_ardias_dropdown_uses_panel_outcomes(
    cx: &mut TestAppContext,
) {
    let clock = SteppedClock::start();
    let host = MockUiHost::fresh();
    let (handle, tab) = little_ardia(cx, &host, true);
    let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
    visual.run_until_parked();
    let field = visual
        .debug_bounds("little-ardia-address")
        .expect("the address field");
    visual.simulate_click(field.center(), gpui::Modifiers::none());
    visual.run_until_parked();
    clock.settle(&mut visual);
    visual.simulate_input("2+2");
    visual.run_until_parked();
    clock.settle(&mut visual);
    let calc_index = handle
        .read_with(&visual, |view, _| {
            view.panel().result.items.iter().position(|item| {
                matches!(
                    item,
                    ardia_state::omnibox::suggest::Suggestion::Calc { value, .. } if value == "4"
                )
            })
        })
        .expect("open")
        .expect("a calculator suggestion");
    let calc_row = visual
        .debug_bounds(SUGGESTION_SELECTORS[calc_index])
        .expect("calculator row");
    host.take_calls();
    visual.simulate_click(calc_row.center(), gpui::Modifiers::none());
    visual.run_until_parked();
    assert_eq!(
        visual
            .read_from_clipboard()
            .and_then(|item| item.text())
            .as_deref(),
        Some("4"),
        "clicking a calculator row copies its answer"
    );
    assert!(
        !host
            .calls()
            .into_iter()
            .any(|call| matches!(call, crate::mock::HostCall::Navigate { .. })),
        "clicking a calculator row does not navigate"
    );

    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    clock.settle(&mut visual);
    visual.simulate_click(field.center(), gpui::Modifiers::none());
    visual.run_until_parked();
    clock.settle(&mut visual);
    visual.simulate_input("reload");
    visual.run_until_parked();
    clock.settle(&mut visual);
    let action_index = handle
        .read_with(&visual, |view, _| {
            view.panel().result.items.iter().position(|item| {
                matches!(
                    item,
                    ardia_state::omnibox::suggest::Suggestion::Action { id, .. } if id == "reload"
                )
            })
        })
        .expect("open")
        .expect("a reload action suggestion");
    let action_row = visual
        .debug_bounds(SUGGESTION_SELECTORS[action_index])
        .expect("reload action row");
    host.take_calls();
    visual.simulate_click(action_row.center(), gpui::Modifiers::none());
    visual.run_until_parked();
    assert!(
        !handle
            .read_with(&visual, |view, _| view.panel().is_open())
            .expect("open"),
        "clicking a command row closes the dropdown"
    );
    let calls = host.calls();
    assert!(
        calls.contains(&crate::mock::HostCall::Reload { tab, hard: false }),
        "clicking a command row runs the command instead of searching: {calls:?}"
    );
    assert!(
        !calls
            .into_iter()
            .any(|call| matches!(call, crate::mock::HostCall::Navigate { .. })),
        "clicking a command row does not navigate"
    );
}

#[gpui::test]
fn little_ardia_toast_reflow_slides_upper_toast_down_on_stepped_clock(cx: &mut TestAppContext) {
    let _clock = SteppedClock::start();
    crate::sidebar::motion_clock::advance(std::time::Duration::from_secs(2));
    let host = MockUiHost::fresh();
    let (handle, _) = little_ardia(cx, &host, false);
    let window = handle
        .read_with(cx, |view, _| view.window_id().clone())
        .expect("open");
    let now_ms = crate::sidebar::motion_clock::now_ms();
    let first = crate::popovers::toast::toast(
        "First toast",
        ardia_state::windows::ToastKind::Info,
        None,
        now_ms,
    );
    let second = crate::popovers::toast::toast(
        "Second toast",
        ardia_state::windows::ToastKind::Info,
        None,
        now_ms,
    );
    let second_id = second.id;
    host.dispatch(Action::PushToast {
        window: window.clone(),
        toast: first,
    });
    host.dispatch(Action::PushToast {
        window: window.clone(),
        toast: second,
    });
    let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
    visual.update(|window, _| window.refresh());
    visual.run_until_parked();
    let upper_before = visual
        .debug_bounds("toast-slot:0")
        .expect("upper toast slot")
        .origin
        .y;
    let lower_before = visual
        .debug_bounds("toast-slot:1")
        .expect("lower toast slot")
        .origin
        .y;
    assert!(
        upper_before < lower_before,
        "first toast sits above second toast"
    );
    host.dispatch(Action::DismissToast {
        window,
        id: second_id,
    });
    visual.update(|window, _| window.refresh());
    visual.run_until_parked();
    let start_y = visual
        .debug_bounds("toast-slot:0")
        .expect("surviving toast slot at slide start")
        .origin
        .y;
    assert!(
        (start_y - upper_before).abs() < gpui::px(0.5),
        "surviving upper toast should start at its old position ({upper_before:?}), not jump to {start_y:?}"
    );
    crate::sidebar::motion_clock::advance(std::time::Duration::from_millis(100));
    visual.update(|window, _| window.refresh());
    visual.run_until_parked();
    let mid_y = visual
        .debug_bounds("toast-slot:0")
        .expect("surviving toast slot mid-slide")
        .origin
        .y;
    assert!(
        mid_y > upper_before && mid_y < lower_before,
        "surviving upper toast should slide down toward bottom ({upper_before:?} < {mid_y:?} < {lower_before:?})"
    );
    crate::sidebar::motion_clock::advance(std::time::Duration::from_millis(250));
    visual.update(|window, _| window.refresh());
    visual.run_until_parked();
    let settled_y = visual
        .debug_bounds("toast-slot:0")
        .expect("surviving toast slot settled")
        .origin
        .y;
    assert!(
        (settled_y - lower_before).abs() < gpui::px(0.5),
        "surviving upper toast should settle at bottom slot ({lower_before:?}), got {settled_y:?}"
    );
}

#[gpui::test]
fn little_ardia_hands_desktop_undo_and_redo_to_the_app(cx: &mut TestAppContext) {
    use crate::window::command_home::{CommandHome, home_of};
    let host = MockUiHost::fresh();
    let (handle, _) = little_ardia(cx, &host, false);
    let window = handle
        .read_with(cx, |view, _| view.window_id().clone())
        .expect("open");
    for id in ["std:undo:", "std:redo:"] {
        let runs_in_the_app = home_of(id) == Some(CommandHome::App);
        assert_eq!(crate::little_ardia::handles_command(id), runs_in_the_app);
        host.take_calls();
        let action = crate::keybindings::RunCommand::new(id.to_owned());
        handle
            .update(cx, |_, window, cx| {
                window.dispatch_action(Box::new(action), cx)
            })
            .expect("open");
        cx.run_until_parked();
        let forwarded = host.take_calls().into_iter().any(|call| {
            matches!(
                &call,
                crate::mock::HostCall::AppCommand { window: sent, command }
                    if sent == &window && command == id
            )
        });
        assert_eq!(forwarded, runs_in_the_app, "{id}");
    }
}

#[gpui::test]
fn little_ardia_runs_the_shortcuts_a_linux_page_hands_it_and_ignores_new_tab(
    cx: &mut TestAppContext,
) {
    let host = MockUiHost::fresh();
    let (handle, _) = little_ardia(cx, &host, false);
    let window = handle
        .read_with(cx, |view, _| view.window_id().clone())
        .expect("open");
    let run = |cx: &mut TestAppContext, id: &str| {
        let action = crate::keybindings::RunReservedCommand::new(id.to_owned());
        handle
            .update(cx, |_, window, cx| {
                window.dispatch_action(Box::new(action), cx)
            })
            .expect("open");
        cx.run_until_parked();
    };
    let before = host.calls().len();
    run(cx, "newTab");
    assert_eq!(
        host.calls().len(),
        before,
        "Little Ardia has no new tab, so Ctrl+T must stay with its page"
    );
    assert!(!crate::little_ardia::handles_command("newTab"));
    for id in ["openSettings", "closeTab"] {
        assert!(crate::little_ardia::handles_command(id), "{id}");
    }
    run(cx, "openSettings");
    assert!(host.calls().iter().any(|call| matches!(
        call,
        crate::mock::HostCall::Utility(crate::UtilityWindowKind::Settings)
    )));
    run(cx, "closeTab");
    assert!(host.calls().iter().any(
        |call| matches!(call, crate::mock::HostCall::CloseWindow(closed) if closed == &window)
    ));
}
