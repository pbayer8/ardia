use std::sync::Arc;

use ardia_app::{AppCoordinator, CoordinatorConfig};
use ardia_engine::{BrowserEngine, MockBrowserEngine};
use ardia_state::actions::{Action, NewTab};
use ardia_state::ids::IdGen;
use ardia_state::persistence::session::{LoadOptions, SessionData};
use ardia_state::windows::{Popover, WindowKind};
use ardia_state::{BrowserState, BrowserStore, TabId, WindowId};

struct Harness {
    app: Arc<AppCoordinator>,
}

impl Harness {
    fn new() -> Self {
        let store = Arc::new(BrowserStore::in_memory(
            BrowserState::from_session(
                SessionData::fresh(LoadOptions::default()),
                1_795_000_000_000,
            ),
            IdGen::with_launch("menufind"),
        ));
        let shared: Arc<dyn BrowserEngine> = Arc::new(MockBrowserEngine::started());
        let app = AppCoordinator::new(store, shared, CoordinatorConfig::default());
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
            .expect("a main window")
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
}

#[test]
fn the_find_menu_hands_the_window_its_find_so_the_field_takes_the_keyboard() {
    let h = Harness::new();
    let window = h.window();
    let tab = h.open(&window, "https://find.example");
    h.app.run_command("findInPage", None).unwrap();
    h.pump();
    let state = h.app.store().snapshot();
    assert_eq!(
        state.window(window.as_str()).unwrap().chrome.popover,
        Some(Popover::Custom("command:findInPage".into()))
    );
    assert!(!state.tab(tab.as_str()).unwrap().live.find.open);
}

#[test]
fn the_split_menu_says_when_the_split_is_full() {
    let h = Harness::new();
    let window = h.window();
    for _ in 0..2 {
        h.app.run_command("openSplitPane", None).unwrap();
        h.pump();
    }
    let state = h.app.store().snapshot();
    let active = state.active_tab(window.as_str()).expect("a tab").id.clone();
    assert_eq!(
        state.split_of(active.as_str()).map(|s| s.pane_count()),
        Some(3)
    );
    h.app.run_command("openSplitPaneBelow", None).unwrap();
    h.pump();
    let state = h.app.store().snapshot();
    assert_eq!(
        state.split_of(active.as_str()).map(|s| s.pane_count()),
        Some(3)
    );
    assert!(
        state
            .window(window.as_str())
            .unwrap()
            .chrome
            .toasts
            .iter()
            .any(|toast| toast.message.starts_with("Cannot Add New Pane"))
    );
}

#[test]
fn find_from_the_menu_with_settings_in_front_goes_to_the_settings_search() {
    let h = Harness::new();
    let window = h.window();
    h.open(&window, "https://behind-settings.example");
    h.app.take_effects();
    h.app
        .follow_key_utility(Some(ardia_ui::UtilityWindowKind::Settings));
    assert!(h.app.command_enabled("findInPage", None));
    h.app.run_menu_command("findInPage", None).unwrap();
    h.pump();
    assert!(
        h.app
            .take_effects()
            .contains(&ardia_app::ShellEffect::UtilityCommand {
                kind: ardia_ui::UtilityWindowKind::Settings,
                command: "findInPage".into(),
            }),
        "Find goes to the Settings window, as in 0.2.49"
    );
    let state = h.app.store().snapshot();
    assert_eq!(
        state.window(window.as_str()).unwrap().chrome.popover,
        None,
        "the browser window behind Settings doesn't open its find"
    );

    h.app.follow_key_utility(None);
    h.app.run_menu_command("findInPage", None).unwrap();
    h.pump();
    assert!(
        !h.app
            .take_effects()
            .iter()
            .any(|e| matches!(e, ardia_app::ShellEffect::UtilityCommand { .. })),
        "with a browser window in front, Find stays there"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn the_built_find_menu_keeps_settings_search_available_over_internal_pages() {
    use ardia_app::menu_bridge::native;

    let h = Harness::new();
    h.open(&h.window(), "ardia://history");
    let state = h.app.store().snapshot();
    let marks = h.app.menu_marks(&state);
    assert!(marks.is_disabled("findInPage", None));

    let context = native::menu_context(&state, &[]);
    let mut hosted = native::menu_bar(&context);
    native::apply_marks(&mut hosted, &marks);
    let find_is_enabled = |bar: &ardia_engine::macos::menu::MenuBar| {
        bar.commands()
            .into_iter()
            .any(|item| item.command == "findInPage" && item.arg.is_none() && item.enabled)
    };
    assert!(find_is_enabled(&hosted));

    let mut standalone = hosted.clone();
    native::apply_availability(&mut standalone, &|command, arg| {
        h.app.command_enabled(command, arg)
    });
    assert!(!find_is_enabled(&standalone));

    h.app
        .follow_key_utility(Some(ardia_ui::UtilityWindowKind::Settings));
    native::apply_availability(&mut hosted, &|command, arg| {
        h.app.command_enabled(command, arg)
    });
    assert!(find_is_enabled(&hosted));
}
