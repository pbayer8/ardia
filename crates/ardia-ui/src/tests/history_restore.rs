use super::support::{Browser, press};
use crate::UiHost;
use ardia_state::settings::SettingsPatch;
use ardia_state::{Action, GroupId, TabId};
use gpui::{Modifiers, TestAppContext, VisualTestContext};
use std::time::Duration;

fn setup(cx: &mut TestAppContext, layout: &str) -> Browser {
    Browser::open_with(cx, |host| {
        host.dispatch(Action::UpdateSettings {
            patch: SettingsPatch::new()
                .set("tabLayout", layout)
                .set("showTabHoverMenu", true),
            from_sync: false,
        });
    })
}

fn record(browser: &Browser, cx: &mut TestAppContext, tab: &TabId, url: &str) {
    browser.act(
        cx,
        Action::RecordTabVisit {
            tab: tab.clone(),
            engine: ardia_state::model::PageEngine::Chromium,
            profile: browser.state().tabs[tab].profile_id.clone(),
            url: url.into(),
            title: url.into(),
            favicon: None,
        },
    );
}

fn group(browser: &Browser, cx: &mut TestAppContext, tabs: &[TabId], name: &str) -> GroupId {
    browser.act(
        cx,
        Action::GroupTabs {
            tabs: tabs.to_vec(),
            name: name.into(),
            pinned: false,
        },
    );
    browser
        .state()
        .groups
        .values()
        .find(|group| group.name == name)
        .unwrap()
        .id
        .clone()
}

fn hover(browser: &Browser, cx: &mut TestAppContext, selector: &'static str) {
    let bounds = browser
        .bounds(cx, selector)
        .expect("the recorded group is visible");
    let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
    visual.simulate_mouse_move(bounds.center(), None, Modifiers::none());
    visual.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(
        ardia_theme::motion::HOVER_CARD_DELAY_MS + 1,
    ));
    browser.redraw(cx);
}

fn url_count(browser: &Browser, url: &str) -> usize {
    browser
        .state()
        .view_tabs(browser.window.as_str(), None)
        .into_iter()
        .filter(|tab| tab.url == url)
        .count()
}

#[gpui::test]
fn putting_back_a_collapsed_group_pulses_its_plate_with_its_heading(cx: &mut TestAppContext) {
    use crate::sidebar::{group_list, motion_clock};
    use ardia_state::groups::GroupColor;
    use gpui::AppContext as _;

    for layout in ["sidebar", "top"] {
        let browser = setup(cx, layout);
        let member = browser.new_tab(cx, "https://member.test/");
        let folder = group(&browser, cx, std::slice::from_ref(&member), "Project");
        browser.act(
            cx,
            Action::UpdateGroup {
                group: folder.clone(),
                patch: ardia_state::actions::GroupPatch {
                    color: Some(Some(GroupColor::Red)),
                    ..Default::default()
                },
            },
        );
        let outside = browser.new_tab(cx, "https://outside.test/");
        record(&browser, cx, &member, "https://member.test/");
        record(&browser, cx, &outside, "https://outside.test/");
        browser.keys(cx, "cmd-shift-y");
        browser.redraw(cx);
        let heading: &'static str =
            Box::leak(format!("history-snapshot-group-face:{folder}").into_boxed_str());
        let clear = gpui::transparent_black();
        let tint = group_list::group_surface(Some(GroupColor::Red), (clear, clear)).0;
        let plate_width = |cx: &mut TestAppContext| {
            let center = browser.bounds(cx, heading).unwrap().center();
            cx.update_window(browser.handle.into(), |_, window, _| {
                let center = center.scale(window.scale_factor());
                window
                    .rendered_scene()
                    .quads
                    .iter()
                    .filter(|quad| {
                        quad.bounds.contains(&center)
                            && quad
                                .background
                                .as_solid()
                                .is_some_and(|color| color.h == tint.h && color.s == tint.s)
                    })
                    .map(|quad| quad.bounds.size.width.0)
                    .reduce(f32::max)
                    .expect("the colored group plate")
            })
            .unwrap()
        };
        for expanded in [false, true] {
            if expanded {
                browser.click(cx, heading);
                browser.redraw(cx);
            }
            let rest = plate_width(cx);
            hover(&browser, cx, heading);
            motion_clock::step_by_hand();
            browser.click(cx, "hover-card-put-back-group");
            let step = Duration::from_millis(50);
            motion_clock::advance(step);
            cx.executor().advance_clock(step);
            browser.redraw(cx);
            let peak = plate_width(cx);
            motion_clock::run_freely();
            if expanded {
                assert!(
                    (peak - rest).abs() < 0.1,
                    "{layout}: expanded plate stayed put"
                );
            } else {
                assert!(
                    (1.045..1.055).contains(&(peak / rest)),
                    "{layout}: {rest} to {peak}"
                );
            }
            cx.executor().advance_clock(Duration::from_millis(300));
            browser.redraw(cx);
            assert!((plate_width(cx) - rest).abs() < 0.1);
        }
        browser
            .handle
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
    }
}

#[gpui::test]
fn snapshot_group_hover_reveals_a_nested_group_and_restores_its_members(cx: &mut TestAppContext) {
    for layout in ["sidebar", "top"] {
        cx.update(|cx| cx.set_reduce_motion(true));
        let browser = setup(cx, layout);
        let tabs = [
            "https://live-a.test/",
            "https://live-b.test/",
            "https://live-c.test/",
        ]
        .map(|url| browser.new_tab(cx, url));
        let outer = group(&browser, cx, &tabs, "Outer");
        let inner = group(&browser, cx, &tabs[1..], "Inner");
        assert_eq!(
            browser.state().groups[&inner].parent_id.as_ref(),
            Some(&outer)
        );
        for (tab, url) in tabs.iter().zip([
            "https://recorded-a.test/",
            "https://recorded-b.test/",
            "https://recorded-c.test/",
        ]) {
            record(&browser, cx, tab, url);
        }
        browser.keys(cx, "cmd-shift-y");
        browser.redraw(cx);
        let history = browser.active();
        let outer = Box::leak(format!("history-snapshot-group-face:{outer}").into_boxed_str());
        let inner = Box::leak(format!("history-snapshot-group-face:{inner}").into_boxed_str());
        hover(&browser, cx, outer);
        browser.click(cx, "hover-card-view-in-timeline");
        browser.redraw(cx);
        hover(&browser, cx, inner);
        browser.click(cx, "hover-card-put-back-group");
        browser.redraw(cx);
        let check = browser.bounds(cx, "history-put-back-check").unwrap();
        assert!(browser.bounds(cx, inner).unwrap().contains(&check.center()));
        assert_eq!(url_count(&browser, "https://recorded-a.test/"), 0);
        assert_eq!(url_count(&browser, "https://recorded-b.test/"), 1);
        assert_eq!(url_count(&browser, "https://recorded-c.test/"), 1);
        assert_eq!(browser.active(), history);
        hover(&browser, cx, outer);
        browser.click(cx, "hover-card-put-back-group");
        assert_eq!(url_count(&browser, "https://recorded-a.test/"), 1);
        assert_eq!(url_count(&browser, "https://recorded-b.test/"), 1);
        assert_eq!(url_count(&browser, "https://recorded-c.test/"), 1);
        assert_eq!(browser.active(), history);
        browser
            .handle
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
    }
}

#[gpui::test]
fn restore_snapshot_freezes_its_selection_and_supports_both_modes_and_cancel(
    cx: &mut TestAppContext,
) {
    for (layout, live_bar, close_others) in
        [("sidebar", "sidebar", false), ("top", "tab-strip", true)]
    {
        let browser = setup(cx, layout);
        let source = browser.active();
        let present_url = browser.state().tabs[&source].url.clone();
        let second = browser.new_tab(cx, "https://unrelated.test/");
        let recorded = "https://recorded.test/";
        let changed = "https://changed-after-dialog-opened.test/";
        record(&browser, cx, &source, &present_url);
        record(&browser, cx, &second, recorded);
        browser.keys(cx, "cmd-shift-y");
        browser.redraw(cx);
        let history = browser.active();
        let count = browser.tab_count();
        for dismiss in ["escape", "close", "tab-space"] {
            browser.click(cx, "history-restore-snapshot");
            assert!(browser.bounds(cx, "history-restore-dialog").is_some());
            match dismiss {
                "escape" => browser.keys(cx, "escape"),
                "close" => browser.click(cx, "history-restore-close"),
                _ => {
                    browser.keys(cx, "tab");
                    press(cx, browser.handle.into(), "space");
                }
            }
            browser.redraw(cx);
            assert!(
                browser.bounds(cx, "history-restore-dialog").is_none(),
                "dismiss with {dismiss}"
            );
            assert_eq!(browser.tab_count(), count);
            assert_eq!(browser.active(), history);
        }
        browser.click(cx, "history-restore-snapshot");
        record(&browser, cx, &second, changed);
        browser.redraw(cx);
        if close_others {
            browser.click(cx, "history-restore-and-close");
        } else {
            browser.keys(cx, "enter");
        }
        browser.redraw(cx);
        assert!(browser.bounds(cx, "history-restore-dialog").is_none());
        assert!(browser.bounds(cx, "history-tab-snapshot").is_none());
        assert!(browser.bounds(cx, live_bar).is_some());
        assert_eq!(url_count(&browser, recorded), 1);
        assert_eq!(url_count(&browser, changed), 0);
        assert_eq!(url_count(&browser, &present_url), 1);
        assert_eq!(
            url_count(&browser, "https://unrelated.test/"),
            usize::from(!close_others)
        );
        let active_url = browser.state().tabs[&browser.active()].url.clone();
        assert!(active_url == recorded || active_url == present_url);
        assert!(!browser.state().tabs.contains_key(&history));
        browser.keys(cx, "cmd-shift-y");
        browser.redraw(cx);
        assert!(
            browser.bounds(cx, "history-tab-snapshot").is_some(),
            "Cmd+Y after a {layout} restore selected {:?}",
            browser.state().tabs[&browser.active()].url
        );
        assert_ne!(browser.active(), history);
        browser
            .handle
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
    }
}

#[gpui::test]
fn an_incomplete_snapshot_can_restore_known_tabs_without_closing_others(cx: &mut TestAppContext) {
    let browser = setup(cx, "sidebar");
    let unknown = browser.active();
    let other = browser.new_tab(cx, "https://live.test/");
    record(&browser, cx, &unknown, "   ");
    record(&browser, cx, &other, "https://recorded.test/");
    browser.keys(cx, "cmd-shift-y");
    browser.redraw(cx);
    let history = browser.active();
    browser.click(cx, "history-restore-snapshot");
    browser.click(cx, "history-restore-and-close");
    browser.redraw(cx);
    assert!(browser.bounds(cx, "history-restore-dialog").is_some());
    assert_eq!(browser.active(), history);
    assert!(browser.state().tabs.contains_key(&unknown));
    assert_eq!(url_count(&browser, "https://recorded.test/"), 0);
    browser.click(cx, "history-restore-tabs");
    browser.redraw(cx);
    assert!(browser.bounds(cx, "history-restore-dialog").is_none());
    assert!(browser.state().tabs.contains_key(&unknown));
    assert!(browser.state().tabs.contains_key(&other));
    assert_eq!(url_count(&browser, "https://recorded.test/"), 1);
    assert_eq!(
        browser.state().tabs[&browser.active()].url,
        "https://recorded.test/"
    );
    assert!(browser.bounds(cx, "history-tab-snapshot").is_none());
}

#[gpui::test]
fn snapshot_context_actions_work_with_hover_disabled(cx: &mut TestAppContext) {
    for layout in ["sidebar", "top"] {
        let browser = setup(cx, layout);
        browser.act(
            cx,
            Action::UpdateSettings {
                patch: SettingsPatch::new().set("showTabHoverMenu", false),
                from_sync: false,
            },
        );
        let standalone = browser.active();
        let member = browser.new_tab(cx, "https://live-member.test/");
        let folder = group(&browser, cx, std::slice::from_ref(&member), "Archive");
        record(&browser, cx, &standalone, "https://snapshot-tab.test/");
        record(&browser, cx, &member, "https://snapshot-member.test/");
        let generation = browser.state().tabs[&standalone].profile_generation;
        browser.keys(cx, "cmd-shift-y");
        browser.redraw(cx);
        let history = browser.active();
        let tab = Box::leak(
            format!("history-snapshot-tab-face:tab:{standalone}:{generation}").into_boxed_str(),
        );
        let folder = Box::leak(format!("history-snapshot-group-face:{folder}").into_boxed_str());
        let open = |cx: &mut TestAppContext, selector| {
            let at = browser
                .bounds(cx, selector)
                .expect("visible snapshot item")
                .center();
            let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
            visual.simulate_mouse_down(at, gpui::MouseButton::Right, Modifiers::none());
            visual.simulate_mouse_up(at, gpui::MouseButton::Right, Modifiers::none());
            visual.run_until_parked();
            assert!(browser.bounds(cx, "hover-card-view-in-timeline").is_some());
        };
        hover(&browser, cx, tab);
        assert!(browser.bounds(cx, "hover-card-put-back").is_none());
        open(cx, tab);
        browser.keys(cx, "escape");
        assert!(browser.bounds(cx, "hover-card-put-back").is_none());
        open(cx, tab);
        browser.click(cx, "history-restore-snapshot");
        assert!(browser.bounds(cx, "hover-card-put-back").is_none());
        browser.click(cx, "history-restore-close");
        open(cx, tab);
        browser.click(cx, "hover-card-put-back");
        assert_eq!(url_count(&browser, "https://snapshot-tab.test/"), 1);
        assert_eq!(browser.active(), history);
        open(cx, folder);
        browser.click(cx, "hover-card-view-in-timeline");
        assert!(browser.bounds(cx, "hover-card-put-back-group").is_none());
        open(cx, folder);
        browser.click(cx, "hover-card-put-back-group");
        assert_eq!(url_count(&browser, "https://snapshot-member.test/"), 1);
        assert_eq!(browser.active(), history);
        browser
            .handle
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
    }
}

#[gpui::test]
fn timeline_hover_reveals_and_restores_a_closed_group_member(cx: &mut TestAppContext) {
    use ardia_state::NewTab;

    for layout in ["sidebar", "top"] {
        let browser = setup(cx, layout);
        let url = "https://timeline-member.test/";
        let start = ardia_state::store::now_ms() - 3 * 60 * 60_000;
        let dispatch = |action, at| browser.host.store().dispatch_at(action, at).unwrap();
        let tab = dispatch(
            Action::NewTab {
                window: browser.window.clone(),
                tab: NewTab {
                    url: Some(url.into()),
                    ..Default::default()
                },
            },
            start,
        )
        .tab
        .unwrap();
        let generation = browser.state().tabs[&tab].profile_generation;
        dispatch(
            Action::GroupTabs {
                tabs: vec![tab.clone()],
                name: "Archive".into(),
                pinned: false,
            },
            start,
        );
        dispatch(
            Action::RecordTabVisit {
                tab: tab.clone(),
                profile: browser.state().tabs[&tab].profile_id.clone(),
                engine: ardia_state::model::PageEngine::Chromium,
                url: url.into(),
                title: "Recorded member".into(),
                favicon: None,
            },
            start,
        );
        for minute in (3..120).step_by(3) {
            dispatch(
                Action::RecordVisit {
                    profile: browser.state().tabs[&tab].profile_id.clone(),
                    url: "https://reading.test/".into(),
                    title: "Reading".into(),
                    favicon: None,
                },
                start + minute * 60_000,
            );
        }
        dispatch(
            Action::CloseTabs {
                tabs: vec![tab.clone()],
                last_closes_window: false,
            },
            start + 120 * 60_000,
        );
        browser.keys(cx, "cmd-shift-y");
        browser.redraw(cx);
        let history = browser.active();
        let face =
            Box::leak(format!("history-snapshot-tab-face:tab:{tab}:{generation}").into_boxed_str());
        assert!(browser.bounds(cx, face).is_none());
        let mark: &'static str =
            Box::leak(format!("history-timeline-visit:tab:{tab}:{generation}:0").into_boxed_str());
        let hover_mark = |cx: &mut TestAppContext, fraction: f32| {
            cx.executor().advance_clock(Duration::from_millis(16));
            browser.redraw(cx);
            let bounds = browser.bounds(cx, mark).expect("the recorded timeline bar");
            let at = gpui::point(
                bounds.left() + bounds.size.width * fraction,
                bounds.center().y,
            );
            let mut visual = VisualTestContext::from_window(browser.handle.into(), cx);
            visual.simulate_mouse_move(at, None, Modifiers::none());
            visual.run_until_parked();
            cx.executor().advance_clock(Duration::from_millis(
                ardia_theme::motion::HOVER_CARD_DELAY_MS + 1,
            ));
            browser.redraw(cx);
        };
        hover_mark(cx, 0.5);
        assert!(
            browser.bounds(cx, "hover-card-put-back").is_some(),
            "{layout}: mark {:?}, graph {:?}, snapshot {:?}, reveal {:?}",
            browser.bounds(cx, mark),
            browser.bounds(cx, "history-timeline-graph"),
            browser.bounds(cx, "history-tab-snapshot"),
            browser.bounds(cx, "hover-card-view-in-tab-bar"),
        );
        browser.click(cx, "hover-card-view-in-tab-bar");
        browser.redraw(cx);
        assert!(
            browser.bounds(cx, face).is_some(),
            "{layout}: the destination folder opens"
        );
        assert_eq!(url_count(&browser, url), 0);
        let revealed = browser.bounds(cx, mark).unwrap();
        hover_mark(cx, 0.33);
        browser.click(cx, "hover-card-view-in-tab-bar");
        browser.redraw(cx);
        assert_eq!(
            browser.bounds(cx, mark),
            Some(revealed),
            "{layout}: the playhead stayed put"
        );
        hover_mark(cx, 0.5);
        browser.click(cx, "hover-card-put-back");
        browser.redraw(cx);
        assert_eq!(url_count(&browser, url), 1);
        assert_eq!(browser.active(), history);
        assert!(browser.bounds(cx, face).is_some());
    }
}
