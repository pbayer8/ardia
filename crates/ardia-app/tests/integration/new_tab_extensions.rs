use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ardia_app::{AppCoordinator, CoordinatorConfig};
use ardia_engine::{BrowserEngine, EngineEvent, EngineTabId, MockBrowserEngine, ServiceEvent};
use ardia_state::actions::{Action, PageUpdate};
use ardia_state::ids::IdGen;
use ardia_state::persistence::session::{LoadOptions, SessionData};
use ardia_state::settings::SettingsPatch;
use ardia_state::tabs::NEW_TAB_ADDRESS;
use ardia_state::windows::{CommandBarPlacementState, CommandBarState, WindowKind};
use ardia_state::{BrowserState, BrowserStore, NewTab, TabId, WindowId};
use ardia_ui::{InternalPage, UiHost};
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

fn dial_page() -> String {
    format!("chrome-extension://{SPEED_DIAL}/dial.html")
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

    fn ready(dial_enabled: bool, cadran_enabled: bool) -> Harness {
        let h = Harness::new();
        h.list(dial_enabled, cadran_enabled);
        h.listed_now();
        h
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

    fn navigate(&self, tab: &TabId, input: &str) {
        self.app
            .dispatch_action(Action::Navigate {
                tab: tab.clone(),
                input: input.into(),
            })
            .expect("navigate");
    }

    fn command_new_tab(&self, window: &WindowId) -> TabId {
        let home = self.app.new_tab_home(window);
        let tab = self
            .app
            .dispatch_action(Action::NewTab {
                window: window.clone(),
                tab: NewTab {
                    url: home.url.clone(),
                    ..NewTab::default()
                },
            })
            .expect("new tab")
            .tab
            .expect("a tab");
        self.app.opened_new_tab_home(&tab, &home);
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

    fn listed_as(&self, engine_tab: EngineTabId) -> Option<TabId> {
        let engine_tab = engine_tab.to_string();
        self.app
            .store()
            .snapshot()
            .tabs
            .values()
            .find(|t| t.live.engine_tab_id.as_deref() == Some(engine_tab.as_str()))
            .map(|t| t.id.clone())
    }

    fn engine_opens(&self, url: &str) -> (TabId, EngineTabId) {
        self.engine_opens_in(url, true)
    }

    fn engine_opens_in(&self, url: &str, foreground: bool) -> (TabId, EngineTabId) {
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

    fn emit_url(&self, tab: EngineTabId, url: &str) {
        self.engine.emit(EngineEvent::UrlChanged {
            tab,
            url: url.into(),
        });
    }

    fn set_page_url(&self, tab: EngineTabId, url: &str, loading: bool) {
        self.engine.set_page(tab, url, loading).expect("page");
        self.emit_url(tab, url);
    }

    fn commit(&self, tab: EngineTabId, url: &str) {
        self.engine.set_committed_page(tab, url).expect("committed");
        self.engine.emit(EngineEvent::DocumentCommitted { tab });
    }

    fn resync(&self) {
        self.engine.emit(EngineEvent::EventsDropped {
            count: 1,
            resync: true,
        });
    }

    fn set_store_look(&self, tab: &TabId, favicon: &str, color: &str) {
        self.app
            .store()
            .dispatch(Action::UpdatePage {
                tab: tab.clone(),
                update: PageUpdate {
                    favicon: Some(Some(favicon.into())),
                    theme_color: Some(ardia_theme::RgbaColor::parse(color)),
                    ..Default::default()
                },
            })
            .expect("page look");
    }
}

#[test]
fn extension_new_tab_settings_and_window_modes() {
    let h = Harness::ready(true, true);
    let main = h.window();
    let tab = h.command_new_tab(&main);
    assert_eq!(h.url(&tab), dial_page(), "⌘T");
    assert_eq!(
        h.app.extension_new_tab_page(&main, &tab).as_deref(),
        Some(dial_page().as_str()),
        "only the extension's own new tab override counts"
    );
    let home = h.home_window();
    assert_eq!(h.url(&home), dial_page(), "a new window");
    let home_window = h.live(&home).window_id;
    assert_eq!(
        h.app.extension_new_tab_page(&home_window, &home).as_deref(),
        Some(dial_page().as_str()),
        "a new window opens on the extension's own new tab override"
    );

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
    assert_eq!((choice.url, choice.waits), (None, false), "private window");
    assert_eq!(
        h.app.new_tab_home(&main).url.as_deref(),
        Some(dial_page().as_str())
    );
    h.settings(SettingsPatch::new().set("newTabOpens", "commandBar"));
    assert_eq!(h.app.new_tab_home(&main).url, None, "Command Bar mode");

    let disabled = Harness::ready(false, true);
    let tab = disabled.command_new_tab(&disabled.window());
    assert_eq!(disabled.url(&tab), "", "a disabled extension");
    assert_eq!(
        disabled
            .app
            .extension_new_tab_page(&disabled.window(), &tab),
        None
    );

    let cadran_url = format!("chrome-extension://{CADRAN}/app/app.html");
    for (cadran_enabled, expected) in [(true, Some(cadran_url.as_str())), (false, None)] {
        let h = Harness::new();
        h.list(true, cadran_enabled);
        h.settings(SettingsPatch::new().set("newTabUrl", cadran_url.as_str()));
        h.listed_now();
        assert_eq!(h.app.new_tab_home(&h.window()).url.as_deref(), expected);
        let tab = h.command_new_tab(&h.window());
        assert_eq!(
            h.app.extension_new_tab_page(&h.window(), &tab),
            None,
            "a typed extension address is not the extension's own new tab override"
        );
        if !cadran_enabled {
            h.settings(SettingsPatch::new().set("newTabUrl", "https://home.example/"));
            assert_eq!(
                h.app.new_tab_home(&h.window()).url.as_deref(),
                Some("https://home.example/"),
                "a web address wins"
            );
        }
    }
}

#[test]
fn a_direct_visit_to_the_override_address_shows_the_address() {
    let _scope = ardia_app::control_scope::ControlScope::isolated();
    let h = Harness::ready(true, true);
    let main = h.window();
    let page = h.command_new_tab(&main);
    assert_eq!(h.url(&page), dial_page());
    assert_eq!(
        h.app.extension_new_tab_page(&main, &page).as_deref(),
        Some(dial_page().as_str()),
        "⌘T opens the extension's own new tab override"
    );

    let typed = h
        .app
        .dispatch_action(Action::NewTab {
            window: main.clone(),
            tab: NewTab::default(),
        })
        .expect("a blank tab")
        .tab
        .expect("a tab");
    h.navigate(&typed, &dial_page());
    assert_eq!(h.url(&typed), dial_page());
    assert_eq!(
        h.app.extension_new_tab_page(&main, &typed),
        None,
        "typing the override address into a tab is an ordinary visit"
    );

    let opened = h
        .app
        .dispatch_action(Action::NewTab {
            window: main.clone(),
            tab: NewTab {
                url: Some(dial_page()),
                ..NewTab::default()
            },
        })
        .expect("a tab at the override address")
        .tab
        .expect("a tab");
    assert_eq!(h.url(&opened), dial_page());
    assert_eq!(
        h.app.extension_new_tab_page(&main, &opened),
        None,
        "opening the override address directly is an ordinary visit"
    );

    h.navigate(&page, "https://a.example/");
    assert_eq!(
        h.app.extension_new_tab_page(&main, &page).as_deref(),
        Some(dial_page().as_str()),
        "Back from a typed site still returns to the extension's new tab page"
    );
    h.navigate(&page, &format!("  {}  ", dial_page()));
    assert_eq!(
        h.app.extension_new_tab_page(&main, &page),
        None,
        "navigating the new tab page to its own address shows that address"
    );

    let dotted = h.command_new_tab(&main);
    assert!(h.app.extension_new_tab_page(&main, &dotted).is_some());
    h.navigate(
        &dotted,
        &format!("chrome-extension://{SPEED_DIAL}/./dial.html"),
    );
    assert_eq!(
        h.app.extension_new_tab_page(&main, &dotted),
        None,
        "an equivalent spelling of the override address is a direct visit too"
    );
}

#[test]
fn reset_pinned_tab_returns_to_the_extensions_own_new_tab_page() {
    let _scope = ardia_app::control_scope::ControlScope::isolated();
    let h = Harness::ready(true, true);
    let main = h.window();
    let tab = h.command_new_tab(&main);
    h.app
        .dispatch_action(Action::PinTabs {
            tabs: vec![tab.clone()],
            pin: Some(ardia_state::model::TabPin::Row),
        })
        .expect("pin");
    assert_eq!(
        h.live(&tab).pinned_url.as_deref(),
        Some(dial_page().as_str())
    );
    h.navigate(&tab, "https://a.example/");
    h.app
        .dispatch_action(Action::UpdatePage {
            tab: tab.clone(),
            update: PageUpdate {
                url: Some("https://a.example/".into()),
                ..Default::default()
            },
        })
        .expect("the site loads");
    h.app
        .dispatch_action(Action::ReturnToPinnedUrl { tab: tab.clone() })
        .expect("reset pinned tab");
    assert_eq!(
        h.app.extension_new_tab_page(&main, &tab).as_deref(),
        Some(dial_page().as_str()),
        "Reset Pinned Tab is not a typed visit to the override address"
    );
}

#[test]
fn a_changed_override_neither_hides_nor_keeps_a_direct_visit_to_the_new_page() {
    let _scope = ardia_app::control_scope::ControlScope::isolated();
    let h = Harness::ready(true, true);
    let main = h.window();
    let old = h.command_new_tab(&main);
    assert_eq!(h.url(&old), dial_page());

    let cadran_page = format!("chrome-extension://{CADRAN}/app/app.html");
    manifest(Path::new(&h.cadran), Some("app/app.html"));
    h.arrive(false, true);
    h.pump_until(|h| h.app.new_tab_home(&main).url.as_deref() == Some(cadran_page.as_str()));
    assert_eq!(
        h.app.extension_new_tab_page(&main, &old).as_deref(),
        Some(dial_page().as_str()),
        "the old tab remembers the page it opened, not the new override"
    );

    h.navigate(&old, &cadran_page);
    assert_eq!(
        h.app.extension_new_tab_page(&main, &old),
        None,
        "typing the new override address into the old tab is a direct visit"
    );
}

#[test]
fn late_extension_list_settles_eligible_waiting_tabs_and_respects_deadline() {
    let h = Harness::new();
    let main = h.window();
    let first = h.home_window();
    let typed = h.home_window();
    let drafting = h.command_new_tab(&main);
    let untouched = h.command_new_tab(&main);
    let barred = h.home_window();
    let ardia_nt = h
        .app
        .dispatch_action(Action::NewTab {
            window: main.clone(),
            tab: NewTab {
                url: Some("chrome://newtab/".into()),
                ..NewTab::default()
            },
        })
        .expect("new tab")
        .tab
        .expect("a tab");
    assert_eq!(h.url(&first), "", "no list yet: the New Tab page");
    h.app.cancel_late_new_tab_home(&drafting);
    h.navigate(&typed, "https://typed.example/");
    let barred_window = h.live(&barred).window_id;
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
    assert_eq!(h.url(&ardia_nt), NEW_TAB_ADDRESS);
    h.app.settle_new_tab_home(&main, &ardia_nt);
    h.settle();
    h.arrive(true, true);
    h.pump_until(|h| h.url(&first) == dial_page() && h.url(&ardia_nt) == dial_page());
    h.settle();
    assert_eq!(h.url(&typed), "https://typed.example/");
    assert_eq!(h.url(&drafting), "");
    assert_eq!(h.url(&barred), "");
    assert_eq!(h.url(&untouched), dial_page());

    let late = Harness::new();
    let stale = late.home_window();
    std::thread::sleep(Duration::from_millis(3100));
    late.arrive(true, true);
    late.listed_now();
    late.settle();
    assert_eq!(late.url(&stale), "");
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
    assert_eq!(h.url(&first), "");
    h.settle();
    h.arrive(true, true);
    h.pump_until(|h| h.url(&first) == dial_page());
    h.app
        .dispatch_action(Action::CloseWindow { window: launch })
        .expect("close");
    h.app
        .dispatch_action(Action::ClearRecentlyClosed { window: None })
        .expect("forget");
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
    assert_eq!(h.url(&h.active(&reopened)), dial_page());
}

#[test]
fn engine_opened_and_navigated_chromium_new_tab_targets_resolve_properly() {
    let h = Harness::ready(false, true);
    let (blank, blank_et) = h.engine_opens("chrome://newtab/");
    h.settle();
    assert_eq!(h.url(&blank), "");
    assert_eq!(h.title(&blank), "New Tab");
    h.emit_url(blank_et, "chrome://newtab/");
    h.settle();
    assert_eq!(h.url(&blank), "");
    h.resync();
    h.settle();
    assert_eq!(
        (
            h.url(&blank).as_str(),
            h.title(&blank).as_str(),
            h.live(&blank).title.as_str()
        ),
        ("", "New Tab", "")
    );

    let (page, page_et) = h.engine_opens("https://a.example/");
    h.settle();
    h.engine.emit(EngineEvent::ShownTitleChanged {
        tab: page_et,
        title: "New Tab".into(),
        url: "chrome://newtab/".into(),
    });
    h.settle();
    assert_eq!(h.title(&page), "a.example");
    h.set_page_url(page_et, "chrome://newtab/", false);
    h.pump_until(|h| h.url(&page) == NEW_TAB_ADDRESS);
    assert_eq!(h.app.internal_page_of(&page), Some(InternalPage::NewTab));
    assert_eq!(h.title(&page), "New Tab");

    let (typed_nt, _) = h.engine_opens("https://a.example/");
    h.navigate(&typed_nt, "chrome://newtab");
    h.pump_until(|h| h.url(&typed_nt) == NEW_TAB_ADDRESS);
    assert_eq!(
        h.app.internal_page_of(&typed_nt),
        Some(InternalPage::NewTab)
    );

    let (unfinished, unfinished_et) = h.engine_opens("https://a.example/");
    h.set_page_url(unfinished_et, "chrome://newtab/", false);
    h.pump_until(|h| h.url(&unfinished) == NEW_TAB_ADDRESS);
    h.app
        .store()
        .dispatch(Action::Navigate {
            tab: unfinished.clone(),
            input: "https://b.example/".into(),
        })
        .expect("navigate");
    assert!(h.live(&unfinished).live.navigation.is_some());
    h.emit_url(unfinished_et, "chrome://newtab/");
    h.settle();
    assert_eq!(h.live(&unfinished).live.navigation, None);
    assert_eq!(h.url(&unfinished), NEW_TAB_ADDRESS);
    assert_eq!(
        h.app.internal_page_of(&unfinished),
        Some(InternalPage::NewTab)
    );

    let (custom_home, custom_et) = h.engine_opens("https://home.example/");
    h.settings(SettingsPatch::new().set("newTabUrl", "https://home.example/"));
    h.settle();
    let (opened_custom, _) = h.engine_opens("chrome://newtab/");
    h.pump_until(|h| h.url(&opened_custom) == "https://home.example/");
    h.set_page_url(custom_et, "chrome://newtab/", false);
    h.pump_until(|h| h.url(&custom_home) != "https://home.example/");
    assert_eq!(h.url(&custom_home), NEW_TAB_ADDRESS);
}

#[test]
fn engine_opened_blank_link_and_resync_tabs_open_the_extensions_page() {
    let h = Harness::ready(true, true);
    let (upper, _) = h.engine_opens("CHROME://NEWTAB");
    h.pump_until(|h| h.url(&upper) == dial_page());

    let cmd = h.command_new_tab(&h.window());
    assert_eq!(h.url(&cmd), dial_page());
    h.pump_until(|h| h.app.engine_tab(&cmd).is_some());
    let cmd_et = h.app.engine_tab(&cmd).expect("engine tab");
    h.emit_url(cmd_et, "chrome://newtab/");
    h.settle();
    assert_eq!(h.url(&cmd), dial_page());

    let (_, opener) = h.engine_opens("https://a.example/");
    let engine_win = h.app.engine_window(&h.window()).expect("engine window");
    let link = h
        .engine
        .simulate_link_tab(engine_win, opener, "foreground_tab")
        .expect("link tab");
    h.settle();
    h.set_page_url(link, "chrome://newtab/", false);
    h.pump_until(|h| h.listed_as(link).is_some());
    let link_tab = h.listed_as(link).expect("listed");
    h.pump_until(|h| h.url(&link_tab) == dial_page());

    for mode in ["url", "resync", "commit_before_url"] {
        let (blank, blank_et) = h.engine_opens("");
        h.settle();
        assert_eq!(h.url(&blank), "");
        h.engine
            .set_page(blank_et, "chrome://newtab/", false)
            .expect("page");
        match mode {
            "url" => h.emit_url(blank_et, "chrome://newtab/"),
            "resync" => h.resync(),
            _ => {
                h.commit(blank_et, "chrome://newtab/");
                h.emit_url(blank_et, "chrome://newtab/");
            }
        }
        h.pump_until(|h| h.url(&blank) == dial_page());
    }
}

#[test]
fn back_forward_history_and_batch_flags_across_chromiums_new_tab_page() {
    let h = Harness::ready(false, true);
    let (tab, engine_tab) = h.engine_opens("chrome://newtab/");
    h.settle();
    assert_eq!(h.url(&tab), "");
    h.navigate(&tab, "https://a.example/");
    h.pump_until(|h| h.url(&tab) == "https://a.example/" && h.live(&tab).live.can_go_back);
    h.engine.emit(EngineEvent::ThemeColorChanged {
        tab: engine_tab,
        color: Some("#ff0000".into()),
    });
    h.pump_until(|h| h.live(&tab).live.theme_color.is_some());
    h.app.go_back(tab.clone());
    h.pump_until(|h| h.url(&tab) == NEW_TAB_ADDRESS);
    h.settle();
    let back = h.live(&tab);
    assert_eq!(back.display_title(), "New Tab");
    assert_eq!(back.favicon, None);
    assert_eq!(back.live.theme_color, None);
    assert!(back.live.can_go_forward);
    assert!(!back.live.can_go_back);
    assert_eq!(h.app.internal_page_of(&tab), Some(InternalPage::NewTab));
    h.app.go_forward(tab.clone());
    h.pump_until(|h| h.url(&tab) == "https://a.example/");
    h.settle();
    let forward = h.live(&tab);
    assert_eq!(forward.display_title(), "a.example");
    assert!(forward.live.can_go_back);
    assert!(!forward.live.can_go_forward);
    h.app.go_back(tab.clone());
    h.pump_until(|h| h.url(&tab) == NEW_TAB_ADDRESS);

    let (hist, hist_et) = h.engine_opens("chrome://newtab/");
    h.settle();
    h.navigate(&hist, "ardia://history");
    h.pump_until(|h| h.url(&hist) == "ardia://history");
    h.resync();
    h.settle();
    assert_eq!(h.url(&hist), "ardia://history");
    h.emit_url(hist_et, "chrome://newtab/");
    h.settle();
    assert_eq!(h.url(&hist), "ardia://history");

    let (batch, batch_et) = h.engine_opens("https://a.example/");
    h.set_page_url(batch_et, "chrome://newtab/", false);
    h.pump_until(|h| h.url(&batch) == NEW_TAB_ADDRESS);
    h.settle();
    assert!(!h.live(&batch).live.can_go_back);
    h.set_page_url(batch_et, "https://b.example/", false);
    h.engine.emit(EngineEvent::NavigationStateChanged {
        tab: batch_et,
        can_go_back: true,
        can_go_forward: false,
    });
    h.settle();
    assert_eq!(h.url(&batch), "https://b.example/");
    assert!(h.live(&batch).live.can_go_back);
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
        .expect("profile")
        .profile
        .expect("profile id");
    h.app
        .dispatch_action(Action::SwitchProfile {
            window: window.clone(),
            profile: work.clone(),
        })
        .expect("switched");
    h.listed_now();
    assert_eq!(h.app.new_tab_home(&window).url, None);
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
fn extension_override_history_commits_and_resync_preserve_extension_state() {
    let h = Harness::ready(true, true);
    let own_icon = format!("chrome-extension://{SPEED_DIAL}/icon.png");

    let (tab, et) = h.engine_opens(&dial_page());
    h.set_page_url(et, "https://a.example/", false);
    h.pump_until(|h| h.url(&tab) == "https://a.example/");
    h.engine.emit(EngineEvent::TitleChanged {
        tab: et,
        title: "A".into(),
    });
    h.pump_until(|h| h.live(&tab).title == "A");
    h.set_store_look(&tab, "data:image/png;base64,AA==", "#ff0000");
    h.engine
        .set_page_look(et, Some("https://a.example/favicon.ico"), Some("#00ff00"))
        .expect("stale look");
    h.set_page_url(et, "chrome://newtab/", true);
    h.pump_until(|h| h.url(&tab) != "https://a.example/");
    assert_eq!(h.url(&tab), dial_page());
    let shown = h.live(&tab);
    assert_eq!(shown.title, SPEED_DIAL);
    assert!(shown.live.loading);
    assert_eq!(shown.favicon, None);
    assert_eq!(shown.live.theme_color, None);
    assert_eq!(shown.live.icon_theme, None);

    let (tab, et) = h.engine_opens("https://a.example/");
    h.set_page_url(et, "chrome://newtab/", true);
    h.pump_until(|h| h.url(&tab) == NEW_TAB_ADDRESS);
    h.engine
        .set_page_look(et, Some(&own_icon), None)
        .expect("icon");
    h.commit(et, &dial_page());
    h.pump_until(|h| h.url(&tab) == dial_page());
    assert_eq!(h.live(&tab).favicon.as_deref(), Some(own_icon.as_str()));
    h.engine.emit(EngineEvent::TitleChanged {
        tab: et,
        title: "Speed Dial".into(),
    });
    h.pump_until(|h| h.live(&tab).title == "Speed Dial");

    let options = format!("chrome-extension://{SPEED_DIAL}/options.html");
    let (tab, et) = h.engine_opens(&options);
    assert_eq!(h.url(&tab), options);
    h.set_page_url(et, "chrome://newtab/", true);
    h.settle();
    assert_eq!(h.url(&tab), options);
    h.commit(et, "chrome://newtab/");
    h.pump_until(|h| h.url(&tab) == NEW_TAB_ADDRESS);
    assert_eq!(h.app.internal_page_of(&tab), Some(InternalPage::NewTab));

    let (tab, et) = h.engine_opens("https://a.example/");
    h.engine
        .set_page(et, "chrome://newtab/", true)
        .expect("page");
    h.commit(et, &dial_page());
    h.pump_until(|h| h.url(&tab) == dial_page());
    h.emit_url(et, "chrome://newtab/");
    h.settle();
    assert_eq!(h.url(&tab), dial_page());
    h.engine.emit(EngineEvent::TitleChanged {
        tab: et,
        title: "Speed Dial".into(),
    });
    h.engine.emit(EngineEvent::FaviconChanged {
        tab: et,
        url: Some(own_icon.clone()),
    });
    h.engine.emit(EngineEvent::ThemeColorChanged {
        tab: et,
        color: Some("#0000ff".into()),
    });
    assert!(h.live(&tab).live.loading);
    h.engine.emit(EngineEvent::LoadingChanged {
        tab: et,
        loading: false,
    });
    h.engine.emit(EngineEvent::ProgressChanged {
        tab: et,
        progress: 0.5,
    });
    h.pump_until(|h| h.live(&tab).title == "Speed Dial");
    h.settle();
    let shown = h.live(&tab);
    assert_eq!(shown.url, dial_page());
    assert_eq!(shown.favicon.as_deref(), Some(own_icon.as_str()));
    assert!(shown.live.theme_color.is_some());
    assert!(!shown.live.loading);
    assert!((shown.live.progress - 0.5).abs() < 1e-6);

    let cadran_opts = format!("chrome-extension://{CADRAN}/options.html");
    let (tab, et) = h.engine_opens(&cadran_opts);
    h.set_store_look(
        &tab,
        &format!("chrome-extension://{CADRAN}/icon.png"),
        "#ff0000",
    );
    h.set_page_url(et, "chrome://newtab/", true);
    h.settle();
    assert_eq!(h.url(&tab), cadran_opts);
    h.commit(et, &dial_page());
    h.pump_until(|h| h.url(&tab) == dial_page());
    let shown = h.live(&tab);
    assert_eq!(shown.favicon, None);
    assert_eq!(shown.live.theme_color, None);

    let (tab, et) = h.engine_opens(&dial_page());
    h.settle();
    h.engine
        .set_page(et, "chrome://newtab/", true)
        .expect("page");
    h.engine.set_progress(et, 0.25).expect("progress");
    h.resync();
    h.settle();
    let shown = h.live(&tab);
    assert_eq!(shown.url, dial_page());
    assert!(shown.live.loading);
    assert!((shown.live.progress - 0.25).abs() < 1e-6);
}
