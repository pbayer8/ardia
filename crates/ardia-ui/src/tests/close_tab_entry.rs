use ardia_state::Action;
use ardia_state::windows::Popover;
use gpui::{TestAppContext, VisualTestContext, point, px};

use super::support::Browser;

struct Sharing {
    dir: std::path::PathBuf,
    on: Option<ardia_telemetry::consent::Consent>,
    _scope: ardia_telemetry::scope::Entered,
}

fn sharing_on(tag: &str) -> Sharing {
    let scope = ardia_telemetry::scope::isolated();
    let dir = std::env::temp_dir().join(format!("ardia-ui-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    std::fs::write(
        dir.join("telemetry.json"),
        serde_json::json!({"version": 2, "sharing": true, "installId": "11111111-2222-4333-8444-555555555558", "decidedAt": 1, "askDoneAt": 1, "epoch": tag}).to_string(),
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
        io_dir: None,
    });
    let on = ardia_telemetry::consent_now();
    assert!(on.is_some(), "sharing is on for this test");
    Sharing {
        dir,
        on,
        _scope: scope,
    }
}

fn taken(sharing: &Sharing, field: &str) -> u64 {
    ardia_telemetry::counts::take(sharing.on.as_ref())
        .get(field)
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0)
}

#[gpui::test]
fn closing_the_last_tab_counts_the_menu_and_the_keyboard_apart(cx: &mut TestAppContext) {
    let sharing = sharing_on("close-tab-entry");
    let browser = Browser::open(cx);
    browser.act(
        cx,
        Action::UpdateSettings {
            patch: ardia_state::settings::SettingsPatch::new().set("newTabOpens", "commandBar"),
            from_sync: false,
        },
    );
    let tab = browser.active();
    assert!(
        browser.state().leaves_empty_window(&tab),
        "the only tab keeps its window"
    );
    browser.act(
        cx,
        Action::SetPopover {
            window: browser.window.clone(),
            popover: Some(Popover::Custom("command:closeTab".into())),
        },
    );
    let counts = ardia_telemetry::counts::take(sharing.on.as_ref());
    let field = |name: &str| {
        counts
            .get(name)
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0)
    };
    assert_eq!(field("close_tab_menu_kept_window"), 1, "{counts:?}");
    assert_eq!(field("close_tab_key_kept_window"), 0);
    let next = browser.new_tab(cx, "https://two.example/");
    for other in browser.state().view_tabs(browser.window.as_str(), None) {
        if other.id != next {
            browser.act(
                cx,
                Action::CloseTabs {
                    tabs: vec![other.id.clone()],
                    last_closes_window: false,
                },
            );
        }
    }
    assert!(browser.state().leaves_empty_window(&next));
    browser.keys(cx, "cmd-w");
    assert_eq!(taken(&sharing, "close_tab_key_kept_window"), 1);
    assert!(!crate::window::commands::from_menu());
    ardia_telemetry::client::stop();
    let _ = std::fs::remove_dir_all(&sharing.dir);
}

#[gpui::test]
fn the_selected_row_pill_counts_each_showing_and_each_press(cx: &mut TestAppContext) {
    let sharing = sharing_on("selected-pill");
    let browser = Browser::open(cx);
    let tabs: Vec<ardia_state::TabId> = (0..40)
        .map(|i| browser.new_tab(cx, &format!("https://long{i}.test/page")))
        .collect();
    browser.act(
        cx,
        Action::ActivateTab {
            tab: tabs[39].clone(),
        },
    );
    browser.redraw(cx);
    browser.settle_rows(cx);
    let list = browser.bounds(cx, "sidebar-list").expect("the list");
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    for _ in 0..4 {
        visual.simulate_event(gpui::ScrollEvent {
            position: list.center(),
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(1500.))),
            ..Default::default()
        });
        visual.run_until_parked();
    }
    std::thread::sleep(std::time::Duration::from_millis(
        crate::sidebar::selected_pill::SETTLE_MS + 50,
    ));
    browser.redraw(cx);
    assert!(
        browser.bounds(cx, "selected-row-pill").is_some(),
        "the pill shows"
    );
    browser.click(cx, "selected-row-pill");
    let counts = ardia_telemetry::counts::take(sharing.on.as_ref());
    let field = |name: &str| {
        counts
            .get(name)
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0)
    };
    assert_eq!(field("selected_row_pill_shows"), 1, "{counts:?}");
    assert_eq!(field("selected_row_pill_presses"), 1);
    ardia_telemetry::client::stop();
    let _ = std::fs::remove_dir_all(&sharing.dir);
}
