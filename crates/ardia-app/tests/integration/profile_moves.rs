use std::path::Path;
use std::sync::Arc;

use ardia_app::{AppCoordinator, CoordinatorConfig};
use ardia_engine::{BrowserEngine, MockBrowserEngine};
use ardia_state::actions::{Action, NewTab};
use ardia_state::ids::IdGen;
use ardia_state::persistence::session::{LoadOptions, SessionData};
use ardia_state::settings::SettingsPatch;
use ardia_state::windows::WindowKind;
use ardia_state::{BrowserState, BrowserStore, ProfileId, TabId, WindowId};
use serde_json::json;

struct Harness {
    app: Arc<AppCoordinator>,
}

impl Harness {
    fn new(data_dir: &Path) -> Self {
        let store = Arc::new(BrowserStore::in_memory(
            BrowserState::from_session(
                SessionData::fresh(LoadOptions::default()),
                1_795_000_000_000,
            ),
            IdGen::with_launch("moves"),
        ));
        let engine: Arc<dyn BrowserEngine> = Arc::new(MockBrowserEngine::started());
        let config = CoordinatorConfig {
            scratch: true,
            data_dir: Some(data_dir.to_path_buf()),
            ..CoordinatorConfig::default()
        };
        let app = AppCoordinator::new(store, engine, config);
        app.set_waker(|| {});
        app.start();
        let harness = Harness { app };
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

    fn act(&self, action: Action) -> ardia_state::Outcome {
        let outcome = self.app.dispatch_action(action).expect("action");
        self.pump();
        outcome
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

    fn shown_profile(&self, window: &WindowId) -> ProfileId {
        self.state()
            .window(window.as_str())
            .expect("the window")
            .profile_id
            .clone()
    }

    fn tab_profile(&self, tab: &TabId) -> ProfileId {
        self.state()
            .tab(tab.as_str())
            .expect("the tab")
            .profile_id
            .clone()
    }
}

fn new_tab(h: &Harness, window: &WindowId, url: &str) -> TabId {
    h.act(Action::NewTab {
        window: window.clone(),
        tab: NewTab {
            url: Some(url.into()),
            ..NewTab::default()
        },
    })
    .tab
    .expect("tab")
}

fn work(h: &Harness) -> ProfileId {
    h.act(Action::CreateProfile {
        name: "Work".into(),
        color: None,
        icon: None,
    })
    .profile
    .expect("profile")
}

#[test]
fn a_tab_moved_to_another_profile_keeps_its_id_and_gets_a_page_in_that_profile() {
    let dir = tempfile::tempdir().expect("data dir");
    let h = Harness::new(dir.path());
    let window = h.window();
    let tab = new_tab(&h, &window, "https://a.example/");
    let before = h.app.engine_tab(&tab).expect("a page");
    let work = work(&h);
    close_warnings_off(&h);
    h.act(Action::MoveTabsToProfile {
        tabs: vec![tab.clone()],
        profile: work.clone(),
        before: None,
        background: false,
    });
    assert_eq!(h.tab_profile(&tab), work);
    let after = h.app.engine_tab(&tab).expect("a page again");
    assert_ne!(
        after, before,
        "the old profile's page closes and a new one opens"
    );
    assert_eq!(h.shown_profile(&window), work);
}

fn close_warnings_off(h: &Harness) {
    h.act(Action::UpdateSettings {
        patch: SettingsPatch::new().set("warnBeforeMovingTabsToProfile", false),
        from_sync: false,
    });
}

#[test]
fn apply_moves_a_group_holding_groups_to_another_profile_keeping_tab_ids() {
    let dir = tempfile::tempdir().expect("data dir");
    let h = Harness::new(dir.path());
    h.act(Action::UpdateSettings {
        patch: SettingsPatch::new().set("cliControl", true),
        from_sync: false,
    });
    let window = h.window();
    let a = new_tab(&h, &window, "https://a.example/");
    let b = new_tab(&h, &window, "https://b.example/");
    let c = new_tab(&h, &window, "https://c.example/");
    let outer = h
        .act(Action::GroupTabs {
            tabs: vec![a.clone(), b.clone()],
            name: "Outer".into(),
            pinned: false,
        })
        .group
        .expect("outer");
    let inner = h
        .act(Action::GroupTabs {
            tabs: vec![c.clone()],
            name: "Inner".into(),
            pinned: false,
        })
        .group
        .expect("inner");
    h.act(Action::MoveGroup {
        group: inner,
        before: None,
        pinned: false,
        parent: Some(outer.clone()),
    });
    let work = work(&h);
    let answer = h
        .app
        .answer_control(
            "apply",
            &json!({"ops": [{"op": "group.move", "group": outer.as_str(), "profile": work.as_str()}]}),
        )
        .expect("apply answers");
    h.pump();
    assert_eq!(answer["ok"], true, "{answer}");
    let moved = answer["results"][0]["group"].as_str().expect("the group");
    let state = h.state();
    let g = state.group(moved).expect("the moved group");
    assert_eq!(g.profile_id, work);
    for t in [&a, &b, &c] {
        assert_eq!(h.tab_profile(t), work, "{t} keeps its id");
        assert!(g.tab_ids.contains(t));
    }
    let nested = ardia_state::groups::descendants(&state.groups, moved);
    assert_eq!(nested.len(), 1);
    assert_eq!(state.groups[&nested[0]].name, "Inner");
}
