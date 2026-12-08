use ardia_state::model::{TabLayout, TabPin};
use ardia_state::settings::SettingsPatch;
use ardia_state::{Action, NewTab, PageUpdate, TabId};
use gpui::{Modifiers, TestAppContext, VisualTestContext, point, px};

use super::support::Browser;
use crate::UiHost;

fn selector(prefix: &str, tab: &TabId) -> &'static str {
    Box::leak(format!("{prefix}:{}", tab.as_str()).into_boxed_str())
}

fn audible(browser: &Browser, cx: &mut TestAppContext, tab: &TabId) {
    browser.act(
        cx,
        Action::UpdatePage {
            tab: tab.clone(),
            update: PageUpdate {
                audible: Some(true),
                ..PageUpdate::default()
            },
        },
    );
    browser.redraw(cx);
}

fn muted(browser: &Browser, tab: &TabId) -> bool {
    browser
        .state()
        .tab(tab.as_str())
        .map(|t| t.muted)
        .expect("the tab is open")
}

fn top_strip(cx: &mut TestAppContext) -> Browser {
    let browser = Browser::open(cx);
    browser.act(
        cx,
        Action::SetTabLayout {
            window: Some(browser.window.clone()),
            layout: TabLayout::Top,
        },
    );
    browser
}

fn press_twice_and_check(
    browser: &Browser,
    cx: &mut TestAppContext,
    name: &'static str,
    tab: &TabId,
    active: &TabId,
) {
    let count = browser.tab_count();
    assert!(!muted(browser, tab));
    browser.click(cx, name);
    assert!(muted(browser, tab), "{name} mutes the tab");
    assert_eq!(
        &browser.active(),
        active,
        "{name} leaves the selection alone"
    );
    assert_eq!(browser.tab_count(), count, "{name} closes nothing");
    browser.redraw(cx);
    browser.click(cx, name);
    assert!(!muted(browser, tab), "{name} unmutes the tab");
    assert_eq!(
        &browser.active(),
        active,
        "{name} leaves the selection alone"
    );
    assert_eq!(browser.tab_count(), count, "{name} closes nothing");
}

#[gpui::test]
fn a_rows_speaker_mutes_and_unmutes_a_background_tab_without_selecting_it(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let playing = browser.active();
    let shown = browser.new_tab(cx, "https://example.net/");
    audible(&browser, cx, &playing);
    press_twice_and_check(
        &browser,
        cx,
        selector("row-mute", &playing),
        &playing,
        &shown,
    );
}

#[gpui::test]
fn a_rows_speaker_inside_a_held_selection_does_not_pick_the_tab(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let playing = browser.active();
    let other = browser.new_tab(cx, "https://example.org/");
    let shown = browser.new_tab(cx, "https://example.net/");
    audible(&browser, cx, &playing);
    browser.act(
        cx,
        Action::SelectTabs {
            window: browser.window.clone(),
            tabs: vec![playing.clone(), other],
        },
    );
    browser.redraw(cx);
    press_twice_and_check(
        &browser,
        cx,
        selector("row-mute", &playing),
        &playing,
        &shown,
    );
}

#[gpui::test]
fn a_strip_chips_speaker_mutes_and_unmutes_a_background_tab_without_selecting_it(
    cx: &mut TestAppContext,
) {
    let browser = top_strip(cx);
    let playing = browser.active();
    let shown = browser.new_tab(cx, "https://example.net/");
    audible(&browser, cx, &playing);
    press_twice_and_check(
        &browser,
        cx,
        selector("strip-mute", &playing),
        &playing,
        &shown,
    );
}

#[gpui::test]
fn a_narrow_strip_chips_speaker_badge_mutes_without_selecting(cx: &mut TestAppContext) {
    let browser = top_strip(cx);
    browser.act(
        cx,
        Action::UpdateSettings {
            patch: SettingsPatch::new().set("tabStripMode", "classic"),
            from_sync: false,
        },
    );
    let shown = browser.active();
    let tabs: Vec<TabId> = (0..60)
        .map(|i| {
            let tab = browser
                .host
                .store()
                .dispatch(Action::NewTab {
                    window: browser.window.clone(),
                    tab: NewTab {
                        url: Some(format!("https://site{i}.example/page")),
                        background: true,
                        ..NewTab::default()
                    },
                })
                .expect("a tab")
                .tab
                .expect("a tab id");
            browser.act(
                cx,
                Action::UpdatePage {
                    tab: tab.clone(),
                    update: PageUpdate {
                        favicon: Some(Some(format!("https://site{i}.example/favicon.ico"))),
                        ..PageUpdate::default()
                    },
                },
            );
            tab
        })
        .collect();
    let playing = tabs[0].clone();
    audible(&browser, cx, &playing);
    assert!(
        browser
            .bounds(cx, selector("strip-mute", &playing))
            .is_none(),
        "the chip is narrow enough to drop its title"
    );
    press_twice_and_check(
        &browser,
        cx,
        selector("strip-badge-mute", &playing),
        &playing,
        &shown,
    );
    let chip = browser
        .bounds(cx, selector("strip-tab", &playing))
        .expect("the narrow chip");
    let badge = browser
        .bounds(cx, selector("strip-badge-mute", &playing))
        .expect("the speaker badge");
    assert!(
        !badge.contains(&chip.center()),
        "the badge {badge:?} covers the chip's centre {:?}",
        chip.center()
    );
    browser.click(cx, selector("strip-tab", &playing));
    assert_eq!(browser.active(), playing, "the chip's centre selects it");
    assert!(
        !muted(&browser, &playing),
        "the chip's centre does not mute"
    );
}

#[gpui::test]
fn a_split_view_panes_speaker_mutes_and_unmutes_without_switching_panes(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let playing = browser.new_tab(cx, "https://example.org/");
    let shown = browser.new_tab(cx, "https://example.net/");
    browser.act(
        cx,
        Action::SplitTabs {
            tabs: vec![playing.clone(), shown.clone()],
            orientation: ardia_state::model::Orientation::Horizontal,
        },
    );
    browser.act(cx, Action::ActivateTab { tab: shown.clone() });
    browser.settle_rows(cx);
    audible(&browser, cx, &playing);
    assert!(
        browser
            .bounds(cx, selector("split-pane", &playing))
            .is_some(),
        "the tabs share a Split View row"
    );
    press_twice_and_check(
        &browser,
        cx,
        selector("pane-mute", &playing),
        &playing,
        &shown,
    );
}

#[gpui::test]
fn a_narrow_split_view_panes_speaker_stays_under_the_pointer_and_mutes(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    browser.act(
        cx,
        Action::UpdateSettings {
            patch: SettingsPatch::new().set("sidebarWidth", 160.0),
            from_sync: false,
        },
    );
    let playing = browser.new_tab(cx, "https://example.org/");
    let shown = browser.new_tab(cx, "https://example.net/");
    browser.act(
        cx,
        Action::SplitTabs {
            tabs: vec![playing.clone(), shown.clone()],
            orientation: ardia_state::model::Orientation::Horizontal,
        },
    );
    browser.act(cx, Action::ActivateTab { tab: shown.clone() });
    browser.settle_rows(cx);
    audible(&browser, cx, &playing);
    let pane = browser
        .bounds(cx, selector("split-pane", &playing))
        .expect("the tabs share a Split View row");
    let icon = crate::sidebar::tab_row::PANE_ICON;
    let shape = crate::sidebar::tab_row::split_pane_shape();
    assert!(
        f32::from(pane.size.width)
            < crate::sidebar::tab_row::pane_controls_width(shape)
                + crate::sidebar::tab_row::pane_favicon_width(icon)
                + crate::sidebar::tab_row::pane_speaker_width(icon),
        "the pane {pane:?} is too narrow for the favicon, the speaker and the close button"
    );
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_move(point(px(1.), px(400.)), None, Modifiers::none());
    visual.run_until_parked();
    browser.redraw(cx);
    let resting = browser
        .bounds(cx, selector("pane-mute", &playing))
        .expect("the resting pane shows its speaker");
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_move(resting.center(), None, Modifiers::none());
    visual.run_until_parked();
    browser.redraw(cx);
    let hovered = browser
        .bounds(cx, selector("pane-mute", &playing))
        .expect("the hovered pane keeps its speaker");
    assert_eq!(hovered, resting, "hovering the pane moved its speaker");
    let close = browser
        .bounds(cx, selector("split-pane-close", &playing))
        .expect("the hovered pane shows its close button");
    assert!(
        hovered.right() <= close.left(),
        "{hovered:?} runs under {close:?}"
    );
    assert!(
        close.right() <= pane.right(),
        "{close:?} spills past {pane:?}"
    );
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_click(resting.center(), Modifiers::none());
    visual.run_until_parked();
    assert!(
        muted(&browser, &playing),
        "the click where the speaker rested mutes"
    );
    assert_eq!(browser.active(), shown, "the click selects no pane");
}

fn pinned_tile(browser: &Browser, cx: &mut TestAppContext, tab: &TabId) {
    browser.act(
        cx,
        Action::SetPin {
            tab: tab.clone(),
            pin: Some(TabPin::TILE),
        },
    );
}

fn quiet(browser: &Browser, cx: &mut TestAppContext, tab: &TabId) {
    browser.act(
        cx,
        Action::UpdatePage {
            tab: tab.clone(),
            update: PageUpdate {
                audible: Some(false),
                ..PageUpdate::default()
            },
        },
    );
    browser.redraw(cx);
}

fn shows(browser: &Browser, cx: &mut TestAppContext, name: &'static str) -> bool {
    browser.bounds(cx, name).is_some()
}

fn pinned_speaker_lifecycle(
    browser: &Browser,
    cx: &mut TestAppContext,
    name: &'static str,
    face: &'static str,
) {
    let playing = browser.active();
    pinned_tile(browser, cx, &playing);
    let shown = browser.new_tab(cx, "https://example.net/");
    browser.redraw(cx);
    assert!(shows(browser, cx, face), "the pinned face renders");
    assert!(
        !shows(browser, cx, name),
        "a quiet pinned tab shows no speaker"
    );
    audible(browser, cx, &playing);
    assert!(
        shows(browser, cx, name),
        "a playing pinned tab shows its speaker"
    );
    press_twice_and_check(browser, cx, name, &playing, &shown);
    browser.redraw(cx);
    browser.click(cx, name);
    assert!(muted(browser, &playing));
    quiet(browser, cx, &playing);
    assert!(
        shows(browser, cx, name),
        "a muted pinned tab keeps its speaker after the sound stops"
    );
    browser.click(cx, name);
    assert!(!muted(browser, &playing), "the muted speaker unmutes");
    assert_eq!(browser.active(), shown, "unmuting selects nothing");
    browser.redraw(cx);
    browser.click(cx, face);
    assert_eq!(browser.active(), playing, "the pinned face still selects");
    assert!(!muted(browser, &playing), "the pinned face does not mute");
}

fn share(browser: &Browser, tab: &TabId, capturer: &TabId) {
    browser.host.set_share_bar(
        tab,
        capturer,
        crate::media::share::TabShare {
            captured: tab.clone(),
            origin: "https://meet.example".into(),
            dismissed: Default::default(),
        },
    );
}

fn step(browser: &Browser, cx: &mut TestAppContext, ms: u64) {
    crate::sidebar::motion_clock::advance(std::time::Duration::from_millis(ms));
    browser.redraw(cx);
}

fn capture_takes_the_pinned_speakers_corner(
    browser: &Browser,
    cx: &mut TestAppContext,
    name: &'static str,
) {
    use crate::sidebar::motion_clock;
    use crate::sidebar::tab_badge_motion::{BADGE_MS, speaker};
    let playing = browser.active();
    pinned_tile(browser, cx, &playing);
    let capturer = browser.new_tab(cx, "https://meet.example/room");
    audible(browser, cx, &playing);
    assert!(
        shows(browser, cx, name),
        "a playing pinned tab shows its speaker"
    );
    let badge = selector("capture-badge", &playing);
    motion_clock::step_by_hand();
    let window = browser.window.as_str().to_owned();

    share(browser, &playing, &capturer);
    browser.redraw(cx);
    step(browser, cx, BADGE_MS / 2);
    assert!(shows(browser, cx, badge), "the capture badge fades in");
    assert!(
        !shows(browser, cx, name),
        "the capture badge takes the corner from the speaker"
    );
    step(browser, cx, BADGE_MS);
    assert!(shows(browser, cx, badge));
    assert!(!shows(browser, cx, name));

    let state = browser.state();
    let mutes = ardia_state::mute::toggle_mute(&state, state.tab(playing.as_str()).expect("open"));
    for action in mutes {
        browser.act(cx, action);
    }
    browser.redraw(cx);
    assert!(muted(browser, &playing), "the tab mutes during capture");
    assert!(
        !shows(browser, cx, name),
        "muting during capture keeps the speaker hidden"
    );

    browser.host.clear_share_bar(&playing);
    browser.redraw(cx);
    assert!(
        !shows(browser, cx, name),
        "the capture badge starts fading out"
    );
    step(browser, cx, BADGE_MS - 1);
    assert!(
        !shows(browser, cx, name),
        "the speaker waits through the last visible capture frame"
    );
    step(browser, cx, 2);
    assert!(
        shows(browser, cx, name),
        "the speaker returns once the capture badge is gone"
    );
    let back = speaker(&window, &playing, true, true);
    assert!(
        back.moving && back.presence < 0.01,
        "the speaker fades in from zero, not from {}",
        back.presence
    );
    assert!(back.muted, "the returned speaker shows the mute");
    step(browser, cx, BADGE_MS);
    browser.click(cx, name);
    assert!(!muted(browser, &playing), "the returned speaker unmutes");
    assert_eq!(browser.active(), capturer, "unmuting selects nothing");

    share(browser, &playing, &capturer);
    browser.redraw(cx);
    step(browser, cx, BADGE_MS);
    assert!(!shows(browser, cx, name));
    quiet(browser, cx, &playing);
    browser.host.clear_share_bar(&playing);
    browser.redraw(cx);
    step(browser, cx, BADGE_MS * 2);
    step(browser, cx, BADGE_MS * 2);
    assert!(
        !shows(browser, cx, name),
        "a tab that went quiet during capture comes back without a speaker"
    );
    motion_clock::run_freely();
}

#[gpui::test]
fn a_top_app_tiles_capture_badge_takes_the_speakers_corner(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let playing = browser.active();
    capture_takes_the_pinned_speakers_corner(&browser, cx, selector("tile-mute", &playing));
}

#[gpui::test]
fn a_pinned_strip_tabs_capture_badge_takes_the_speakers_corner(cx: &mut TestAppContext) {
    let browser = top_strip(cx);
    let playing = browser.active();
    capture_takes_the_pinned_speakers_corner(&browser, cx, selector("strip-pin-mute", &playing));
}

#[gpui::test]
fn a_top_app_tiles_speaker_badge_mutes_without_selecting(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let playing = browser.active();
    pinned_tile(&browser, cx, &playing);
    browser.act(
        cx,
        Action::UpdateSettings {
            patch: SettingsPatch::new().set("showTopAppBadges", true),
            from_sync: false,
        },
    );
    let shown = browser.new_tab(cx, "https://example.net/");
    audible(&browser, cx, &playing);
    press_twice_and_check(
        &browser,
        cx,
        selector("tile-mute", &playing),
        &playing,
        &shown,
    );
}

#[gpui::test]
fn a_top_app_tiles_speaker_shows_and_mutes_with_badges_off(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let playing = browser.active();
    assert!(!browser.state().settings.show_top_app_badges);
    pinned_speaker_lifecycle(
        &browser,
        cx,
        selector("tile-mute", &playing),
        selector("tile", &playing),
    );
}

#[gpui::test]
fn a_pinned_strip_tabs_speaker_shows_and_mutes_without_selecting(cx: &mut TestAppContext) {
    let browser = top_strip(cx);
    let playing = browser.active();
    pinned_speaker_lifecycle(
        &browser,
        cx,
        selector("strip-pin-mute", &playing),
        selector("strip-pin", &playing),
    );
}

#[gpui::test]
fn a_hovered_strip_chip_keeps_its_speaker_and_close_button_apart(cx: &mut TestAppContext) {
    let browser = top_strip(cx);
    let playing = browser.active();
    let shown = browser.new_tab(cx, "https://example.net/");
    audible(&browser, cx, &playing);
    let chip = browser
        .bounds(cx, selector("strip-tab", &playing))
        .expect("the strip chip");
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_move(chip.center(), None, Modifiers::none());
    visual.run_until_parked();
    browser.redraw(cx);
    let speaker = browser
        .bounds(cx, selector("strip-mute", &playing))
        .expect("the speaker stays while hovered");
    let close = browser
        .bounds(cx, selector("strip-close", &playing))
        .expect("the hovered chip shows its close button");
    assert!(
        speaker.right() <= close.left(),
        "the speaker {speaker:?} runs under the close button {close:?}"
    );
    browser.click(cx, selector("strip-mute", &playing));
    assert!(muted(&browser, &playing));
    assert!(browser.state().tab(playing.as_str()).is_some());
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_move(chip.center(), None, Modifiers::none());
    visual.run_until_parked();
    browser.redraw(cx);
    browser.click(cx, selector("strip-close", &playing));
    assert!(
        browser.state().tab(playing.as_str()).is_none(),
        "the close button still closes"
    );
    assert_eq!(browser.active(), shown);
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_move(point(px(1.), px(400.)), None, Modifiers::none());
    visual.run_until_parked();
}

#[gpui::test]
fn a_hovered_rows_close_button_still_closes_a_playing_tab(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let playing = browser.active();
    let shown = browser.new_tab(cx, "https://example.net/");
    browser.act(
        cx,
        Action::ActivateTab {
            tab: playing.clone(),
        },
    );
    audible(&browser, cx, &playing);
    let row = super::support::tab_row(&browser, cx, &playing);
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_move(row.center(), None, Modifiers::none());
    visual.run_until_parked();
    browser.redraw(cx);
    let speaker = browser
        .bounds(cx, selector("row-mute", &playing))
        .expect("the speaker");
    let close = browser
        .bounds(cx, "row-close")
        .expect("the hovered row's close button");
    assert!(speaker.right() <= close.left());
    browser.click(cx, "row-close");
    assert!(browser.state().tab(playing.as_str()).is_none());
    assert_eq!(browser.active(), shown);
}
