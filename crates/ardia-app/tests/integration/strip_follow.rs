use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use ardia_app::{AppCoordinator, CoordinatorConfig};
use ardia_engine::{BrowserEngine, MockBrowserEngine};
use ardia_state::actions::{Action, NewTab};
use ardia_state::ids::IdGen;
use ardia_state::persistence::session::{LoadOptions, SessionData};
use ardia_state::windows::WindowKind;
use ardia_state::{BrowserState, BrowserStore, TabId, WindowId};
use serde_json::json;

struct Harness {
    engine: Arc<MockBrowserEngine>,
    app: Arc<AppCoordinator>,
}

impl Harness {
    fn new() -> Self {
        let clock = AtomicI64::new(1_795_000_000_000);
        let store = Arc::new(BrowserStore::in_memory_with_clock(
            BrowserState::from_session(
                SessionData::fresh(LoadOptions::default()),
                1_795_000_000_000,
            ),
            IdGen::with_launch("strip-follow"),
            move || clock.fetch_add(1, Ordering::Relaxed),
        ));
        let engine = Arc::new(MockBrowserEngine::started());
        let shared: Arc<dyn BrowserEngine> = engine.clone();
        let app = AppCoordinator::new(store, shared, CoordinatorConfig::default());
        app.set_waker(|| {});
        app.start();
        let h = Self { engine, app };
        h.pump();
        h
    }

    fn pump(&self) {
        for _ in 0..12 {
            if self.app.pump().rounds == 0 {
                break;
            }
        }
    }

    fn window(&self) -> WindowId {
        let state = self.app.store().snapshot();
        state
            .window_order
            .iter()
            .find(|id| {
                state
                    .window(id.as_str())
                    .is_some_and(|w| w.kind == WindowKind::Main)
            })
            .cloned()
            .expect("a window")
    }

    fn open(&self, window: &WindowId, url: &str) -> TabId {
        let tab = self
            .app
            .dispatch_action(Action::NewTab {
                window: window.clone(),
                tab: NewTab {
                    url: Some(url.into()),
                    ..NewTab::default()
                },
            })
            .unwrap()
            .tab
            .unwrap();
        self.pump();
        tab
    }

    fn select(&self, tab: &TabId) {
        self.app
            .dispatch_action(Action::ActivateTab { tab: tab.clone() })
            .unwrap();
    }

    fn active(&self, window: &WindowId) -> TabId {
        self.app
            .store()
            .snapshot()
            .active_tab(window.as_str())
            .map(|t| t.id.clone())
            .expect("an active tab")
    }

    fn chromium_selects(&self, window: &WindowId, tab: &TabId) {
        self.engine
            .activate_tab(
                self.app.engine_window(window).unwrap(),
                self.app.engine_tab(tab).unwrap(),
            )
            .unwrap();
        self.pump();
    }
}

#[test]
fn a_tab_chromium_selects_by_itself_is_selected_in_ardia() {
    let h = Harness::new();
    let window = h.window();
    let a = h.open(&window, "https://a.example/");
    let b = h.open(&window, "https://b.example/");
    assert_eq!(h.active(&window), b);
    h.chromium_selects(&window, &a);
    assert_eq!(
        h.active(&window),
        a,
        "an extension or Chromium chose the tab, so the sidebar follows"
    );
    assert_eq!(
        h.engine.active_tab(h.app.engine_window(&window).unwrap()),
        h.app.engine_tab(&a)
    );
}

#[test]
fn ardias_own_quick_switches_never_bounce_back() {
    let h = Harness::new();
    let window = h.window();
    let a = h.open(&window, "https://a.example/");
    let b = h.open(&window, "https://b.example/");
    let c = h.open(&window, "https://c.example/");
    h.select(&a);
    h.pump();
    h.select(&b);
    h.select(&c);
    h.pump();
    assert_eq!(
        h.active(&window),
        c,
        "late echoes of the app's own switches stay echoes"
    );
}

#[test]
fn a_newer_sidebar_click_beats_an_older_chromium_selection() {
    let h = Harness::new();
    let window = h.window();
    let _a = h.open(&window, "https://a.example/");
    let b = h.open(&window, "https://b.example/");
    let c = h.open(&window, "https://c.example/");
    let a = h.open(&window, "https://a2.example/");
    assert_eq!(h.active(&window), a);
    h.engine
        .activate_tab(
            h.app.engine_window(&window).unwrap(),
            h.app.engine_tab(&c).unwrap(),
        )
        .unwrap();
    h.select(&b);
    h.pump();
    assert_eq!(
        h.active(&window),
        b,
        "Chromium's older choice of C doesn't undo the click on B"
    );
    assert_eq!(
        h.engine.active_tab(h.app.engine_window(&window).unwrap()),
        h.app.engine_tab(&b)
    );
}

#[test]
fn chromiums_pick_after_a_close_leaves_ardias_own_pick_in_place() {
    let h = Harness::new();
    let window = h.window();
    let a = h.open(&window, "https://a.example/");
    let _b = h.open(&window, "https://b.example/");
    let c = h.open(&window, "https://c.example/");
    h.select(&a);
    h.pump();
    h.select(&c);
    h.pump();
    h.app
        .dispatch_action(Action::CloseTabs {
            tabs: vec![c],
            last_closes_window: false,
        })
        .unwrap();
    h.pump();
    let picked = h.active(&window);
    assert_eq!(
        picked, a,
        "Ardia's After closing a tab pick stays, though Chromium picked the last tab"
    );
    let engine_window = h.app.engine_window(&window).unwrap();
    assert_eq!(
        h.engine.active_tab(engine_window),
        h.app.engine_tab(&picked),
        "Chromium shows the tab Ardia picked"
    );
}

#[test]
fn chromium_selecting_the_tab_just_left_is_counted_as_a_bounce() {
    let scope = ardia_telemetry::scope::isolated();
    let dir = tempfile::tempdir().expect("dir");
    std::fs::write(
        dir.path().join("telemetry.json"),
        json!({"version": 2, "sharing": true, "installId": "11111111-2222-4333-8444-555555555571", "decidedAt": 1, "askDoneAt": 1, "epoch": "strip-follow"}).to_string(),
    )
    .expect("doc");
    let _client = ardia_telemetry::client::start(ardia_telemetry::Config {
        data_dir: dir.path().to_path_buf(),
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
    assert!(on.is_some());
    let h = Harness::new();
    let window = h.window();
    let a = h.open(&window, "https://a.example/");
    let b = h.open(&window, "https://b.example/");
    let _ = ardia_telemetry::counts::take(on.as_ref());
    h.select(&a);
    h.pump();
    h.select(&b);
    h.pump();
    h.chromium_selects(&window, &a);
    let taken = ardia_telemetry::counts::take(on.as_ref());
    let field = |name: &str| {
        taken
            .get(name)
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0)
    };
    assert_eq!(field("strip_bounces_back"), 1, "{taken:?}");
    assert_eq!(field("strip_bounces_back_activate"), 1);
    assert_eq!(field("strip_bounces_elsewhere"), 0);
    ardia_telemetry::client::stop();
    drop(scope);
}
