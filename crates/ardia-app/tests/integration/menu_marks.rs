use std::sync::Arc;

use ardia_app::{AppCoordinator, CoordinatorConfig};
use ardia_engine::{BrowserEngine, MockBrowserEngine};
use ardia_state::actions::{Action, NewTab};
use ardia_state::ids::IdGen;
use ardia_state::model::TabPin;
use ardia_state::persistence::session::{LoadOptions, SessionData};
use ardia_state::settings::SettingsPatch;
use ardia_state::windows::WindowKind;
use ardia_state::{BrowserState, BrowserStore, ProfileId, TabId, WindowId};
use ardia_ui::UiHost;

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
            IdGen::with_launch("menu-marks"),
        ));
        let engine: Arc<dyn BrowserEngine> = Arc::new(MockBrowserEngine::started());
        let app = AppCoordinator::new(store, engine, CoordinatorConfig::default());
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

    fn mains(&self) -> Vec<WindowId> {
        let state = self.state();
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

    fn window(&self) -> WindowId {
        self.mains()[0].clone()
    }

    fn settings(&self, patch: SettingsPatch) {
        self.app
            .dispatch_action(Action::UpdateSettings {
                patch,
                from_sync: false,
            })
            .unwrap();
        self.pump();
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
}

#[test]
fn page_command_marks_read_the_peek_when_commands_target_it() {
    let h = Harness::new();
    let window = h.window();
    h.open("ardia://history");
    h.app
        .dispatch_action(Action::OpenPeek {
            window,
            url: "https://peeked.example/".into(),
            source: None,
        })
        .unwrap();
    h.pump();

    assert!(h.app.command_enabled("hideElement", None));
    assert!(!h.app.command_enabled("showHiddenElements", None));
}

#[test]
fn settings_choices_and_toggles_are_checked_in_the_menu() {
    let h = Harness::new();
    let marks = h.app.menu_marks(&h.state());
    assert!(marks.is_checked("setAppearance", Some("auto")));
    assert!(!marks.is_checked("setAppearance", Some("dark")));
    assert!(marks.is_checked("setTabLayout", Some("sidebarLeft")));
    assert!(marks.is_checked("toggleTabLayout", None));
    assert!(marks.is_checked("setBookmarksBar", Some("never")));
    assert!(!marks.is_checked("toggleMinimalism", None));
    assert!(!marks.is_checked("toggleSidebar", None));

    h.settings(
        SettingsPatch::new()
            .set("appearance", "dark")
            .set("minimalismMode", true)
            .set("showFullUrl", true)
            .set("bookmarksBar", "always")
            .set("sidebarSide", "right"),
    );
    let marks = h.app.menu_marks(&h.state());
    assert!(marks.is_checked("setAppearance", Some("dark")));
    assert!(!marks.is_checked("setAppearance", Some("auto")));
    assert!(marks.is_checked("toggleMinimalism", None));
    assert!(marks.is_checked("toggleFullUrl", None));
    assert!(marks.is_checked("setBookmarksBar", Some("always")));
    assert!(marks.is_checked("setTabLayout", Some("sidebarRight")));
    assert!(!marks.is_checked("setTabLayout", Some("sidebarLeft")));

    h.settings(SettingsPatch::new().set("tabLayout", "top"));
    let marks = h.app.menu_marks(&h.state());
    assert!(marks.is_checked("setTabLayout", Some("top")));
    assert!(!marks.is_checked("toggleTabLayout", None));
    assert!(marks.is_disabled("toggleAddressBar", None));
}

#[test]
fn merge_all_windows_is_disabled_when_incognito_is_key() {
    let h = Harness::new();
    for kind in [WindowKind::Main, WindowKind::Incognito] {
        h.app
            .dispatch_action(Action::OpenWindow {
                kind,
                profile: None,
                url: None,
                frame: None,
            })
            .unwrap();
        h.pump();
    }
    assert!(h.mains().len() >= 2);
    assert!(!h.app.command_enabled("mergeAllWindows", None));
}

#[test]
fn page_and_window_commands_grey_out_where_they_cannot_run() {
    let h = Harness::new();
    assert!(!h.app.command_enabled("mergeAllWindows", None));
    assert!(!h.app.command_enabled("focusNextPane", None));
    assert!(!h.app.command_enabled("moveSplitPaneLeft", None));
    assert!(!h.app.command_enabled("stop", None));
    assert!(!h.app.command_enabled("togglePinnedFold", None));

    let empty = h
        .app
        .dispatch_action(Action::NewTab {
            window: h.window(),
            tab: NewTab::default(),
        })
        .unwrap()
        .tab
        .unwrap();
    h.app
        .dispatch_action(Action::ActivateTab { tab: empty })
        .unwrap();
    h.pump();
    assert!(!h.app.command_enabled("reload", None));
    assert!(!h.app.command_enabled("copyUrl", None));
    assert!(!h.app.command_enabled("hideElement", None));

    let page = h.open("https://example.com/");
    assert!(h.app.command_enabled("reload", None));
    assert!(h.app.command_enabled("copyUrl", None));
    assert!(h.app.command_enabled("hideElement", None));
    let profile = h.state().tab(page.as_str()).unwrap().profile_id.to_string();
    assert!(
        !h.app
            .command_enabled("moveTabToProfile", Some(profile.as_str()))
    );

    h.open("ardia://history");
    assert!(!h.app.command_enabled("reload", None));
    assert!(h.app.command_enabled("copyUrl", None));

    h.settings(SettingsPatch::new().set("showBookmarks", false));
    assert!(!h.app.command_enabled("bookmarkPage", None));
    assert!(!h.app.command_enabled("manageBookmarks", None));
}

#[test]
fn titles_follow_the_active_tab() {
    let h = Harness::new();
    let tab = h.open("https://pinned.example/");
    let marks = h.app.menu_marks(&h.state());
    assert_eq!(marks.title("togglePin", None), None);
    assert_eq!(
        marks.title("togglePinnedRow", None),
        Some("Move to Pinned in Personal")
    );

    h.app
        .dispatch_action(Action::SetPin {
            tab,
            pin: Some(TabPin::Row),
        })
        .unwrap();
    h.pump();
    let marks = h.app.menu_marks(&h.state());
    assert_eq!(marks.title("togglePin", None), Some("Unpin"));
    assert_eq!(
        marks.title("togglePin", Some("tile")),
        Some("Move to Top Apps")
    );
    assert_eq!(
        marks.title("togglePinnedRow", None),
        Some("Move out of Pinned")
    );
    assert!(h.app.command_enabled("togglePinnedFold", None));

    let bookmarks = h.state().bookmarks_of(&ProfileId::new("default")).cloned();
    if bookmarks.is_some() {
        h.app
            .dispatch_action(Action::AddBookmark {
                profile: ProfileId::new("default"),
                parent: None,
                title: "Pinned".into(),
                url: "https://pinned.example/".into(),
            })
            .unwrap();
        h.pump();
        let marks = h.app.menu_marks(&h.state());
        assert_eq!(marks.title("bookmarkPage", None), Some("Edit Bookmark…"));
    }
}

#[test]
fn with_a_peek_open_close_tab_closes_the_peek_and_page_marks_follow_the_tab_under_it() {
    let h = Harness::new();
    let under = h.open("https://under.example/");
    h.app
        .dispatch_action(Action::AddBookmark {
            profile: ProfileId::new("default"),
            parent: None,
            title: "Under".into(),
            url: "https://under.example/".into(),
        })
        .unwrap();
    h.app
        .dispatch_action(Action::OpenPeek {
            window: h.window(),
            url: "https://peeked.example/".into(),
            source: None,
        })
        .unwrap();
    h.pump();
    assert!(h.state().shown_peek(h.window().as_str()).is_some());
    let marks = h.app.menu_marks(&h.state());
    assert_eq!(marks.title("closeTab", None), Some("Close Peek"));
    if h.state().bookmarks_of(&ProfileId::new("default")).is_some() {
        assert_eq!(
            marks.title("bookmarkPage", None),
            Some("Edit Bookmark…"),
            "Bookmark This Page acts on the tab under the Peek, so its title does too"
        );
    }

    h.app.run_command("closeTab", None).unwrap();
    h.pump();
    let state = h.state();
    assert!(
        state.shown_peek(h.window().as_str()).is_none(),
        "the Peek closes"
    );
    assert!(
        state.tab(under.as_str()).is_some(),
        "the tab under it stays"
    );
}

#[test]
fn close_peek_names_the_close_only_while_the_peek_is_shown_and_the_bar_is_shut() {
    let h = Harness::new();
    let other = h.open("https://other.example/");
    let source = h.open("https://source.example/");
    h.app
        .dispatch_action(Action::OpenPeek {
            window: h.window(),
            url: "https://peeked.example/".into(),
            source: Some(source),
        })
        .unwrap();
    h.pump();
    assert!(h.state().shown_peek(h.window().as_str()).is_some());
    assert_eq!(
        h.app.menu_marks(&h.state()).title("closeTab", None),
        Some("Close Peek")
    );

    h.app
        .dispatch_action(Action::SetCommandBar {
            window: h.window(),
            state: ardia_state::windows::CommandBarState {
                open: true,
                ..ardia_state::windows::CommandBarState::default()
            },
        })
        .unwrap();
    h.pump();
    assert_ne!(
        h.app.menu_marks(&h.state()).title("closeTab", None),
        Some("Close Peek"),
        "Close Tab dismisses the open command bar, not the Peek"
    );
    h.app
        .dispatch_action(Action::SetCommandBar {
            window: h.window(),
            state: ardia_state::windows::CommandBarState::default(),
        })
        .unwrap();

    h.app
        .dispatch_action(Action::ActivateTab { tab: other })
        .unwrap();
    h.pump();
    assert!(h.state().shown_peek(h.window().as_str()).is_none());
    let marks = h.app.menu_marks(&h.state());
    assert_ne!(
        marks.title("closeTab", None),
        Some("Close Peek"),
        "a Peek hidden behind another tab doesn't rename Close Tab"
    );
    assert_ne!(marks.title("openFile", None), Some("Open Peek as Tab"));
}

#[cfg(target_os = "macos")]
mod bar {
    use super::*;
    use ardia_app::menu_bridge::native;
    use ardia_engine::macos::menu::{MenuBar, MenuItem};

    fn find<'a>(
        items: &'a [MenuItem],
        command: &str,
        arg: Option<&str>,
    ) -> Option<&'a ardia_engine::macos::menu::CommandItem> {
        items.iter().find_map(|item| match item {
            MenuItem::Command(c) if c.command == command && c.arg.as_deref() == arg => Some(c),
            MenuItem::Submenu(menu) => find(&menu.items, command, arg),
            _ => None,
        })
    }

    fn built(h: &Harness) -> MenuBar {
        let state = h.state();
        let context = native::menu_context(&state, &h.app.recently_closed());
        let mut bar = native::menu_bar(&context);
        native::apply_marks(&mut bar, &h.app.menu_marks(&state));
        bar
    }

    fn command<'a>(
        bar: &'a MenuBar,
        command: &str,
        arg: Option<&str>,
    ) -> &'a ardia_engine::macos::menu::CommandItem {
        bar.menus
            .iter()
            .find_map(|menu| find(&menu.items, command, arg))
            .unwrap_or_else(|| panic!("{command} is in the menu bar"))
    }

    #[test]
    fn the_built_bar_carries_checks_disabled_items_and_titles() {
        let h = Harness::new();
        h.settings(SettingsPatch::new().set("minimalismMode", true));
        let bar = built(&h);
        assert!(command(&bar, "toggleMinimalism", None).checked);
        assert!(command(&bar, "setAppearance", Some("auto")).checked);
        assert!(!command(&bar, "setAppearance", Some("dark")).checked);
        assert!(!command(&bar, "mergeAllWindows", None).enabled);
        assert!(command(&bar, "togglePinnedFold", None).hidden);
        assert_eq!(
            command(&bar, "togglePinnedRow", None).title,
            "Move to Pinned in Personal"
        );
    }

    #[test]
    fn move_to_window_lists_only_the_other_windows() {
        let h = Harness::new();
        let first = h.window();
        h.app
            .dispatch_action(Action::OpenWindow {
                kind: WindowKind::Main,
                profile: None,
                url: None,
                frame: None,
            })
            .unwrap();
        h.pump();
        let state = h.state();
        let focused = ardia_app::menu_bridge::focused_window(&state).unwrap();
        let context = native::menu_context(&state, &[]);
        assert_eq!(context.windows.len(), 1);
        assert!(
            context
                .windows
                .iter()
                .all(|entry| entry.id != focused.to_string())
        );
        assert!(context.windows.iter().all(|entry| !entry.current));
        assert!(context.windows[0].title.starts_with("Personal — "));
        assert!(h.mains().contains(&first));
    }

    #[test]
    fn closed_groups_get_their_own_history_section() {
        let h = Harness::new();
        let a = h.open("https://a.example/");
        let b = h.open("https://b.example/");
        let group = h
            .app
            .dispatch_action(Action::CreateGroup {
                tabs: vec![a, b],
                name: "Trip".into(),
            })
            .unwrap()
            .group
            .unwrap();
        h.pump();
        let name = h
            .state()
            .groups
            .get(&group)
            .map(|g| g.name.clone())
            .expect("the group");
        let expected = format!("{name} (2 Tabs)");
        h.app
            .store()
            .dispatch(Action::CloseGroup { group })
            .unwrap();
        h.pump();
        let state = h.state();
        let context = native::menu_context(&state, &h.app.recently_closed());
        assert_eq!(
            context
                .recently_closed_groups
                .iter()
                .map(|entry| entry.title.as_str())
                .collect::<Vec<_>>(),
            [expected.as_str()]
        );
        let bar = native::menu_bar(&context);
        let entry = &context.recently_closed_groups[0];
        assert_eq!(
            command(&bar, "restoreClosed", Some(entry.id.as_str())).title,
            expected
        );
        h.app
            .run_command("restoreClosed", Some(entry.id.as_str()))
            .unwrap();
        h.pump();
        assert!(h.state().groups.values().any(|g| g.name == name));
    }

    #[test]
    fn hidden_bookmarks_hide_the_bookmarks_menu_and_its_items() {
        let h = Harness::new();
        let shown = native::menu_bar(&native::menu_context(&h.state(), &[]));
        let bookmarks = shown.menus.iter().find(|m| m.title == "Bookmarks").unwrap();
        assert!(!bookmarks.hidden);
        assert!(
            bookmarks.items.iter().any(
                |item| matches!(item, MenuItem::Submenu(menu) if menu.title == "Bookmarks Bar")
            )
        );
        assert!(bookmarks.items.iter().any(
            |item| matches!(item, MenuItem::Submenu(menu) if menu.title == "Other Bookmarks")
        ));

        h.settings(SettingsPatch::new().set("showBookmarks", false));
        let hidden = native::menu_bar(&native::menu_context(&h.state(), &[]));
        assert!(
            hidden
                .menus
                .iter()
                .find(|m| m.title == "Bookmarks")
                .unwrap()
                .hidden
        );
        let tabs = hidden.menus.iter().find(|m| m.title == "Tabs").unwrap();
        assert!(find(&tabs.items, "bookmarkPage", None).is_none());
    }

    #[test]
    fn a_drawn_menu_bar_greys_what_cannot_run() {
        let h = Harness::new();
        h.open("https://no-history.example/");
        let app = h.app.clone();
        let available = move |command: &str, arg: Option<&str>| app.command_enabled(command, arg);
        let mut bar = built(&h);
        assert!(
            command(&bar, "back", None).enabled,
            "marks alone leave Back on"
        );
        native::apply_availability(&mut bar, &available);
        assert!(
            !command(&bar, "back", None).enabled,
            "no history to go back to"
        );
        assert!(
            !command(&bar, "reopenClosedTab", None).enabled,
            "nothing was closed"
        );
        assert_ne!(
            native::availability_signature(&built(&h), &available),
            native::availability_signature(&built(&h), &|_, _| true),
            "availability changes the menu signature"
        );
    }

    #[test]
    fn deep_bookmark_folders_keep_their_bookmarks_in_the_menu() {
        let now = 1_795_000_000_000;
        let mut state = BrowserState::from_session(SessionData::fresh(LoadOptions::default()), now);
        let key = state.engine_profile(&ProfileId::new("default"));
        let ids = IdGen::with_launch("deep-bookmark-menu");
        let mut tree = ardia_state::bookmarks::BookmarkTree::new(&key, now);
        let mut parent = tree.bar();
        for level in 0..9 {
            parent = tree
                .add_folder(&ids, &parent, None, &format!("Level {level}"), now)
                .unwrap();
        }
        tree.add_url(&ids, &parent, None, "Deep", "https://deep.example/", now)
            .unwrap();
        Arc::make_mut(&mut state.bookmarks).insert(key, Arc::new(tree));
        let context = native::menu_context(&state, &[]);
        let mut rows = &context.bookmarks.bar;
        for level in 0..9 {
            let folder = rows
                .iter()
                .find(|row| row.title == format!("Level {level}"))
                .unwrap_or_else(|| panic!("folder {level} is listed"));
            rows = folder
                .children
                .as_ref()
                .expect("a folder lists its children");
        }
        assert!(
            rows.iter()
                .any(|row| row.url.as_deref() == Some("https://deep.example/")),
            "a bookmark nine folders down is in the menu: {rows:?}"
        );
    }

    #[test]
    fn show_onboarding_is_only_in_debug_builds() {
        let h = Harness::new();
        let context = native::menu_context(&h.state(), &[]);
        assert_eq!(context.show_onboarding, cfg!(debug_assertions));
    }
}

#[test]
fn menu_folder_actions_need_a_browser_window() {
    let h = Harness::new();
    let window = h.window();
    assert!(h.app.command_enabled("addFolderToSidebar", Some("folder")));
    assert!(h.app.command_enabled("restoreArcFolders", Some("folder")));
    h.app
        .store()
        .dispatch(Action::CloseWindow { window })
        .unwrap();
    h.pump();
    assert!(h.mains().is_empty());
    assert!(!h.app.command_enabled("addFolderToSidebar", Some("folder")));
    assert!(!h.app.command_enabled("restoreArcFolders", Some("folder")));
}

#[test]
fn menu_folder_actions_are_disabled_in_little_ardia() {
    let h = Harness::new();
    let main = h.window();
    let little = h
        .app
        .dispatch_action(Action::OpenWindow {
            kind: WindowKind::LittleArdia,
            profile: None,
            url: Some("https://little.example/".into()),
            frame: None,
        })
        .unwrap()
        .window
        .unwrap();
    h.app
        .store()
        .dispatch(Action::CloseWindow { window: main })
        .unwrap();
    h.pump();
    assert_eq!(h.app.command_window(&h.state()), Some(little));
    assert!(!h.app.command_enabled("addFolderToSidebar", Some("folder")));
    assert!(!h.app.command_enabled("restoreArcFolders", Some("folder")));
}

#[test]
fn menu_reopens_a_window_beyond_the_recent_history_limit() {
    let h = Harness::new();
    let first = h.window();
    h.app.run_command("newWindow", None).unwrap();
    h.pump();
    let closed_window = h.mains().into_iter().find(|id| *id != first).unwrap();
    h.app
        .dispatch_action(Action::NewTab {
            window: closed_window.clone(),
            tab: NewTab {
                url: Some("https://closed-window.example/".into()),
                ..NewTab::default()
            },
        })
        .unwrap();
    h.app.request_window_close(closed_window);
    h.pump();
    let closed = h
        .state()
        .closed
        .windows
        .last()
        .expect("the closed window")
        .clone();
    for offset in 1..=11 {
        let tab = h.open(&format!("https://closed-tab-{offset}.example/"));
        h.app
            .store()
            .dispatch_at(
                Action::CloseTabs {
                    tabs: vec![tab],
                    last_closes_window: false,
                },
                closed.closed_at + offset,
            )
            .unwrap();
    }
    h.pump();
    let state = h.state();
    let history = ardia_app::menu_bridge::recently_closed_in(&state, Some(&first));
    assert_eq!(history.len(), 10);
    assert!(history.iter().all(|(id, _)| *id != closed.id));
    assert!(h.app.command_enabled("reopenClosedWindow", None));
    h.app.run_command("reopenClosedWindow", None).unwrap();
    h.pump();
    assert!(
        h.state()
            .tabs
            .values()
            .any(|tab| tab.url == "https://closed-window.example/")
    );
}
