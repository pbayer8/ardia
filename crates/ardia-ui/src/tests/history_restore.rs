use super::support::Browser;
use crate::UiHost;
use ardia_state::settings::SettingsPatch;
use ardia_state::{Action, GroupId, TabId};
use gpui::{Modifiers, TestAppContext, VisualTestContext};
use std::time::Duration;

fn setup(cx: &mut TestAppContext, layout: &str) -> Browser {
    Browser::open_with(cx, |host| {
        host.dispatch(Action::UpdateSettings {
            patch: SettingsPatch::new()
                .set("historyTimeMachine", true)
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
fn snapshot_group_hover_reveals_a_nested_group_and_restores_its_members(cx: &mut TestAppContext) {
    for layout in ["sidebar", "top"] {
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
        browser.keys(cx, "cmd-y");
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
    let browser = setup(cx, "sidebar");
    let source = browser.active();
    let present_url = browser.state().tabs[&source].url.clone();
    let second = browser.new_tab(cx, "https://unrelated.test/");
    let recorded = "https://recorded.test/";
    let changed = "https://changed-after-dialog-opened.test/";
    record(&browser, cx, &source, &present_url);
    record(&browser, cx, &second, recorded);
    browser.keys(cx, "cmd-y");
    browser.redraw(cx);
    let history = browser.active();
    let count = browser.tab_count();
    for escape in [true, false] {
        browser.click(cx, "history-restore-snapshot");
        assert!(browser.bounds(cx, "history-restore-dialog").is_some());
        if escape {
            browser.keys(cx, "escape");
        } else {
            browser.click(cx, "history-restore-cancel");
        }
        browser.redraw(cx);
        assert!(
            browser.bounds(cx, "history-restore-dialog").is_none(),
            "cancel with Escape = {escape}"
        );
        assert_eq!(browser.tab_count(), count);
        assert_eq!(browser.active(), history);
    }
    browser.click(cx, "history-restore-snapshot");
    record(&browser, cx, &second, changed);
    browser.redraw(cx);
    browser.keys(cx, "enter");
    browser.redraw(cx);
    assert!(browser.bounds(cx, "history-restore-dialog").is_none());
    assert_eq!(url_count(&browser, recorded), 1);
    assert_eq!(url_count(&browser, changed), 0);
    assert_eq!(url_count(&browser, &present_url), 1);
    assert_eq!(url_count(&browser, "https://unrelated.test/"), 1);
    assert_eq!(browser.active(), history);

    browser.click(cx, "history-restore-snapshot");
    browser.click(cx, "history-restore-and-close");
    browser.redraw(cx);
    assert_eq!(url_count(&browser, recorded), 1);
    assert_eq!(url_count(&browser, changed), 0);
    assert_eq!(url_count(&browser, &present_url), 1);
    assert_eq!(url_count(&browser, "https://unrelated.test/"), 0);
    assert_eq!(browser.active(), history);
}

#[gpui::test]
fn an_incomplete_snapshot_can_restore_known_tabs_without_closing_others(cx: &mut TestAppContext) {
    let browser = setup(cx, "sidebar");
    let unknown = browser.active();
    let other = browser.new_tab(cx, "https://live.test/");
    record(&browser, cx, &unknown, "   ");
    record(&browser, cx, &other, "https://recorded.test/");
    browser.keys(cx, "cmd-y");
    browser.redraw(cx);
    let history = browser.active();
    browser.click(cx, "history-restore-snapshot");
    browser.click(cx, "history-restore-and-close");
    browser.redraw(cx);
    assert!(browser.bounds(cx, "history-restore-dialog").is_some());
    assert!(browser.state().tabs.contains_key(&unknown));
    assert_eq!(url_count(&browser, "https://recorded.test/"), 0);
    browser.click(cx, "history-restore-tabs");
    browser.redraw(cx);
    assert!(browser.bounds(cx, "history-restore-dialog").is_none());
    assert!(browser.state().tabs.contains_key(&unknown));
    assert!(browser.state().tabs.contains_key(&other));
    assert_eq!(url_count(&browser, "https://recorded.test/"), 1);
    assert_eq!(browser.active(), history);
}
