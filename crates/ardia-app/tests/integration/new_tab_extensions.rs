use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ardia_app::{AppCoordinator, CoordinatorConfig};
use ardia_engine::{BrowserEngine, EngineEvent, MockBrowserEngine, ServiceEvent};
use ardia_state::actions::Action;
use ardia_state::ids::IdGen;
use ardia_state::persistence::session::{LoadOptions, SessionData};
use ardia_state::settings::SettingsPatch;
use ardia_state::windows::{CommandBarPlacementState, CommandBarState, WindowKind};
use ardia_state::{BrowserState, BrowserStore, NewTab, TabId, WindowId};
use ardia_ui::UiHost;
use parking_lot::Mutex;
use serde_json::{Value, json};

const CADRAN: &str = "aeblfdkhhhdcdjpifhhbdiojplfjncoa";
const SPEED_DIAL: &str = "imfeikbeimbfpmgfkkmjekabdehiiajc";

struct Harness {
    app: Arc<AppCoordinator>,
    engine: Arc<MockBrowserEngine>,
    listed: Arc<Mutex<Option<Value>>>,
    _folders: tempfile::TempDir,
    dial: String,
    cadran: String,
}

fn manifest(folder: &Path, page: Option<&str>) {
    std::fs::create_dir_all(folder).expect("folder");
    let overrides = page.map_or(json!({}), |page| json!({ "newtab": page }));
    std::fs::write(
        folder.join("manifest.json"),
        json!({ "name": "x", "version": "1", "chrome_url_overrides": overrides }).to_string(),
    )
    .expect("manifest");
}

impl Harness {
    fn new() -> Harness {
        let folders = tempfile::tempdir().expect("folders");
        let dial = folders.path().join("dial");
        let cadran = folders.path().join("cadran");
        manifest(&dial, Some("dial.html"));
        manifest(&cadran, None);
        let listed: Arc<Mutex<Option<Value>>> = Arc::default();
        let engine = Arc::new(MockBrowserEngine::started());
        let answer = Arc::clone(&listed);
        engine.set_service_handler("ac_extensions_list", move |_, _| {
            answer
                .lock()
                .clone()
                .ok_or_else(|| ardia_engine::EngineError::Failed("not yet".into()))
        });
        let store = Arc::new(BrowserStore::in_memory(
            BrowserState::from_session(
                SessionData::fresh(LoadOptions::default()),
                1_795_000_000_000,
            ),
            IdGen::with_launch("newtabext"),
        ));
        let shared: Arc<dyn BrowserEngine> = engine.clone();
        let app = AppCoordinator::new(store, shared, CoordinatorConfig::default());
        app.start();
        app.pump();
        Harness {
            app,
            engine,
            listed,
            dial: dial.to_string_lossy().into_owned(),
            cadran: cadran.to_string_lossy().into_owned(),
            _folders: folders,
        }
    }

    fn list(&self, dial_enabled: bool, cadran_enabled: bool) {
        *self.listed.lock() = Some(json!({"extensions": [
            {"id": SPEED_DIAL, "name": "Speed Dial", "enabled": dial_enabled, "path": self.dial},
            {"id": CADRAN, "name": "Cadran", "enabled": cadran_enabled, "path": self.cadran},
        ]}));
    }

    fn arrive(&self, dial_enabled: bool, cadran_enabled: bool) {
        self.list(dial_enabled, cadran_enabled);
        self.engine.emit(EngineEvent::Service(ServiceEvent {
            topic: "extensions.changed".into(),
            profile: None,
            off_the_record: false,
            payload: json!({}),
        }));
    }

    fn window(&self) -> WindowId {
        self.app.focused_window().expect("a window")
    }

    fn active(&self, window: &WindowId) -> TabId {
        self.app
            .store()
            .snapshot()
            .active_tab(window.as_str())
            .map(|tab| tab.id.clone())
            .expect("an active tab")
    }

    fn url(&self, tab: &TabId) -> String {
        self.app
            .store()
            .snapshot()
            .tab(tab.as_str())
            .map(|tab| tab.url.clone())
            .unwrap_or_default()
    }

    fn settle(&self) {
        let until = Instant::now() + Duration::from_millis(400);
        while Instant::now() < until {
            self.app.pump();
            self.app.poll_parked();
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn pump_until(&self, done: impl Fn(&Harness) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done(self) {
            assert!(Instant::now() < deadline, "timed out waiting");
            self.app.pump();
            self.app.poll_parked();
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn listed_now(&self) {
        let window = self.window();
        self.pump_until(|h| !h.app.new_tab_home(&window).waits);
    }

    fn settings(&self, patch: SettingsPatch) {
        self.app
            .dispatch_action(Action::UpdateSettings {
                patch,
                from_sync: false,
            })
            .expect("settings");
    }

    fn command_new_tab(&self, window: &WindowId) -> TabId {
        let home = self.app.new_tab_home(window);
        let tab = self
            .app
            .dispatch_action(Action::NewTab {
                window: window.clone(),
                tab: NewTab {
                    url: home.url,
                    ..NewTab::default()
                },
            })
            .expect("new tab")
            .tab
            .expect("a tab");
        if home.waits {
            self.app.settle_new_tab_home(window, &tab);
        }
        tab
    }

    fn home_window(&self) -> TabId {
        let before = self.app.store().snapshot().window_order.len();
        self.app.open_home_window(None);
        let state = self.app.store().snapshot();
        assert_eq!(state.window_order.len(), before + 1, "a window opened");
        let window = state.window_order.last().expect("a window").clone();
        self.active(&window)
    }
}

fn dial_page() -> String {
    format!("chrome-extension://{SPEED_DIAL}/dial.html")
}

#[test]
fn an_enabled_extensions_new_tab_page_opens_on_command_t_and_in_new_windows() {
    let h = Harness::new();
    h.list(true, true);
    h.listed_now();
    let window = h.window();
    let tab = h.command_new_tab(&window);
    assert_eq!(h.url(&tab), dial_page(), "⌘T");
    let first = h.home_window();
    assert_eq!(h.url(&first), dial_page(), "a new window");
}

#[test]
fn a_disabled_extension_a_command_bar_setting_and_a_private_window_keep_the_new_tab_page() {
    let h = Harness::new();
    h.list(false, true);
    h.listed_now();
    let window = h.window();
    let tab = h.command_new_tab(&window);
    assert_eq!(h.url(&tab), "", "a disabled extension");
    let h = Harness::new();
    h.list(true, true);
    h.listed_now();
    let main = h.window();
    let private = h
        .app
        .dispatch_action(Action::OpenWindow {
            kind: WindowKind::Incognito,
            profile: None,
            url: None,
            frame: None,
        })
        .expect("private window")
        .window
        .expect("a window");
    let choice = h.app.new_tab_home(&private);
    assert_eq!(
        (choice.url, choice.waits),
        (None, false),
        "a private window"
    );
    assert_eq!(
        h.app.new_tab_home(&main).url.as_deref(),
        Some(dial_page().as_str())
    );
    h.settings(SettingsPatch::new().set("newTabOpens", "commandBar"));
    assert_eq!(h.app.new_tab_home(&main).url, None, "Command Bar mode");
}

#[test]
fn a_custom_extension_address_opens_only_while_that_extension_is_enabled() {
    let url = format!("chrome-extension://{CADRAN}/app/app.html");
    let h = Harness::new();
    h.list(true, true);
    h.settings(SettingsPatch::new().set("newTabUrl", url.as_str()));
    h.listed_now();
    assert_eq!(
        h.app.new_tab_home(&h.window()).url.as_deref(),
        Some(url.as_str())
    );
    let h = Harness::new();
    h.list(true, false);
    h.settings(SettingsPatch::new().set("newTabUrl", url.as_str()));
    h.listed_now();
    assert_eq!(
        h.app.new_tab_home(&h.window()).url,
        None,
        "a disabled extension's address falls back to the New Tab page, not another extension's page"
    );
    h.settings(SettingsPatch::new().set("newTabUrl", "https://home.example/"));
    assert_eq!(
        h.app.new_tab_home(&h.window()).url.as_deref(),
        Some("https://home.example/"),
        "a web address wins"
    );
}

#[test]
fn a_first_window_opened_before_the_list_loads_moves_to_the_extension_page_when_it_arrives() {
    let h = Harness::new();
    let first = h.home_window();
    let typed = h.home_window();
    let drafting = h.command_new_tab(&h.window());
    let untouched = h.command_new_tab(&h.window());
    let barred = h.home_window();
    assert_eq!(h.url(&first), "", "no list yet: the New Tab page");
    h.app.cancel_late_new_tab_home(&drafting);
    h.app
        .dispatch_action(Action::Navigate {
            tab: typed.clone(),
            input: "https://typed.example/".into(),
        })
        .expect("typed");
    let barred_window = h
        .app
        .store()
        .snapshot()
        .tab(barred.as_str())
        .map(|t| t.window_id.clone())
        .expect("window");
    h.app
        .dispatch_action(Action::SetCommandBar {
            window: barred_window,
            state: CommandBarState {
                open: true,
                initial_text: String::new(),
                new_tab: None,
                placement: CommandBarPlacementState::Centred,
            },
        })
        .expect("bar");
    h.settle();
    h.arrive(true, true);
    h.pump_until(|h| h.url(&first) == dial_page());
    h.settle();
    assert_eq!(
        h.url(&typed),
        "https://typed.example/",
        "a typed address stays"
    );
    assert_eq!(
        h.url(&drafting),
        "",
        "a draft in the New Tab field cancels it"
    );
    assert_eq!(h.url(&barred), "", "the open command bar keeps its tab");
    assert_eq!(
        h.url(&untouched),
        dial_page(),
        "another waiting ⌘T tab gets the page"
    );
}

#[test]
fn a_list_that_arrives_after_three_seconds_leaves_the_first_tab_alone() {
    let h = Harness::new();
    let first = h.home_window();
    std::thread::sleep(Duration::from_millis(3100));
    h.arrive(true, true);
    h.listed_now();
    h.settle();
    assert_eq!(h.url(&first), "");
}

#[test]
fn extension_new_tab_pages_are_counted_hourly() {
    let _scope = ardia_telemetry::scope::isolated();
    let dir = tempfile::tempdir().expect("dir");
    std::fs::write(
        dir.path().join("telemetry.json"),
        json!({"version": 2, "sharing": true, "installId": "11111111-2222-4333-8444-555555555555", "decidedAt": 1, "askDoneAt": 1, "lastVersion": "9.9.9", "lastBuild": "gpui"}).to_string(),
    )
    .expect("doc");
    let _session = ardia_telemetry::start(ardia_telemetry::Config {
        data_dir: dir.path().to_path_buf(),
        info: ardia_telemetry::AppInfo {
            isolated: true,
            ..ardia_telemetry::AppInfo::default()
        },
        url: None,
        poster: None,
        continuing: false,
        launch_props: serde_json::Map::new(),
        io_dir: None,
    });
    let consent = ardia_telemetry::consent_now();
    assert!(consent.is_some());
    let h = Harness::new();
    let first = h.home_window();
    h.settle();
    h.arrive(true, true);
    h.pump_until(|h| h.url(&first) == dial_page());
    let window = h.window();
    h.command_new_tab(&window);
    let url = format!("chrome-extension://{CADRAN}/app/app.html");
    h.settings(SettingsPatch::new().set("newTabUrl", url.as_str()));
    h.command_new_tab(&window);
    let fields = ardia_telemetry::counts::take(consent.as_ref());
    assert_eq!(
        fields.get("new_tab_extension_overrides"),
        Some(&json!(3)),
        "{fields:?}"
    );
    assert_eq!(
        fields.get("new_tab_extension_addresses"),
        Some(&json!(1)),
        "{fields:?}"
    );
    ardia_telemetry::client::stop();
}

#[test]
fn the_launch_window_and_a_fresh_dock_window_follow_the_extension_page() {
    let h = Harness::new();
    let launch = h.window();
    let first = h.active(&launch);
    assert_eq!(h.url(&first), "", "no list yet at launch: the New Tab page");
    h.settle();
    h.arrive(true, true);
    h.pump_until(|h| h.url(&first) == dial_page());
    h.app
        .dispatch_action(Action::CloseWindow { window: launch })
        .expect("close");
    h.app
        .dispatch_action(Action::ClearRecentlyClosed { window: None })
        .expect("forget the closed window");
    h.settle();
    h.engine.emit(EngineEvent::DockReopen {
        has_visible_windows: false,
    });
    h.pump_until(|h| !h.app.store().snapshot().window_order.is_empty());
    let reopened = h
        .app
        .store()
        .snapshot()
        .window_order
        .last()
        .cloned()
        .expect("a window");
    assert_eq!(
        h.url(&h.active(&reopened)),
        dial_page(),
        "a fresh window from the Dock opens the extension's page"
    );
}

impl Harness {
    fn listed_as(&self, engine_tab: ardia_engine::EngineTabId) -> Option<TabId> {
        let engine_tab = engine_tab.to_string();
        self.app
            .store()
            .snapshot()
            .tabs
            .values()
            .find(|t| t.live.engine_tab_id.as_deref() == Some(engine_tab.as_str()))
            .map(|t| t.id.clone())
    }

    fn engine_opens(&self, url: &str) -> (TabId, ardia_engine::EngineTabId) {
        self.engine_opens_in(url, true)
    }

    fn engine_opens_in(&self, url: &str, foreground: bool) -> (TabId, ardia_engine::EngineTabId) {
        let window = self
            .app
            .engine_window(&self.window())
            .expect("engine window");
        let profile = self.engine.default_profile().expect("profile");
        let opened = self
            .engine
            .open_tab(
                window,
                ardia_engine::OpenTab {
                    url: url.into(),
                    profile,
                    foreground,
                },
            )
            .expect("opened");
        self.pump_until(|h| h.listed_as(opened).is_some());
        (self.listed_as(opened).expect("listed"), opened)
    }

    fn live(&self, tab: &TabId) -> ardia_state::tabs::Tab {
        self.app
            .store()
            .snapshot()
            .tab(tab.as_str())
            .map(|tab| tab.as_ref().clone())
            .expect("a listed tab")
    }

    fn title(&self, tab: &TabId) -> String {
        self.app
            .store()
            .snapshot()
            .tab(tab.as_str())
            .map(|tab| tab.display_title())
            .unwrap_or_default()
    }
}

#[test]
fn a_tab_the_engine_opens_at_chromiums_new_tab_page_is_ardias_new_tab_page() {
    let h = Harness::new();
    h.list(false, true);
    h.listed_now();
    let (tab, engine_tab) = h.engine_opens("chrome://newtab/");
    h.settle();
    assert_eq!(h.url(&tab), "", "Chromium's New Tab page stays hidden");
    assert_eq!(h.title(&tab), "New Tab");
    h.engine.emit(EngineEvent::UrlChanged {
        tab: engine_tab,
        url: "chrome://newtab/".into(),
    });
    h.settle();
    assert_eq!(h.url(&tab), "", "a repeated New Tab address keeps it blank");
}

#[test]
fn a_tab_the_engine_opens_at_chromiums_new_tab_page_opens_the_extensions_page() {
    let h = Harness::new();
    h.list(true, true);
    h.listed_now();
    let (tab, _) = h.engine_opens("CHROME://NEWTAB");
    h.pump_until(|h| h.url(&tab) == dial_page());
}

#[test]
fn a_page_that_goes_back_to_chromiums_new_tab_page_shows_ardias() {
    let h = Harness::new();
    h.list(false, true);
    h.listed_now();
    let (tab, engine_tab) = h.engine_opens("https://a.example/");
    assert_eq!(h.url(&tab), "https://a.example/");
    h.engine
        .set_page(engine_tab, "chrome://newtab/", false)
        .expect("page");
    h.engine.emit(EngineEvent::UrlChanged {
        tab: engine_tab,
        url: "chrome://newtab/".into(),
    });
    h.pump_until(|h| h.url(&tab) != "https://a.example/");
    assert_eq!(h.url(&tab), ardia_state::tabs::NEW_TAB_ADDRESS);
    assert_eq!(
        h.app.internal_page_of(&tab),
        Some(ardia_ui::InternalPage::NewTab)
    );
    assert_eq!(h.title(&tab), "New Tab");
}

#[test]
fn typing_chromiums_new_tab_address_opens_ardias_new_tab_page() {
    let h = Harness::new();
    h.list(false, true);
    h.listed_now();
    let (tab, _) = h.engine_opens("https://a.example/");
    h.app
        .dispatch_action(Action::Navigate {
            tab: tab.clone(),
            input: "chrome://newtab".into(),
        })
        .expect("navigate");
    h.pump_until(|h| h.url(&tab) == ardia_state::tabs::NEW_TAB_ADDRESS);
    assert_eq!(
        h.app.internal_page_of(&tab),
        Some(ardia_ui::InternalPage::NewTab)
    );
}

#[test]
fn an_extension_new_tab_page_reported_as_chromiums_new_tab_address_stays_the_extensions() {
    let h = Harness::new();
    h.list(true, true);
    h.listed_now();
    let window = h.window();
    let tab = h.command_new_tab(&window);
    assert_eq!(h.url(&tab), dial_page());
    h.pump_until(|h| h.app.engine_tab(&tab).is_some());
    let engine_tab = h.app.engine_tab(&tab).expect("engine tab");
    h.engine.emit(EngineEvent::UrlChanged {
        tab: engine_tab,
        url: "chrome://newtab/".into(),
    });
    h.settle();
    assert_eq!(h.url(&tab), dial_page());
}

#[test]
fn back_and_forward_across_chromiums_new_tab_page_keep_the_engines_history() {
    let h = Harness::new();
    h.list(false, true);
    h.listed_now();
    let (tab, engine_tab) = h.engine_opens("chrome://newtab/");
    h.settle();
    assert_eq!(h.url(&tab), "");
    h.app
        .dispatch_action(Action::Navigate {
            tab: tab.clone(),
            input: "https://a.example/".into(),
        })
        .expect("navigate");
    h.pump_until(|h| h.url(&tab) == "https://a.example/" && h.live(&tab).live.can_go_back);
    h.engine.emit(EngineEvent::ThemeColorChanged {
        tab: engine_tab,
        color: Some("#ff0000".into()),
    });
    h.pump_until(|h| h.live(&tab).live.theme_color.is_some());
    h.app.go_back(tab.clone());
    h.pump_until(|h| h.url(&tab) == ardia_state::tabs::NEW_TAB_ADDRESS);
    h.settle();
    let back = h.live(&tab);
    assert_eq!(back.display_title(), "New Tab");
    assert_eq!(back.favicon, None);
    assert_eq!(back.live.theme_color, None);
    assert!(back.live.can_go_forward, "Chromium's forward entry is kept");
    assert!(!back.live.can_go_back);
    assert_eq!(
        h.app.internal_page_of(&tab),
        Some(ardia_ui::InternalPage::NewTab)
    );
    h.app.go_forward(tab.clone());
    h.pump_until(|h| h.url(&tab) == "https://a.example/");
    h.settle();
    let forward = h.live(&tab);
    assert_eq!(forward.display_title(), "a.example");
    assert!(forward.live.can_go_back);
    assert!(!forward.live.can_go_forward);
    h.app.go_back(tab.clone());
    h.pump_until(|h| h.url(&tab) == ardia_state::tabs::NEW_TAB_ADDRESS);
}

#[test]
fn a_custom_home_reported_as_chromiums_new_tab_page_shows_ardias() {
    let h = Harness::new();
    h.list(false, true);
    h.listed_now();
    let (tab, engine_tab) = h.engine_opens("https://home.example/");
    h.settings(SettingsPatch::new().set("newTabUrl", "https://home.example/"));
    h.settle();
    h.engine
        .set_page(engine_tab, "chrome://newtab/", false)
        .expect("page");
    h.engine.emit(EngineEvent::UrlChanged {
        tab: engine_tab,
        url: "chrome://newtab/".into(),
    });
    h.pump_until(|h| h.url(&tab) != "https://home.example/");
    assert_eq!(h.url(&tab), ardia_state::tabs::NEW_TAB_ADDRESS);
}

#[test]
fn an_extension_override_reached_through_history_shows_the_extensions_page() {
    let h = Harness::new();
    h.list(true, true);
    h.listed_now();
    let (tab, engine_tab) = h.engine_opens(&dial_page());
    h.engine
        .set_page(engine_tab, "https://a.example/", false)
        .expect("page");
    h.engine.emit(EngineEvent::UrlChanged {
        tab: engine_tab,
        url: "https://a.example/".into(),
    });
    h.pump_until(|h| h.url(&tab) == "https://a.example/");
    h.engine.emit(EngineEvent::TitleChanged {
        tab: engine_tab,
        title: "A".into(),
    });
    h.pump_until(|h| h.live(&tab).title == "A");
    h.app
        .store()
        .dispatch(Action::UpdatePage {
            tab: tab.clone(),
            update: ardia_state::actions::PageUpdate {
                favicon: Some(Some("data:image/png;base64,AA==".into())),
                theme_color: Some(ardia_theme::RgbaColor::parse("#ff0000")),
                ..Default::default()
            },
        })
        .expect("the site's look");
    h.engine
        .set_page_look(
            engine_tab,
            Some("https://a.example/favicon.ico"),
            Some("#00ff00"),
        )
        .expect("the engine's stale look");
    h.engine
        .set_page(engine_tab, "chrome://newtab/", true)
        .expect("page");
    h.engine.emit(EngineEvent::UrlChanged {
        tab: engine_tab,
        url: "chrome://newtab/".into(),
    });
    h.pump_until(|h| h.url(&tab) != "https://a.example/");
    assert_eq!(h.url(&tab), dial_page());
    let shown = h.live(&tab);
    assert_eq!(shown.title, SPEED_DIAL, "the extension page's own title");
    assert!(shown.live.loading, "the engine's loading state");
    assert_eq!(shown.favicon, None, "the site's icon is gone");
    assert_eq!(shown.live.theme_color, None, "the site's color is gone");
    assert_eq!(shown.live.icon_theme, None);
}

#[test]
fn chromiums_new_tab_title_never_reaches_a_page_or_a_resynced_new_tab() {
    let h = Harness::new();
    h.list(false, true);
    h.listed_now();
    let (page, page_engine) = h.engine_opens("https://a.example/");
    h.settle();
    h.engine.emit(EngineEvent::ShownTitleChanged {
        tab: page_engine,
        title: "New Tab".into(),
        url: "chrome://newtab/".into(),
    });
    h.settle();
    assert_eq!(h.title(&page), "a.example");
    let (blank, _) = h.engine_opens("chrome://newtab/");
    h.settle();
    h.engine.emit(EngineEvent::EventsDropped {
        count: 1,
        resync: true,
    });
    h.settle();
    assert_eq!(h.url(&blank), "");
    assert_eq!(h.title(&blank), "New Tab");
    assert_eq!(h.live(&blank).title, "");
}

#[test]
fn a_tab_the_engine_opens_at_chromiums_new_tab_page_opens_a_custom_home() {
    let h = Harness::new();
    h.list(false, true);
    h.listed_now();
    h.settings(SettingsPatch::new().set("newTabUrl", "https://home.example/"));
    let (tab, _) = h.engine_opens("chrome://newtab/");
    h.pump_until(|h| h.url(&tab) == "https://home.example/");
}

#[test]
fn a_tab_the_engine_opens_follows_its_own_profiles_new_tab_page() {
    let h = Harness::new();
    let first_folder: Arc<Mutex<Option<String>>> = Arc::default();
    let (dial, cadran) = (h.dial.clone(), h.cadran.clone());
    let seen = Arc::clone(&first_folder);
    h.engine
        .set_service_handler("ac_extensions_list", move |folder, _| {
            let personal = seen.lock().get_or_insert_with(|| folder.to_owned()) == folder;
            Ok(json!({"extensions": [
                {"id": SPEED_DIAL, "name": "Speed Dial", "enabled": personal, "path": dial},
                {"id": CADRAN, "name": "Cadran", "enabled": true, "path": cadran},
            ]}))
        });
    h.listed_now();
    let window = h.window();
    let personal = h
        .app
        .store()
        .snapshot()
        .window(window.as_str())
        .unwrap()
        .profile_id
        .clone();
    let work = h
        .app
        .dispatch_action(Action::CreateProfile {
            name: "Work".into(),
            color: None,
            icon: None,
        })
        .expect("a profile")
        .profile
        .expect("a profile id");
    h.app
        .dispatch_action(Action::SwitchProfile {
            window: window.clone(),
            profile: work.clone(),
        })
        .expect("switched");
    h.listed_now();
    assert_eq!(
        h.app.new_tab_home(&window).url,
        None,
        "Work has no extension page"
    );
    let (tab, _) = h.engine_opens_in("chrome://newtab/", false);
    assert_eq!(h.live(&tab).profile_id, personal);
    assert_eq!(
        h.app
            .store()
            .snapshot()
            .window(window.as_str())
            .map(|w| w.profile_id.clone()),
        Some(work)
    );
    h.pump_until(|h| h.url(&tab) == dial_page());
}

#[test]
fn chromiums_new_tab_page_after_an_unfinished_navigation_shows_ardias() {
    let h = Harness::new();
    h.list(false, true);
    h.listed_now();
    let (tab, engine_tab) = h.engine_opens("https://a.example/");
    h.engine
        .set_page(engine_tab, "chrome://newtab/", false)
        .expect("page");
    h.engine.emit(EngineEvent::UrlChanged {
        tab: engine_tab,
        url: "chrome://newtab/".into(),
    });
    h.pump_until(|h| h.url(&tab) == ardia_state::tabs::NEW_TAB_ADDRESS);
    h.app
        .store()
        .dispatch(Action::Navigate {
            tab: tab.clone(),
            input: "https://b.example/".into(),
        })
        .expect("navigate");
    assert!(h.live(&tab).live.navigation.is_some());
    h.engine.emit(EngineEvent::UrlChanged {
        tab: engine_tab,
        url: "chrome://newtab/".into(),
    });
    h.settle();
    assert_eq!(h.live(&tab).live.navigation, None);
    assert_eq!(h.url(&tab), ardia_state::tabs::NEW_TAB_ADDRESS);
    assert_eq!(
        h.app.internal_page_of(&tab),
        Some(ardia_ui::InternalPage::NewTab)
    );
}

#[test]
fn a_page_opened_tab_that_lands_on_chromiums_new_tab_page_opens_the_extensions_page() {
    let h = Harness::new();
    h.list(true, true);
    h.listed_now();
    let (_, opener) = h.engine_opens("https://a.example/");
    let window = h.app.engine_window(&h.window()).expect("engine window");
    let link = h
        .engine
        .simulate_link_tab(window, opener, "foreground_tab")
        .expect("link tab");
    h.settle();
    h.engine
        .set_page(link, "chrome://newtab/", false)
        .expect("page");
    h.engine.emit(EngineEvent::UrlChanged {
        tab: link,
        url: "chrome://newtab/".into(),
    });
    h.pump_until(|h| h.listed_as(link).is_some());
    let tab = h.listed_as(link).expect("listed");
    h.pump_until(|h| h.url(&tab) == dial_page());
}

#[test]
fn history_opened_over_chromiums_new_tab_page_stays_through_resync_and_url_events() {
    let h = Harness::new();
    h.list(false, true);
    h.listed_now();
    let (tab, engine_tab) = h.engine_opens("chrome://newtab/");
    h.settle();
    h.app
        .dispatch_action(Action::Navigate {
            tab: tab.clone(),
            input: "ardia://history".into(),
        })
        .expect("history");
    h.pump_until(|h| h.url(&tab) == "ardia://history");
    h.engine.emit(EngineEvent::EventsDropped {
        count: 1,
        resync: true,
    });
    h.settle();
    assert_eq!(h.url(&tab), "ardia://history", "a resync keeps History");
    h.engine.emit(EngineEvent::UrlChanged {
        tab: engine_tab,
        url: "chrome://newtab/".into(),
    });
    h.settle();
    assert_eq!(
        h.url(&tab),
        "ardia://history",
        "a New Tab event keeps History"
    );
}

#[test]
fn a_blank_engine_tab_that_reaches_chromiums_new_tab_page_opens_the_extensions_page() {
    let h = Harness::new();
    h.list(true, true);
    h.listed_now();
    let (tab, engine_tab) = h.engine_opens("");
    h.settle();
    assert_eq!(h.url(&tab), "");
    h.engine
        .set_page(engine_tab, "chrome://newtab/", false)
        .expect("page");
    h.engine.emit(EngineEvent::UrlChanged {
        tab: engine_tab,
        url: "chrome://newtab/".into(),
    });
    h.pump_until(|h| h.url(&tab) == dial_page());
}

#[test]
fn a_late_extension_list_reaches_a_new_tab_shown_at_ardias_address() {
    let h = Harness::new();
    let window = h.window();
    let tab = h
        .app
        .dispatch_action(Action::NewTab {
            window: window.clone(),
            tab: NewTab {
                url: Some("chrome://newtab/".into()),
                ..NewTab::default()
            },
        })
        .expect("new tab")
        .tab
        .expect("a tab");
    h.settle();
    assert_eq!(h.url(&tab), ardia_state::tabs::NEW_TAB_ADDRESS);
    h.app.settle_new_tab_home(&window, &tab);
    h.settle();
    h.arrive(true, true);
    h.pump_until(|h| h.url(&tab) == dial_page());
}

#[test]
fn leaving_chromiums_new_tab_page_keeps_the_same_batchs_history_flags() {
    let h = Harness::new();
    h.list(false, true);
    h.listed_now();
    let (tab, engine_tab) = h.engine_opens("https://a.example/");
    h.engine
        .set_page(engine_tab, "chrome://newtab/", false)
        .expect("page");
    h.engine.emit(EngineEvent::UrlChanged {
        tab: engine_tab,
        url: "chrome://newtab/".into(),
    });
    h.pump_until(|h| h.url(&tab) == ardia_state::tabs::NEW_TAB_ADDRESS);
    h.settle();
    assert!(!h.live(&tab).live.can_go_back);
    h.engine
        .set_page(engine_tab, "https://b.example/", false)
        .expect("page");
    h.engine.emit(EngineEvent::UrlChanged {
        tab: engine_tab,
        url: "https://b.example/".into(),
    });
    h.engine.emit(EngineEvent::NavigationStateChanged {
        tab: engine_tab,
        can_go_back: true,
        can_go_forward: false,
    });
    h.settle();
    assert_eq!(h.url(&tab), "https://b.example/");
    assert!(h.live(&tab).live.can_go_back, "the same batch's flags land");
}

#[test]
fn a_resync_that_finds_a_blank_tab_on_chromiums_new_tab_page_opens_the_extensions_page() {
    let h = Harness::new();
    h.list(true, true);
    h.listed_now();
    let (tab, engine_tab) = h.engine_opens("");
    h.settle();
    assert_eq!(h.url(&tab), "");
    h.engine
        .set_page(engine_tab, "chrome://newtab/", false)
        .expect("page");
    h.engine.emit(EngineEvent::EventsDropped {
        count: 1,
        resync: true,
    });
    h.pump_until(|h| h.url(&tab) == dial_page());
}

#[test]
fn an_extension_new_tab_that_commits_after_chromiums_address_shows_the_extensions_page() {
    let h = Harness::new();
    h.list(true, true);
    h.listed_now();
    let (tab, engine_tab) = h.engine_opens("https://a.example/");
    h.engine
        .set_page(engine_tab, "chrome://newtab/", true)
        .expect("page");
    h.engine.emit(EngineEvent::UrlChanged {
        tab: engine_tab,
        url: "chrome://newtab/".into(),
    });
    h.pump_until(|h| h.url(&tab) == ardia_state::tabs::NEW_TAB_ADDRESS);
    h.engine
        .set_committed_page(engine_tab, &dial_page())
        .expect("committed");
    let own_icon = format!("chrome-extension://{SPEED_DIAL}/icon.png");
    h.engine
        .set_page_look(engine_tab, Some(&own_icon), None)
        .expect("the extension's icon");
    h.engine
        .emit(EngineEvent::DocumentCommitted { tab: engine_tab });
    h.pump_until(|h| h.url(&tab) == dial_page());
    assert_eq!(h.live(&tab).favicon.as_deref(), Some(own_icon.as_str()));
    h.engine.emit(EngineEvent::TitleChanged {
        tab: engine_tab,
        title: "Speed Dial".into(),
    });
    h.pump_until(|h| h.live(&tab).title == "Speed Dial");
}

#[test]
fn an_extension_page_left_for_chromiums_new_tab_page_waits_for_the_next_commit() {
    let h = Harness::new();
    h.list(true, true);
    h.listed_now();
    let options = format!("chrome-extension://{SPEED_DIAL}/options.html");
    let (tab, engine_tab) = h.engine_opens(&options);
    assert_eq!(h.url(&tab), options);
    h.engine
        .set_page(engine_tab, "chrome://newtab/", true)
        .expect("page");
    h.engine.emit(EngineEvent::UrlChanged {
        tab: engine_tab,
        url: "chrome://newtab/".into(),
    });
    h.settle();
    assert_eq!(h.url(&tab), options, "nothing has committed yet");
    h.engine
        .set_committed_page(engine_tab, "chrome://newtab/")
        .expect("committed");
    h.engine
        .emit(EngineEvent::DocumentCommitted { tab: engine_tab });
    h.pump_until(|h| h.url(&tab) == ardia_state::tabs::NEW_TAB_ADDRESS);
    assert_eq!(
        h.app.internal_page_of(&tab),
        Some(ardia_ui::InternalPage::NewTab)
    );
}

#[test]
fn an_extension_new_tab_committed_before_chromiums_address_keeps_its_updates() {
    let h = Harness::new();
    h.list(true, true);
    h.listed_now();
    let (tab, engine_tab) = h.engine_opens("https://a.example/");
    h.engine
        .set_page(engine_tab, "chrome://newtab/", true)
        .expect("page");
    h.engine
        .set_committed_page(engine_tab, &dial_page())
        .expect("committed");
    h.engine
        .emit(EngineEvent::DocumentCommitted { tab: engine_tab });
    h.pump_until(|h| h.url(&tab) == dial_page());
    h.engine.emit(EngineEvent::UrlChanged {
        tab: engine_tab,
        url: "chrome://newtab/".into(),
    });
    h.settle();
    assert_eq!(h.url(&tab), dial_page());
    let icon = format!("chrome-extension://{SPEED_DIAL}/icon.png");
    h.engine.emit(EngineEvent::TitleChanged {
        tab: engine_tab,
        title: "Speed Dial".into(),
    });
    h.engine.emit(EngineEvent::FaviconChanged {
        tab: engine_tab,
        url: Some(icon.clone()),
    });
    h.engine.emit(EngineEvent::ThemeColorChanged {
        tab: engine_tab,
        color: Some("#0000ff".into()),
    });
    assert!(h.live(&tab).live.loading, "the snapshot is still loading");
    h.engine.emit(EngineEvent::LoadingChanged {
        tab: engine_tab,
        loading: false,
    });
    h.engine.emit(EngineEvent::ProgressChanged {
        tab: engine_tab,
        progress: 0.5,
    });
    h.pump_until(|h| h.live(&tab).title == "Speed Dial");
    h.settle();
    let shown = h.live(&tab);
    assert_eq!(shown.url, dial_page());
    assert_eq!(shown.favicon.as_deref(), Some(icon.as_str()));
    assert!(shown.live.theme_color.is_some());
    assert!(!shown.live.loading);
    assert!((shown.live.progress - 0.5).abs() < 1e-6);
}

#[test]
fn an_extension_page_left_for_another_extensions_new_tab_shows_that_page() {
    let h = Harness::new();
    h.list(true, true);
    h.listed_now();
    let options = format!("chrome-extension://{CADRAN}/options.html");
    let (tab, engine_tab) = h.engine_opens(&options);
    h.app
        .store()
        .dispatch(Action::UpdatePage {
            tab: tab.clone(),
            update: ardia_state::actions::PageUpdate {
                favicon: Some(Some(format!("chrome-extension://{CADRAN}/icon.png"))),
                theme_color: Some(ardia_theme::RgbaColor::parse("#ff0000")),
                ..Default::default()
            },
        })
        .expect("the options page's look");
    h.engine
        .set_page(engine_tab, "chrome://newtab/", true)
        .expect("page");
    h.engine.emit(EngineEvent::UrlChanged {
        tab: engine_tab,
        url: "chrome://newtab/".into(),
    });
    h.settle();
    assert_eq!(h.url(&tab), options);
    h.engine
        .set_committed_page(engine_tab, &dial_page())
        .expect("committed");
    h.engine
        .emit(EngineEvent::DocumentCommitted { tab: engine_tab });
    h.pump_until(|h| h.url(&tab) == dial_page());
    let shown = h.live(&tab);
    assert_eq!(shown.favicon, None);
    assert_eq!(shown.live.theme_color, None);
}

#[test]
fn a_blank_tab_whose_new_tab_commits_before_its_address_opens_the_extensions_page() {
    let h = Harness::new();
    h.list(true, true);
    h.listed_now();
    let (tab, engine_tab) = h.engine_opens("");
    h.settle();
    assert_eq!(h.url(&tab), "");
    h.engine
        .set_page(engine_tab, "chrome://newtab/", false)
        .expect("page");
    h.engine
        .set_committed_page(engine_tab, "chrome://newtab/")
        .expect("committed");
    h.engine
        .emit(EngineEvent::DocumentCommitted { tab: engine_tab });
    h.engine.emit(EngineEvent::UrlChanged {
        tab: engine_tab,
        url: "chrome://newtab/".into(),
    });
    h.pump_until(|h| h.url(&tab) == dial_page());
}

#[test]
fn a_resync_refreshes_an_extension_new_tab_pages_progress() {
    let h = Harness::new();
    h.list(true, true);
    h.listed_now();
    let (tab, engine_tab) = h.engine_opens(&dial_page());
    h.settle();
    h.engine
        .set_page(engine_tab, "chrome://newtab/", true)
        .expect("page");
    h.engine.set_progress(engine_tab, 0.25).expect("progress");
    h.engine.emit(EngineEvent::EventsDropped {
        count: 1,
        resync: true,
    });
    h.settle();
    let shown = h.live(&tab);
    assert_eq!(shown.url, dial_page());
    assert!(shown.live.loading);
    assert!((shown.live.progress - 0.25).abs() < 1e-6);
}
