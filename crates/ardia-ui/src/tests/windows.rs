use std::sync::Arc;
use std::time::Duration;

use ardia_state::model::TabLayout;
use ardia_state::profiles::Profile;
use ardia_state::settings::{Appearance, SelectedTabGlowSetting, Settings};
use ardia_state::shortcuts::{Platform, ShiftLayer, Shortcut};
use ardia_state::windows::WindowKind;
use ardia_state::{Action, BrowserState, ProfilePatch, WindowId};
use ardia_theme::ProfileColor;
use gpui::{
    AnyWindowHandle, App, Bounds, Context, Modifiers, MouseButton, MouseDownEvent, Pixels, Point,
    TestAppContext, VisualTestContext, Window, WindowHandle, point, px,
};

use super::support::chord;
use crate::host::{DownloadSettings, OfficialPlugin, OfficialPluginState};
use crate::host_data::{
    HostTopics, ImportBrowser, ImportBrowserProfile, ImportProgress, ImportStage, StageState,
};
use crate::import::{ImportWindowOpen, ImportWindowView, PreferredSource, Stage};
use crate::little_ardia::LittleArdiaWindowView;
use crate::mock::{HostCall, MockUiHost};
use crate::onboarding::flow::Source;
use crate::onboarding::plugins_step::Phase;
use crate::onboarding::{OnboardingWindowView, Step};
use crate::settings::panes::{
    ShortcutEntry, description, key_hits, shortcut_entries, shown_tab_layout,
};
use crate::settings::rows::{self, Pane};
use crate::settings::{SettingsWindowView, request_pane};
use crate::sidebar::motion_clock;
use crate::site::model::{BlockerList, BlockerStats, ContentBlockerView};
use crate::{
    OpenWindowTarget, UiHost, bind_global_keybindings, keybindings, open_import_window,
    open_little_ardia_window, open_onboarding_window, open_settings_window,
};

struct ClockGuard;

impl Drop for ClockGuard {
    fn drop(&mut self) {
        motion_clock::run_freely();
    }
}

fn stepped_clock() -> ClockGuard {
    motion_clock::step_by_hand();
    ClockGuard
}

struct Win<'a, V: 'static> {
    host: Arc<MockUiHost>,
    handle: WindowHandle<V>,
    cx: &'a mut TestAppContext,
}

impl<'a, V: gpui::Render + 'static> Win<'a, V> {
    fn open_with(
        cx: &'a mut TestAppContext,
        prepare: impl FnOnce(&MockUiHost),
        open: impl FnOnce(Arc<dyn UiHost>, &mut App) -> anyhow::Result<AnyWindowHandle>,
    ) -> Self {
        for w in cx.update(|cx| cx.windows()) {
            let _ = w.update(cx, |_, w, _| w.remove_window());
        }
        cx.run_until_parked();
        cx.update(bind_global_keybindings);
        let host = MockUiHost::fresh();
        host.open_window(WindowKind::Main, Some("https://example.com"))
            .expect("main");
        prepare(&host);
        let shared: Arc<dyn UiHost> = host.clone();
        let raw = cx.update(|cx| open(shared, cx)).expect("window opens");
        let handle = raw.downcast::<V>().expect("expected view");
        cx.run_until_parked();
        Self { host, handle, cx }
    }

    fn state(&self) -> Arc<BrowserState> {
        self.host.store().snapshot()
    }

    fn cfg(&self) -> Arc<Settings> {
        self.state().settings.clone()
    }

    fn bounds(&mut self, sel: &'static str) -> Option<Bounds<Pixels>> {
        let mut v = VisualTestContext::from_window(self.handle.into(), self.cx);
        v.run_until_parked();
        v.debug_bounds(sel)
    }

    fn has(&mut self, sel: &'static str) -> bool {
        self.bounds(sel).is_some()
    }

    fn click_at(&mut self, at: Point<Pixels>) {
        let mut v = VisualTestContext::from_window(self.handle.into(), self.cx);
        v.simulate_click(at, Modifiers::none());
        v.run_until_parked();
    }

    fn click(&mut self, sel: &'static str) {
        let at = self.bounds(sel).unwrap_or_else(|| panic!("{sel}")).center();
        self.click_at(at);
    }

    fn clicks(&mut self, sels: &[&'static str]) {
        for &sel in sels {
            self.click(sel);
        }
    }

    fn keys(&mut self, keys: &str) {
        let k = chord(keys);
        self.cx.simulate_keystrokes(self.handle.into(), &k);
        self.cx.run_until_parked();
    }

    fn typed(&mut self, text: &str) {
        self.cx.simulate_input(self.handle.into(), text);
        self.cx.run_until_parked();
    }

    #[cfg(target_os = "macos")]
    fn replace_field(&mut self, sel: &'static str, text: &str) {
        self.click(sel);
        self.keys("cmd-a");
        self.typed(text);
    }

    fn dispatch(&mut self, action: Action) {
        self.host.dispatch(action);
        self.cx.run_until_parked();
    }

    fn app_update<R>(&mut self, f: impl FnOnce(&mut App) -> R) -> R {
        let out = self.cx.update(f);
        self.cx.run_until_parked();
        out
    }

    fn has_call(&self, call: &HostCall) -> bool {
        self.host.calls().contains(call)
    }

    fn map_calls<T>(&self, f: impl FnMut(HostCall) -> Option<T>) -> Vec<T> {
        self.host.take_calls().into_iter().filter_map(f).collect()
    }

    fn read_cx<R>(&self, f: impl FnOnce(&V, &App) -> R) -> R {
        self.handle.read_with(&*self.cx, f).expect("open")
    }

    fn read<R>(&self, f: impl FnOnce(&V) -> R) -> R {
        self.read_cx(|v, _| f(v))
    }

    fn update<R>(&mut self, f: impl FnOnce(&mut V, &mut Window, &mut Context<V>) -> R) -> R {
        self.handle.update(self.cx, f).expect("open")
    }
}

impl<'a> Win<'a, SettingsWindowView> {
    fn settings(cx: &'a mut TestAppContext) -> Self {
        Self::open_with(cx, |_| {}, open_settings_window)
    }

    fn settings_on(cx: &'a mut TestAppContext, sel: &'static str) -> Self {
        let mut s = Self::settings(cx);
        s.click(sel);
        s
    }

    fn settings_search(cx: &'a mut TestAppContext, query: &str) -> Self {
        let mut s = Self::settings_on(cx, "settings-search");
        s.typed(query);
        s
    }

    fn pane(&self) -> Pane {
        self.read(SettingsWindowView::pane)
    }

    fn reveal(&mut self, id: &'static str) {
        self.update(|v, _, cx| v.reveal(id, cx));
    }

    fn bind(&mut self, id: &str, glyphs: &str) {
        let act = Action::SetShortcut {
            id: id.into(),
            shortcut: Shortcut::parse_glyphs(glyphs),
        };
        self.host.store().dispatch(act).expect("bound");
        self.cx.run_until_parked();
    }

    fn shift_layer(&mut self, layer: ShiftLayer) {
        self.app_update(|cx| keybindings::set_shift_layer(layer, cx));
    }

    fn shortcut(&self, id: &str) -> Option<ShortcutEntry> {
        self.read(|v| shortcut_entries(v).into_iter().find(|e| e.id == id))
    }

    fn primary_shortcut(&self, id: &str) -> Option<Shortcut> {
        let map = self.state().shortcut_map(Platform::current());
        map.primary(id).copied()
    }

    fn first_profile(&self) -> Arc<Profile> {
        let s = self.state();
        s.profile(s.profile_order[0].as_str()).expect("p").clone()
    }

    fn profile_field(&self) -> String {
        self.read_cx(|v, cx| v.profile_name.read(cx).text().to_owned())
    }

    fn rename_externally(&mut self, name: &str) {
        let profile = self.state().profile_order[0].clone();
        let patch = ProfilePatch {
            name: Some(name.into()),
            ..Default::default()
        };
        self.dispatch(Action::UpdateProfile { profile, patch });
    }

    #[cfg(target_os = "macos")]
    fn type_profile_name(&mut self, name: &str) {
        self.click("settings-pane:Profiles");
        self.replace_field("profile-name", name);
    }
}

impl<'a> Win<'a, OnboardingWindowView> {
    fn onboarding(cx: &'a mut TestAppContext, prepare: impl FnOnce(&MockUiHost)) -> Self {
        Self::open_with(cx, prepare, open_onboarding_window)
    }

    fn settle(&mut self) {
        let mut v = VisualTestContext::from_window(self.handle.into(), self.cx);
        v.run_until_parked();
        for (ticks, step) in [(4, Duration::from_millis(16)), (2, Duration::from_secs(2))] {
            for _ in 0..ticks {
                motion_clock::advance(step);
                v.update(|w, _| w.refresh());
                v.run_until_parked();
            }
        }
    }
}

fn open_little<'a>(
    cx: &'a mut TestAppContext,
    prepare: impl FnOnce(&MockUiHost),
) -> (Win<'a, LittleArdiaWindowView>, WindowId) {
    let win = Win::open_with(
        cx,
        |h| {
            prepare(h);
            let url = Some("https://news.example");
            h.open_window(WindowKind::LittleArdia, url).expect("little");
        },
        |shared, cx| {
            let window_id = shared.store().snapshot().window_order[1].clone();
            let target = OpenWindowTarget {
                window_id,
                ..Default::default()
            };
            open_little_ardia_window(shared, target, cx)
        },
    );
    let id = win.state().window_order[1].clone();
    (win, id)
}

fn norwegian() -> ShiftLayer {
    ShiftLayer::from_keys([('7', '/'), ('0', '='), ('+', '?')])
}

fn import_run(id: u64, source: &str, finished: bool) -> ImportProgress {
    let mut p = ImportProgress::new(id, source, vec![ImportStage::new("bookmarks", "Bookmarks")]);
    if finished {
        p.stages[0].state = StageState::Done;
        p.finished = true;
    }
    p
}

fn import_browser(id: &str, name: &str, profiles: &[(&str, bool)]) -> ImportBrowser {
    let profile = |&(p, is_default): &(&str, bool)| ImportBrowserProfile {
        id: p.into(),
        name: p.into(),
        path: format!("/browsers/{p}"),
        is_default,
        ..Default::default()
    };
    ImportBrowser {
        id: id.into(),
        name: name.into(),
        profiles: profiles.iter().map(profile).collect(),
        kinds: vec!["bookmarks".into()],
        ..Default::default()
    }
}

fn official_cli(blurb: &str, version: Option<&str>) -> Vec<OfficialPlugin> {
    vec![OfficialPlugin {
        name: "cli".into(),
        title: "Command Line".into(),
        blurb: blurb.into(),
        icon: "terminal.fill".into(),
        state: OfficialPluginState::Available,
        version: version.map(str::to_owned),
        update: None,
        example: None,
    }]
}

#[gpui::test]
fn shortcuts_list_and_conflicts_follow_the_active_keyboard_layout(cx: &mut TestAppContext) {
    let mut s = Win::settings_on(cx, "settings-pane:Shortcuts");
    let listed = |s: &mut Win<'_, SettingsWindowView>, q: &str, id: &str| {
        s.update(|v, _, _| v.shortcut_query = q.into());
        s.shortcut(id).is_some()
    };
    s.shift_layer(ShiftLayer::us());
    s.bind("downloads", "⌘{");
    assert!(listed(&mut s, "⇧⌘[", "downloads"));
    s.bind("downloads", "⌘/");
    assert!(!listed(&mut s, "⇧⌘7", "downloads"));
    s.shift_layer(norwegian());
    assert!(listed(&mut s, "⇧⌘7", "downloads") && !listed(&mut s, "⇧⌘8", "downloads"));

    let mut s = Win::settings(cx);
    let keys = [('+', '*'), ('0', '='), ('7', '/'), ('ß', '?')];
    s.shift_layer(ShiftLayer::from_keys(keys));
    s.bind("bookmarkPage", "⇧⌘=");
    let has_hit = |s: &mut Win<'_, SettingsWindowView>, q: &str, id: &str| {
        s.update(|v, _, _| {
            v.query = q.into();
            key_hits(v).iter().any(|h| h.id == id)
        })
    };
    assert!(has_hit(&mut s, "⌘+", "zoomIn") && has_hit(&mut s, "⇧⌘=", "bookmarkPage"));

    let mut s = Win::settings_on(cx, "settings-pane:Shortcuts");
    let entry = |s: &Win<'_, SettingsWindowView>, id: &str| s.shortcut(id).expect("listed");
    s.shift_layer(ShiftLayer::us());
    s.bind("downloads", "⌘{");
    s.bind("searchTabs", "⇧⌘[");
    let (search_tabs, downloads) = (entry(&s, "searchTabs").title, entry(&s, "downloads").title);
    assert_eq!(
        entry(&s, "downloads").conflicts,
        std::slice::from_ref(&search_tabs)
    );
    assert_eq!(entry(&s, "searchTabs").conflicts, [downloads]);
    s.bind("downloads", "⌘/");
    s.bind("searchTabs", "⇧⌘7");
    assert!(entry(&s, "downloads").conflicts.is_empty());
    s.shift_layer(norwegian());
    assert_eq!(entry(&s, "downloads").conflicts, [search_tabs]);
}

#[gpui::test]
fn settings_panes_controls_popups_and_history_work_end_to_end(cx: &mut TestAppContext) {
    let mut s = Win::settings(cx);
    assert_eq!(s.pane(), Pane::General);
    s.click("settings-pane:Appearance");
    assert!(s.pane() == Pane::Appearance && s.cfg().element_outlines);
    s.click("toggle:elementOutlines");
    assert!(!s.cfg().element_outlines && !s.cfg().borderless_mode);
    s.reveal("appearance.pageFrame");
    let slider = s.bounds("slider:pageFrame").expect("slider");
    s.click_at(point(slider.left() + px(8.), slider.center().y));
    assert!(s.cfg().borderless_mode);
    s.reveal("appearance.theme");
    s.click("card:appearance.theme:dark");
    assert_eq!(s.cfg().appearance, Appearance::Dark);
    s.clicks(&["settings-pane:Profiles", "preset:green"]);
    assert_eq!(s.first_profile().color.preset(), ProfileColor::Green);

    let mut s = Win::settings(cx);
    assert!(!s.read(SettingsWindowView::can_go_back));
    let scroll_to = |s: &mut Win<'_, SettingsWindowView>, y: f32| {
        s.update(|v, w, _| {
            v.scroll.set_offset(point(px(0.), px(-y)));
            w.refresh();
        });
        s.cx.run_until_parked();
    };
    let offset = |s: &Win<'_, SettingsWindowView>| s.read(|v| v.scroll.offset().y);
    s.click("settings-pane:Tabs");
    scroll_to(&mut s, 240.);
    let tabs_y = offset(&s);
    assert!(tabs_y < px(0.));
    s.click("settings-pane:Advanced");
    assert_eq!(offset(&s), px(0.));
    scroll_to(&mut s, 120.);
    let adv_y = offset(&s);
    s.click("settings-back");
    assert_eq!((s.pane(), offset(&s)), (Pane::Tabs, tabs_y));
    s.click("settings-back");
    assert_eq!(s.pane(), Pane::General);
    s.click("settings-forward");
    assert_eq!(s.pane(), Pane::Tabs);
    s.click("settings-forward");
    assert_eq!((s.pane(), offset(&s)), (Pane::Advanced, adv_y));
    s.clicks(&["settings-back", "settings-pane:Shortcuts"]);
    assert!(!s.read(SettingsWindowView::can_go_forward));
}

#[gpui::test]
fn tab_layout_shows_the_front_window_and_private_window_drives_previews(cx: &mut TestAppContext) {
    let set_layout = |s: &mut Win<'_, SettingsWindowView>, w: WindowId, layout| {
        let act = Action::SetTabLayout {
            window: Some(w),
            layout,
        };
        s.dispatch(act);
    };
    let mut s = Win::settings(cx);
    let front = s.state().main_window_for(None).cloned().expect("main");
    set_layout(&mut s, front.clone(), TabLayout::Top);
    s.reveal("tabs.layout");
    assert_eq!(s.read(|v| shown_tab_layout(v.state())), TabLayout::Top);
    for (card, exp) in [
        ("card:tabs.layout:sidebar", TabLayout::Sidebar),
        ("card:tabs.layout:top", TabLayout::Top),
    ] {
        s.click(card);
        let st = s.state();
        let pair = (st.settings.tab_layout, st.tab_layout(front.as_str()));
        assert_eq!(pair, (exp, exp));
    }

    let mut s = Win::settings(cx);
    let priv_win = s.host.open_window(WindowKind::Incognito, None).expect("p");
    set_layout(&mut s, priv_win.clone(), TabLayout::Top);
    s.dispatch(Action::FocusWindow { window: priv_win });
    assert_eq!(s.cfg().tab_layout, TabLayout::Sidebar);
    let (shown, side_row, hide_tabs, buttons) = s.read(|v| {
        let f = |id| rows::find(id).expect("row");
        (
            shown_tab_layout(v.state()),
            f("tabs.sidebarSide").shown_in(&v.state().settings, &v.system),
            description(v, f("tabs.autoHideTabs")),
            description(v, f("tabs.buttons")),
        )
    });
    assert_eq!((shown, side_row), (TabLayout::Top, false));
    assert!(hide_tabs.is_some_and(|t| t.contains("top edge")));
    assert_eq!(buttons.as_deref(), Some("Hide Tabs in the toolbar."));
}

#[gpui::test]
fn settings_popups_pick_values_and_use_native_menus_when_available(cx: &mut TestAppContext) {
    let mut s = Win::settings(cx);
    s.reveal("tabs.sleepingTabs");
    assert!(!s.has("popup-menu:tabs.sleepingTabs"));
    s.click("popup:tabs.sleepingTabs");
    let item = s.bounds("popup-menu:tabs.sleepingTabs").expect("menu");
    s.click_at(point(item.center().x, item.bottom() - px(14.)));
    let cfg = s.cfg();
    assert!(cfg.fade_unloaded_tabs && !cfg.strike_sleeping_tabs);
    assert_eq!(crate::settings::panes::sleeping_look(&cfg), "fade");
    assert!(!s.has("popup-menu:tabs.sleepingTabs"));
    s.reveal("tabs.buttons");
    s.click("check:showClearButton");
    assert!(!s.cfg().show_clear_button);

    let mut s = Win::settings(cx);
    s.reveal("appearance.selectedTabGlow");
    s.host.take_calls();
    s.host.set_menu_pick(Some(Some("soft".into())));
    s.click("popup:appearance.selectedTabGlow");
    assert!(!s.has("popup-menu:appearance.selectedTabGlow"));
    let menus = s.map_calls(|c| match c {
        HostCall::ShowMenu(it) => Some(it),
        _ => None,
    });
    assert_eq!(menus.len(), 1);
    let got: Vec<_> = menus[0]
        .iter()
        .map(|i| (i.id.as_str(), i.title.as_str(), i.checked))
        .collect();
    let exp = [
        ("full", "Full", true),
        ("soft", "Soft", false),
        ("off", "Off", false),
    ];
    assert_eq!(got, exp);
    for _ in 0..2 {
        assert_eq!(s.cfg().selected_tab_glow, SelectedTabGlowSetting::Soft);
        s.host.set_menu_pick(Some(Some("soft".into())));
        s.click("popup:appearance.selectedTabGlow");
    }
}

struct DrawnAs;

impl DrawnAs {
    fn on(platform: Platform) -> DrawnAs {
        crate::window::caption_buttons::draw_as(Some(platform));
        DrawnAs
    }
}

impl Drop for DrawnAs {
    fn drop(&mut self) {
        crate::window::caption_buttons::draw_as(None);
    }
}

#[gpui::test]
fn linux_settings_choose_native_buttons_traffic_lights_or_none(cx: &mut TestAppContext) {
    use ardia_state::settings::WindowButtons;
    let _linux = DrawnAs::on(Platform::Linux);
    let mut s = Win::settings(cx);
    s.reveal("appearance.windowButtons");
    assert!(s.has("popup:appearance.windowButtons"));
    for (pick, expected) in [
        ("trafficLights", WindowButtons::TrafficLights),
        ("hidden", WindowButtons::Hidden),
        ("native", WindowButtons::Native),
    ] {
        s.host.take_calls();
        s.host.set_menu_pick(Some(Some(pick.into())));
        s.click("popup:appearance.windowButtons");
        let menus = s.map_calls(|c| match c {
            HostCall::ShowMenu(it) => Some(it),
            _ => None,
        });
        let offered: Vec<_> = menus[0]
            .iter()
            .map(|i| (i.id.as_str(), i.title.as_str()))
            .collect();
        assert_eq!(
            offered,
            [
                ("native", "Native"),
                ("trafficLights", "Traffic lights"),
                ("hidden", "Hidden"),
            ]
        );
        assert_eq!(s.cfg().window_buttons, expected, "{pick}");
    }
    let row = rows::find("appearance.windowButtons").expect("the row");
    let settings = Settings::default();
    for platform in [Platform::Mac, Platform::Windows] {
        let _drawn = DrawnAs::on(platform);
        assert!(
            !row.shown_in(&settings, &rows::System::default()),
            "{platform:?} has no window buttons choice"
        );
    }
}

#[gpui::test]
#[cfg(target_os = "macos")]
fn the_custom_clean_up_sheet_checks_and_saves_its_time(cx: &mut TestAppContext) {
    let mut s = Win::settings(cx);
    s.update(|v, w, cx| v.open_clean_up_sheet(w, cx));
    s.cx.run_until_parked();
    s.replace_field("clean-up-amount", "0");
    let typed = s.read_cx(|v, cx| (v.sheet_amount.read(cx).text().to_owned(), v.clean_up_sheet));
    assert_eq!(typed, ("0".to_owned(), Some(("days", false))));
    s.click("clean-up-save");
    assert_eq!(s.read(|v| v.clean_up_sheet), Some(("days", true)));
    assert!(s.has("clean-up-invalid") && s.cfg().clean_up_inactive_tabs_after_minutes.is_none());
    s.replace_field("clean-up-amount", "3");
    s.click("clean-up-save");
    let mins = s.cfg().clean_up_inactive_tabs_after_minutes;
    assert_eq!(mins, Some(3.0 * 1440.0));
    assert!(!s.has("clean-up-save"));
}

#[gpui::test]
#[cfg(target_os = "macos")]
fn the_profile_name_field_saves_on_enter_blur_close_and_trims_padding(cx: &mut TestAppContext) {
    let mut s = Win::settings_on(cx, "settings-pane:Profiles");
    assert_eq!(s.profile_field(), s.first_profile().name);
    s.replace_field("profile-name", "Work");
    s.keys("enter");
    assert_eq!(s.first_profile().name, "Work");

    let mut s = Win::settings(cx);
    s.update(|_, w, _| w.activate_window());
    s.type_profile_name("Work");
    s.update(|v, w, cx| {
        w.focus(&v.focus, cx);
        cx.notify();
    });
    s.cx.run_until_parked();
    assert_eq!(s.first_profile().name, "Work");

    let mut s = Win::settings(cx);
    s.type_profile_name("Home");
    s.update(|_, w, _| w.remove_window());
    s.cx.run_until_parked();
    assert_eq!(s.first_profile().name, "Home");

    let mut s = Win::settings(cx);
    s.type_profile_name("  Work  ");
    s.keys("enter");
    assert_eq!(s.first_profile().name, "Work");
    assert_eq!(s.profile_field(), "Work");
    s.rename_externally("Renamed Elsewhere");
    assert_eq!(s.profile_field(), "Renamed Elsewhere");
}

#[gpui::test]
fn settings_profile_contrast_and_download_policy_behave_correctly(cx: &mut TestAppContext) {
    let mut s = Win::settings_on(cx, "settings-pane:Profiles");
    s.rename_externally("Renamed Elsewhere");
    s.click("profile-name");
    s.keys("enter");
    assert_eq!(s.first_profile().name, "Renamed Elsewhere");
    assert_eq!(s.profile_field(), "Renamed Elsewhere");

    let mut s = Win::settings(cx);
    assert!(!s.read(|v| v.look.high_contrast));
    for enabled in [true, false] {
        s.app_update(|cx| crate::look::set_system_increase_contrast(enabled, cx));
        assert_eq!(s.read(|v| v.look.high_contrast), enabled);
    }

    let mut s = Win::settings(cx);
    s.reveal("general.askWhereToSave");
    for (managed, expected) in [(None, 0), (Some(true), 0), (Some(false), 1)] {
        if let Some(managed) = managed {
            let dl = DownloadSettings {
                folder: "/tmp/downloads".into(),
                ask_where_to_save: false,
                managed,
            };
            s.host.set_downloads(Some(dl));
            s.host.signal().emit(HostTopics::SYNC);
        }
        s.click("toggle:askWhereToSave");
        let n = s
            .map_calls(|c| matches!(c, HostCall::SetDownloads { .. }).then_some(()))
            .len();
        assert_eq!(n, expected);
    }
}

#[gpui::test]
fn shortcut_recorder_captures_keyboard_mouse_and_ignores_other_windows(cx: &mut TestAppContext) {
    fn record_new_tab(cx: &mut TestAppContext) -> Win<'_, SettingsWindowView> {
        let mut s = Win::settings_on(cx, "settings-pane:Shortcuts");
        s.click("shortcut:newTab");
        s
    }
    let rec = |s: &Win<'_, SettingsWindowView>| s.read(|v| v.recording().map(ToString::to_string));

    let mut s = record_new_tab(cx);
    let position = s.bounds("shortcut:newTab").expect("field").center();
    let mut v = VisualTestContext::from_window(s.handle.into(), s.cx);
    let ev = MouseDownEvent {
        button: MouseButton::Middle,
        position,
        modifiers: Modifiers::command(),
        click_count: 1,
        first_mouse: false,
    };
    v.simulate_event(ev);
    v.run_until_parked();
    assert_eq!(
        s.cfg().mouse_shortcuts["newTab"],
        ["mouse:middle", "command"]
    );
    assert!(s.has("shortcut-mouse:newTab") && rec(&s).is_none());

    let mut s = record_new_tab(cx);
    assert_eq!(rec(&s).as_deref(), Some("newTab"));
    s.keys("cmd-alt-shift-u");
    assert_eq!(s.primary_shortcut("newTab"), Shortcut::parse_glyphs("⌥⇧⌘U"));
    assert!(rec(&s).is_none());

    let mut s = record_new_tab(cx);
    let target = OpenWindowTarget {
        window_id: s.state().window_order[0].clone(),
        background: true,
        ..Default::default()
    };
    let shared: Arc<dyn UiHost> = s.host.clone();
    let browser = s
        .app_update(|cx| crate::open_browser_window(shared, target, cx))
        .expect("open");
    s.cx.simulate_keystrokes(browser, &chord("cmd-alt-shift-u"));
    s.cx.run_until_parked();
    assert_eq!(s.primary_shortcut("newTab"), Shortcut::parse_glyphs("⌘T"));
    assert!(rec(&s).is_some());
    s.click("settings-pane:General");
    assert!(rec(&s).is_none());
}

#[gpui::test]
fn settings_search_finds_commands_and_counts_usage(cx: &mut TestAppContext) {
    let mut s = Win::settings_search(cx, "⌘T");
    assert!(s.has("settings-keys:newTab"));
    s.keys("enter");
    assert_eq!(s.pane(), Pane::Shortcuts);

    let sharing = super::usage_sharing::sharing_on("settings-search-dropped");
    let mut s = Win::settings_search(cx, "borderless");
    let _ = sharing.taken();
    for (pane, dropped) in [(Pane::Shortcuts, 1), (Pane::General, 0)] {
        s.app_update(|cx| request_pane(pane, cx));
        assert!(s.pane() == pane && s.has("settings-pane:General"));
        assert_eq!(sharing.take_one("settings_searches_dropped"), dropped);
    }

    let sharing = super::usage_sharing::sharing_on("content-blocker-unavailable");
    let mut s = Win::settings(cx);
    s.host
        .set_content_blocker(Some(ContentBlockerView::default()));
    s.click("settings-pane:Tabs");
    let _ = sharing.taken();
    s.click("settings-pane:General");
    s.update(|_, w, _| w.refresh());
    s.cx.run_until_parked();
    assert_eq!(sharing.take_one("content_blocker_unavailable"), 1);
    for (ready, expected) in [(false, 1), (true, 0)] {
        if ready {
            let stats = BlockerStats {
                ready: true,
                ..Default::default()
            };
            let view = ContentBlockerView {
                lists: vec![BlockerList::default()],
                stats,
                ..Default::default()
            };
            s.host.set_content_blocker(Some(view));
        }
        s.clicks(&["settings-pane:Tabs", "settings-pane:General"]);
        assert_eq!(sharing.take_one("content_blocker_unavailable"), expected);
    }
}

#[gpui::test]
#[cfg(target_os = "macos")]
fn mac_settings_search_filters_shortcuts_lists_app_menu_and_reveals_rows(cx: &mut TestAppContext) {
    let mut s = Win::settings_on(cx, "settings-pane:Shortcuts");
    s.click("shortcuts-key-search");
    assert!(s.read(|v| v.key_searching));
    s.keys("cmd-t");
    assert!(s.read(|v| !v.key_searching && v.shortcut_query == "⌘T"));
    assert!(s.has("shortcut:newTab") && !s.has("shortcut:newWindow"));
    s.click("shortcuts-key-search");
    s.keys("cmd-shift-l");
    assert!(s.has("shortcut:toggleSidebar"));
    let also = s.shortcut("toggleSidebar").expect("listed").also;
    assert_eq!(also, ["⇧⌘L", "⇧⌘F"]);

    let s = Win::settings_on(cx, "settings-pane:Shortcuts");
    let ids: Vec<_> = s.read(|v| {
        shortcut_entries(v)
            .into_iter()
            .filter(|e| e.menu == "Ardia")
            .map(|e| e.id.to_string())
            .collect()
    });
    let pos = |t| ids.iter().position(|id| id == t).expect(t);
    assert!(pos("std:hide:") < pos("std:unhideAllApplications:"));
    assert!(pos("std:unhideAllApplications:") < pos("std:quit:"));

    let mut s = Win::settings_search(cx, "borderless");
    assert!(s.has("settings-result:appearance.pageFrame") && !s.has("settings-pane:General"));
    s.keys("enter");
    let flashed = s.read(SettingsWindowView::flashed);
    assert_eq!(
        (s.pane(), flashed),
        (Pane::Appearance, Some("appearance.pageFrame"))
    );
    s.keys("escape");
    assert!(s.has("settings-pane:General"));
    s.keys("cmd-f");
    s.typed("zzzz");
    assert!(s.has("settings-no-results"));
}

#[gpui::test]
fn little_ardia_shows_page_and_promotes_in_active_or_switched_profile(cx: &mut TestAppContext) {
    let (mut w, little) = open_little(cx, |_| {});
    let bar = w.bounds("little-ardia-bar").map(|b| b.size.height);
    let card = w.bounds("little-ardia-card").expect("card").origin.y;
    assert_eq!((bar, card), (Some(px(38.)), px(38.)));
    w.click("little-ardia-address");
    assert!(w.read(|v| v.panel().is_open()));
    w.keys("escape");
    assert!(!w.read(|v| v.panel().is_open()));
    w.click("little-open");
    assert!(w.has_call(&HostCall::LittleToMain(little)));

    for by_number_key in [false, true] {
        let (mut w, little) = open_little(cx, |h| {
            let act = Action::CreateProfile {
                name: "Work".into(),
                color: None,
                icon: None,
            };
            h.store().dispatch(act).expect("profile");
        });
        let st = w.state();
        let (main, work) = (st.window_order[0].clone(), st.profile_order[1].clone());
        w.app_update(|cx| keybindings::sync(&st, cx));
        w.update(|_, win, _| win.activate_window());
        w.cx.run_until_parked();
        let press = |w: &mut Win<'_, LittleArdiaWindowView>, cmd: &str| {
            let map = w.state().shortcut_map(Platform::current());
            let keys = keybindings::keystroke(map.primary(cmd).expect("bound")).expect("keys");
            w.cx.simulate_keystrokes(w.handle.into(), &keys);
            w.cx.run_until_parked();
        };
        let cmd = if by_number_key {
            format!("switchProfile:{work}")
        } else {
            "nextProfile".into()
        };
        press(&mut w, &cmd);
        let st = w.state();
        let page = st.active_tab(little.as_str()).expect("page").clone();
        assert!(page.profile_id == work && page.url == "https://news.example");
        assert_eq!(st.windows[&little].tab_ids, std::slice::from_ref(&page.id));
        if by_number_key {
            w.click("little-open");
        } else {
            press(&mut w, "openFile");
        }
        assert!(w.has_call(&HostCall::LittleToMain(little.clone())));
        let st = w.state();
        assert!(!st.windows.contains_key(&little));
        assert_eq!(st.tabs[&page.id].window_id, main);
        assert_eq!(st.windows[&main].profile_id, work);
        let active = st.active_tab(main.as_str()).map(|t| t.id.clone());
        assert_eq!(active, Some(page.id.clone()));
    }
}

fn little_ardia_page_corners(cx: &mut TestAppContext, page_frame: u8) -> gpui::Corners<Pixels> {
    let (mut w, little) = open_little(cx, |h| {
        h.dispatch(Action::UpdateSettings {
            patch: ardia_state::settings::SettingsPatch::new().set("pageFrame", page_frame),
            from_sync: false,
        });
        h.set_window_corner(Some(crate::WindowCorner::same(16.0)));
    });
    let page = w
        .state()
        .active_tab(little.as_str())
        .expect("a page")
        .id
        .clone();
    let raw = std::ptr::NonNull::<u8>::dangling().as_ptr().cast();
    let view = Some(ardia_engine::NativeViewHandle(raw));
    w.host.set_native_views(page.clone(), view, None);
    w.update(|_, window, cx| {
        window.refresh();
        cx.notify();
    });
    w.cx.run_until_parked();
    w.read_cx(|v, cx| v.natives.corners(&page, cx))
        .expect("the page is mounted")
}

#[gpui::test]
fn little_ardia_edge_to_edge_has_square_bottom_corners_and_round_top_ones(cx: &mut TestAppContext) {
    let c = little_ardia_page_corners(cx, 0);
    assert_eq!((c.top_left, c.top_right), (px(6.), px(6.)));
    assert_eq!((c.bottom_left, c.bottom_right), (px(0.), px(0.)));
}

#[gpui::test]
fn little_ardias_framed_page_nests_in_the_window_corner(cx: &mut TestAppContext) {
    let c = little_ardia_page_corners(cx, 9);
    let all = (c.top_left, c.top_right, c.bottom_left, c.bottom_right);
    assert_eq!(all, (px(7.), px(7.), px(7.), px(7.)));
}

#[gpui::test]
fn import_walks_the_old_choose_and_profiles_steps(cx: &mut TestAppContext) {
    let mut w =
        Win::<ImportWindowView>::open_with(cx, |h| h.set_import_browsers(None), open_import_window);
    assert!(w.has_call(&HostCall::RefreshImportBrowsers) && !w.has("import-source:chrome"));
    let arc = import_browser("arc", "Arc", &[("Default", true)]);
    let chrome = import_browser(
        "chrome",
        "Chrome",
        &[("Default", true), ("Profile 1", false)],
    );
    w.host.set_import_browsers(Some(vec![arc, chrome]));
    w.cx.run_until_parked();
    assert!(w.has("import-data:bookmarks"));
    w.clicks(&["import-source:chrome", "import-start"]);
    assert_eq!(w.read(|v| v.stage().clone()), Stage::Profiles);
    w.clicks(&["import-profile:Profile 1", "import-start"]);
    let plan = w
        .map_calls(|c| match c {
            HostCall::RunImport(p) => Some(p),
            _ => None,
        })
        .pop()
        .expect("import runs");
    assert_eq!(plan.source_name, "Chrome");
    assert_eq!(plan.kinds, ["bookmarks"]);
    let prof_ids: Vec<_> = plan.profiles.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(prof_ids, ["Default", "Profile 1"]);
    assert_eq!(plan.target, Some(w.state().last_active_profile()));
    w.click("import-cancel");
    assert!(w.has_call(&HostCall::CancelImport));
}

#[gpui::test]
fn onboarding_intro_privacy_and_theme_fade_work_end_to_end(cx: &mut TestAppContext) {
    let mut o = Win::onboarding(cx, |_| {});
    let intro_w = o.bounds("onboarding-intro").map(|b| b.size.width);
    assert!(intro_w.is_some_and(|w| w > px(100.)));
    o.cx.simulate_keystrokes(o.handle.into(), "escape");
    o.cx.executor().advance_clock(Duration::from_millis(400));
    o.cx.run_until_parked();
    o.update(|_, w, _| w.refresh());
    o.cx.run_until_parked();
    let _ = o.read(OnboardingWindowView::step);
    for sel in [
        "onboarding-active",
        "onboarding-actions",
        "onboarding-stage",
    ] {
        let _ = o.bounds(sel);
    }

    let mut o = Win::onboarding(cx, |_| {});
    assert!(o.update(|v, _, _| {
        v.flow.go_to(Step::SearchPrivacy, 1);
        v.share()
    }));
    let mut o = Win::onboarding(cx, |_| {});
    let state = o.update(|v, w, cx| {
        v.flow.go_to(Step::SearchPrivacy, 0);
        v.forward(w, cx);
        (v.flow.sub, v.share(), v.flow.extras.share)
    });
    assert_eq!(state, (1, true, None));

    let _clock = stepped_clock();
    motion_clock::advance(Duration::from_secs(10));
    let mut o = Win::onboarding(cx, |_| {});
    let probe = |o: &mut Win<'_, OnboardingWindowView>| {
        o.update(|v, _, cx| {
            v.wants_frame = false;
            assert!(v.theme_editor_card(cx).is_some());
            v.wants_frame
        })
    };
    assert!(probe(&mut o));
    motion_clock::advance(Duration::from_millis(200));
    assert!(!probe(&mut o));
}

#[gpui::test]
fn the_plugins_step_installs_the_picked_plugins_then_continues(cx: &mut TestAppContext) {
    let _clock = stepped_clock();
    let cli = official_cli("Drive Ardia from your terminal or an agent.", Some("0.7.0"));
    let mut o = Win::onboarding(cx, |h| {
        h.set_official_plugins(Some(cli), Some("offline".into()))
    });
    o.update(|v, _, cx| {
        v.flow.go_to(Step::Plugins, 0);
        cx.notify();
    });
    o.settle();
    assert!(o.has("onboarding-plugin-cli"));
    o.click("onboarding-next");
    assert_eq!(o.read(|v| v.plugins_step.phase), Phase::Failed);
    o.settle();
    assert!(o.has("onboarding-plugin-retry-cli"));
    let retry = official_cli("", None);
    o.host.set_official_plugins(Some(retry), None);
    o.settle();
    o.click("onboarding-plugin-retry-cli");
    assert_eq!(o.read(|v| v.plugins_step.phase), Phase::Installed);
    o.settle();
    assert!(!o.has("onboarding-skip"));
    o.click("onboarding-next");
    let done = o.read(|v| (v.flow.step, v.plugins_step.phase));
    assert_eq!(done, (Step::Outro, Phase::Offer));
}

#[gpui::test]
fn onboarding_imports_watch_only_their_own_run_and_keep_completed_results(cx: &mut TestAppContext) {
    fn start_safari(cx: &mut TestAppContext) -> Win<'_, OnboardingWindowView> {
        let prev = Some(import_run(7, "Chrome", true));
        let mut o = Win::onboarding(cx, |h| h.set_import_progress(prev));
        o.update(|v, _, cx| v.open_import(Source::Safari, cx));
        o
    }

    let mut o = start_safari(cx);
    let init = o.read(|v| (v.importing, v.this_import().is_some()));
    assert_eq!(init, (Some(Source::Safari), false));
    let pref =
        o.cx.update(|cx| cx.try_global::<PreferredSource>().map(|p| p.0.clone()));
    assert_eq!(pref.as_deref(), Some("safari"));
    o.app_update(|cx| cx.set_global(ImportWindowOpen(false)));
    assert_eq!(o.read(|v| v.importing), None);

    let o = start_safari(cx);
    let ok = Some(import_run(8, "Safari", true));
    o.host.set_import_progress(ok);
    assert_eq!(o.read(|v| v.this_import().map(|p| p.run)), Some(8));
    let other = Some(import_run(9, "Arc", false));
    o.host.set_import_progress(other);
    let shown = o.read(|v| {
        v.this_import()
            .map(|p| (p.run, p.source.clone(), p.succeeded()))
    });
    assert_eq!(shown, Some((8, "Safari".to_owned(), true)));
}

fn opened_kind<V: 'static>(w: &mut Win<'_, V>) -> gpui::WindowKind {
    VisualTestContext::from_window(w.handle.into(), w.cx).window_kind()
}

#[gpui::test]
fn settings_import_and_little_ardia_float_over_the_browser_on_linux(cx: &mut TestAppContext) {
    let floating = if cfg!(target_os = "linux") {
        gpui::WindowKind::Floating
    } else {
        gpui::WindowKind::Normal
    };
    {
        let mut settings = Win::settings(cx);
        assert_eq!(opened_kind(&mut settings), floating, "Settings");
    }
    {
        let mut import = Win::<ImportWindowView>::open_with(
            cx,
            |h| h.set_import_browsers(None),
            open_import_window,
        );
        assert_eq!(opened_kind(&mut import), floating, "Import");
    }
    {
        let (mut little, _) = open_little(cx, |_| {});
        assert_eq!(opened_kind(&mut little), floating, "Little Ardia");
    }
    {
        let mut onboarding = Win::onboarding(cx, |_| {});
        assert_eq!(
            opened_kind(&mut onboarding),
            gpui::WindowKind::Normal,
            "Onboarding opens before any browser window, so it stays an ordinary window"
        );
    }
    let alert = crate::alert::window_options(gpui::Bounds::default());
    assert_eq!(alert.kind, floating, "an alert");
}
