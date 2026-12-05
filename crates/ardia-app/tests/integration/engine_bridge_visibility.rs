use std::sync::Arc;

use ardia_app::{AppCoordinator, CoordinatorConfig};
use ardia_engine::mock::MockCall;
use ardia_engine::{BrowserEngine, EngineTabId, MockBrowserEngine, TabCommand};
use ardia_state::actions::{Action, NewTab};
use ardia_state::ids::IdGen;
use ardia_state::persistence::session::{LoadOptions, SessionData};
use ardia_state::windows::WindowKind;
use ardia_state::{BrowserState, BrowserStore, TabId, WindowId};
use ardia_ui::UiHost;

struct Harness {
    engine: Arc<MockBrowserEngine>,
    app: Arc<AppCoordinator>,
}

impl Harness {
    fn new(launch: &str) -> Self {
        let store = Arc::new(BrowserStore::in_memory(
            BrowserState::from_session(
                SessionData::fresh(LoadOptions::default()),
                1_795_000_000_000,
            ),
            IdGen::with_launch(launch),
        ));
        let engine = Arc::new(MockBrowserEngine::started());
        let shared: Arc<dyn BrowserEngine> = engine.clone();
        let app = AppCoordinator::new(store, shared, CoordinatorConfig::default());
        app.set_waker(|| {});
        app.start();
        let harness = Harness { engine, app };
        harness.pump();
        harness
    }

    fn pump(&self) {
        for _ in 0..12 {
            self.app.poll_parked();
            if self.app.pump().rounds == 0 && self.app.poll_parked() == 0 {
                break;
            }
        }
    }

    fn main_windows(&self) -> Vec<WindowId> {
        let state = self.app.store().snapshot();
        state
            .window_order
            .iter()
            .filter(|id| {
                state
                    .window(id.as_str())
                    .is_some_and(|w| w.kind == WindowKind::Main)
            })
            .cloned()
            .collect()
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

    fn second_window(&self) -> WindowId {
        let before = self.main_windows();
        self.app
            .dispatch_action(Action::OpenWindow {
                kind: WindowKind::Main,
                profile: None,
                url: Some("https://second.example/".into()),
                frame: None,
            })
            .unwrap();
        self.pump();
        self.main_windows()
            .into_iter()
            .find(|window| !before.contains(window))
            .expect("a second window")
    }

    fn live(&self, tab: &TabId) -> EngineTabId {
        self.app.engine_tab(tab).expect("an engine tab")
    }

    fn last_shown(&self, tab: EngineTabId) -> Option<bool> {
        self.engine
            .calls()
            .into_iter()
            .rev()
            .find_map(|call| match call {
                MockCall::Tab(id, TabCommand::NoteShown { shown }) if id == tab => Some(shown),
                _ => None,
            })
    }
}

#[test]
fn a_crashed_page_with_pointer_lock_no_longer_holds_the_sidebar_edge() {
    let h = Harness::new("holds");
    let window = h.main_windows()[0].clone();
    let tab = h.open(&window, "https://game.example/");
    let live = h.live(&tab);
    h.engine
        .simulate_page_message(live, "exclusive", r#"{"pointerLock":true}"#, "", true)
        .unwrap();
    h.pump();
    assert!(h.app.page_holds_pointer(&tab));
    h.engine.simulate_renderer_crash(live).unwrap();
    h.pump();
    assert!(!h.app.page_holds_pointer(&tab));
}

#[test]
fn a_tab_moved_to_a_window_that_showed_it_first_stays_shown() {
    for destination_first in [false, true] {
        let h = Harness::new(if destination_first {
            "move-b"
        } else {
            "move-a"
        });
        let first = h.main_windows()[0].clone();
        let second = h.second_window();
        let (from, to) = if destination_first {
            (second, first)
        } else {
            (first, second)
        };
        let tab = h.open(&from, "https://moved.example/");
        let live = h.live(&tab);
        assert_eq!(h.last_shown(live), Some(true));
        h.app
            .dispatch_action(Action::MoveTab {
                tab: tab.clone(),
                window: to.clone(),
                index: 0,
            })
            .unwrap();
        h.app
            .dispatch_action(Action::ActivateTab { tab: tab.clone() })
            .unwrap();
        h.pump();
        let state = h.app.store().snapshot();
        let listed = state.tab(tab.as_str()).expect("the moved tab");
        assert_eq!(listed.window_id, to);
        let active = state
            .window(to.as_str())
            .and_then(|w| w.active_tab().cloned());
        assert_eq!(active.as_ref(), Some(&tab));
        assert_eq!(
            h.last_shown(h.live(&tab)),
            Some(true),
            "destination reconciled first: {destination_first}"
        );
    }
}
