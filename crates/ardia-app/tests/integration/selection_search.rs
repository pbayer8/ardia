use std::sync::Arc;

use ardia_app::{AppCoordinator, CoordinatorConfig};
use ardia_engine::{BrowserEngine, ContextMenuTarget, EngineEvent, MockBrowserEngine};
use ardia_state::actions::{Action, NewTab};
use ardia_state::ids::IdGen;
use ardia_state::persistence::session::{LoadOptions, SessionData};
use ardia_state::settings::SettingsPatch;
use ardia_state::windows::WindowKind;
use ardia_state::{BrowserState, BrowserStore, TabId, WindowId};
use serde_json::json;

struct Harness {
    engine: Arc<MockBrowserEngine>,
    app: Arc<AppCoordinator>,
}

impl Harness {
    fn new() -> Self {
        let store = Arc::new(BrowserStore::in_memory(
            BrowserState::from_session(
                SessionData::fresh(LoadOptions::default()),
                1_795_000_000_000,
            ),
            IdGen::with_launch("selection-search"),
        ));
        let engine = Arc::new(MockBrowserEngine::started());
        let shared: Arc<dyn BrowserEngine> = engine.clone();
        let app = AppCoordinator::new(store, shared, CoordinatorConfig::default());
        engine.set_policy(Arc::new(ardia_app::policy::AppPolicy::new(
            app.weak(),
            Vec::new(),
        )));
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

    fn state(&self) -> Arc<BrowserState> {
        self.app.store().snapshot()
    }

    fn window(&self) -> WindowId {
        let state = self.state();
        state
            .window_order
            .iter()
            .find(|id| {
                state
                    .window(id.as_str())
                    .is_some_and(|w| w.kind == WindowKind::Main)
            })
            .cloned()
            .expect("a main window")
    }

    fn open(&self, url: &str) -> TabId {
        let tab = self
            .app
            .dispatch_action(Action::NewTab {
                window: self.window(),
                tab: NewTab {
                    url: Some(url.into()),
                    ..NewTab::default()
                },
            })
            .unwrap()
            .tab
            .unwrap();
        self.app
            .dispatch_action(Action::ActivateTab { tab: tab.clone() })
            .unwrap();
        self.pump();
        tab
    }

    fn engine_choice(&self, id: &str) {
        self.app
            .dispatch_action(Action::UpdateSettings {
                patch: SettingsPatch::new().set("searchEngine", id),
                from_sync: false,
            })
            .unwrap();
        self.pump();
    }

    fn urls(&self) -> Vec<String> {
        self.state().tabs.values().map(|t| t.url.clone()).collect()
    }
}

#[test]
fn the_page_menu_names_and_searches_with_the_default_engine() {
    let h = Harness::new();
    let page = h.open("https://page.example/");
    let engine_tab = h.app.engine_tab(&page).expect("the page is in the engine");

    h.engine_choice("google");
    let items = h.engine.simulate_context_menu(
        engine_tab,
        ContextMenuTarget::Selection("hello \n  world".into()),
    );
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].title, "Search Google for “hello world”");
    assert_eq!(
        items[0].replaces.as_deref(),
        Some("search"),
        "it takes the place of Chromium's own search item"
    );

    h.engine_choice("bing");
    let items = h.engine.simulate_context_menu(
        engine_tab,
        ContextMenuTarget::Selection("hello world".into()),
    );
    assert_eq!(
        items[0].title, "Search Bing for “hello world”",
        "a default changed while the app runs shows at once"
    );
    assert!(
        h.engine
            .simulate_context_menu(engine_tab, ContextMenuTarget::Selection("   ".into()))
            .is_empty()
    );
    assert!(
        h.engine
            .simulate_context_menu(
                engine_tab,
                ContextMenuTarget::Page("https://page.example/".into())
            )
            .is_empty()
    );

    let before = h.state().tabs.len();
    h.engine.emit(EngineEvent::ContextMenuCommand {
        tab: engine_tab,
        item: "search".into(),
        text: "hello world".into(),
        modifiers: json!({}),
    });
    h.pump();
    assert_eq!(h.state().tabs.len(), before + 1, "the search opens a tab");
    assert!(
        h.urls()
            .iter()
            .any(|url| url == "https://www.bing.com/search?q=hello%20world"
                || url == "https://www.bing.com/search?q=hello+world"),
        "the search uses the default engine: {:?}",
        h.urls()
    );
}
