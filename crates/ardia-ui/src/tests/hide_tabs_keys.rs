use std::sync::Arc;

use ardia_state::shortcuts::{Platform, Shortcut};
use ardia_state::windows::WindowKind;
use gpui::{Modifiers, TestAppContext, VisualTestContext, WindowHandle};

use crate::mock::MockUiHost;
use crate::settings::SettingsWindowView;
use crate::{UiHost, bind_global_keybindings, open_settings_window};

struct Sharing {
    on: Option<ardia_telemetry::consent::Consent>,
    _scope: ardia_telemetry::scope::Entered,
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
        data_dir: dir,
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
    Sharing { on, _scope: scope }
}

fn taken(sharing: &Sharing) -> (u64, u64) {
    let counts = ardia_telemetry::counts::take(sharing.on.as_ref());
    let field = |name: &str| {
        counts
            .get(name)
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0)
    };
    (
        field("auto_hide_tabs_keys_changed"),
        field("auto_hide_tabs_keys_cleared"),
    )
}

fn settings(cx: &mut TestAppContext) -> (Arc<MockUiHost>, WindowHandle<SettingsWindowView>) {
    cx.update(bind_global_keybindings);
    let host = MockUiHost::fresh();
    host.open_window(WindowKind::Main, Some("https://example.com"))
        .expect("a main window");
    let shared: Arc<dyn UiHost> = host.clone();
    let handle = cx
        .update(|cx| open_settings_window(shared, cx))
        .expect("settings open")
        .downcast::<SettingsWindowView>()
        .expect("a settings window");
    cx.run_until_parked();
    (host, handle)
}

fn bounds_of(
    cx: &mut TestAppContext,
    handle: WindowHandle<SettingsWindowView>,
    selector: &'static str,
) -> Option<gpui::Bounds<gpui::Pixels>> {
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.run_until_parked();
    visual.debug_bounds(selector)
}

fn click(
    cx: &mut TestAppContext,
    handle: WindowHandle<SettingsWindowView>,
    selector: &'static str,
) {
    let at = bounds_of(cx, handle, selector)
        .unwrap_or_else(|| panic!("{selector} is on screen"))
        .center();
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.simulate_mouse_move(at, None, Modifiers::none());
    visual.simulate_click(at, Modifiers::none());
    visual.run_until_parked();
}

fn hover(
    cx: &mut TestAppContext,
    handle: WindowHandle<SettingsWindowView>,
    selector: &'static str,
) {
    let at = bounds_of(cx, handle, selector)
        .unwrap_or_else(|| panic!("{selector} is on screen"))
        .center();
    let mut visual = VisualTestContext::from_window(handle.into(), cx);
    visual.simulate_mouse_move(at, None, Modifiers::none());
    visual.run_until_parked();
}

fn hide_tabs_keys(host: &MockUiHost) -> Option<Shortcut> {
    host.store()
        .snapshot()
        .shortcut_map(Platform::current())
        .primary("toggleSidebar")
        .copied()
}

fn recording(cx: &mut TestAppContext, handle: WindowHandle<SettingsWindowView>) -> Option<String> {
    handle
        .read_with(cx, |view, _| view.recording().map(|s| s.to_string()))
        .expect("open")
}

#[gpui::test]
fn the_hide_tabs_field_in_tabs_records_clears_and_counts_like_the_old_row(cx: &mut TestAppContext) {
    let sharing = sharing_on("hide-tabs-keys");
    let (host, handle) = settings(cx);
    click(cx, handle, "settings-pane:Tabs");
    taken(&sharing);
    assert!(
        bounds_of(cx, handle, "tabs-shortcut:toggleSidebar").is_some(),
        "Settings › Tabs › Auto-hide tabs has the Hide Tabs shortcut field"
    );

    click(cx, handle, "tabs-shortcut:toggleSidebar");
    assert_eq!(recording(cx, handle).as_deref(), Some("toggleSidebar"));
    cx.simulate_keystrokes(
        handle.into(),
        &crate::tests::support::chord("cmd-alt-shift-u"),
    );
    cx.run_until_parked();
    assert_eq!(
        hide_tabs_keys(&host),
        Shortcut::parse_glyphs("⌥⇧⌘U"),
        "the recorded keys hide tabs"
    );
    assert_eq!(recording(cx, handle), None);
    assert_eq!(taken(&sharing), (1, 0), "a new shortcut counts as changed");

    click(cx, handle, "tabs-shortcut:toggleSidebar");
    cx.simulate_keystrokes(
        handle.into(),
        &crate::tests::support::chord("cmd-alt-shift-u"),
    );
    cx.run_until_parked();
    assert_eq!(
        taken(&sharing),
        (0, 0),
        "recording the keys it already has changes nothing"
    );

    hover(cx, handle, "tabs-shortcut:toggleSidebar");
    click(cx, handle, "tabs-shortcut-clear:toggleSidebar");
    assert_eq!(hide_tabs_keys(&host), None, "Remove Shortcut clears it");
    assert_eq!(taken(&sharing), (0, 1), "removing it counts as cleared");

    click(cx, handle, "settings-pane:Shortcuts");
    handle
        .update(cx, |view, window, cx| {
            view.handle(
                crate::msg::Msg::Recording(Some(gpui::SharedString::new_static("toggleSidebar"))),
                window,
                cx,
            )
        })
        .expect("open");
    cx.run_until_parked();
    assert_eq!(recording(cx, handle).as_deref(), Some("toggleSidebar"));
    cx.simulate_keystrokes(handle.into(), &crate::tests::support::chord("cmd-shift-u"));
    cx.run_until_parked();
    assert_eq!(hide_tabs_keys(&host), Shortcut::parse_glyphs("⇧⌘U"));
    assert_eq!(
        taken(&sharing),
        (0, 0),
        "only the field in Settings › Tabs counts, as in the old app"
    );
}

#[gpui::test]
fn the_auto_hide_row_warns_when_its_shortcut_is_taken(cx: &mut TestAppContext) {
    let (host, handle) = settings(cx);
    let taken = Shortcut::parse_glyphs("⌥⇧⌘U").expect("keys");
    for id in ["newTab", "toggleSidebar"] {
        host.dispatch(ardia_state::Action::SetShortcut {
            id: id.into(),
            shortcut: Some(taken),
        });
    }
    click(cx, handle, "settings-pane:Tabs");
    let description = handle
        .read_with(cx, |view, _| {
            crate::settings::panes::auto_hide_conflicts(view)
        })
        .expect("open");
    assert_eq!(
        description.as_deref(),
        Some("This shortcut conflicts with another shortcut: New Tab")
    );
}
