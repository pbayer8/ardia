use std::time::Duration;

use ardia_state::bookmarks::BookmarkNode;
use ardia_state::shortcuts::Shortcut;
use ardia_state::{Action, TabId};
use gpui::{AppContext as _, TestAppContext};

use super::support::Browser;
use crate::window::browser_window::PAGE_FOCUS_RESTORE_WINDOW;

const FRAME: Duration = Duration::from_micros(16_667);
const PEEK_URL: &str = "https://peek.example/page";

fn rebound(browser: &Browser, cx: &mut TestAppContext, keys: &[(&str, Option<&str>)]) {
    for (id, glyphs) in keys {
        browser.act(
            cx,
            Action::SetShortcut {
                id: (*id).to_owned(),
                shortcut: glyphs.map(|glyphs| Shortcut::parse_glyphs(glyphs).expect("keys")),
            },
        );
    }
    browser.redraw(cx);
}

fn search_tabs_open(browser: &Browser) -> bool {
    crate::sidebar::search_tabs::is_open(browser.window.as_str())
}

fn bookmarked(browser: &Browser, url: &str) -> bool {
    let state = browser.state();
    let Some(window) = state.window(browser.window.as_str()) else {
        return false;
    };
    state.bookmarks_of(&window.profile_id).is_some_and(|tree| {
        tree.nodes()
            .any(|node| matches!(node, BookmarkNode::Url { url: kept, .. } if kept == url))
    })
}

fn frames(browser: &Browser, cx: &mut TestAppContext, count: usize) {
    for _ in 0..count {
        std::thread::sleep(FRAME);
        cx.executor().advance_clock(FRAME);
        cx.update_window(browser.handle.into(), |_, window, cx| {
            window.simulate_next_frame(cx);
        })
        .expect("the window is open");
        cx.run_until_parked();
    }
}

fn copied(cx: &mut TestAppContext) -> Option<String> {
    cx.read_from_clipboard().and_then(|item| item.text())
}

fn peeked(browser: &Browser, cx: &mut TestAppContext) -> TabId {
    let source = browser.new_tab(cx, "https://source.test/");
    browser.act(
        cx,
        Action::OpenPeek {
            window: browser.window.clone(),
            url: PEEK_URL.into(),
            source: Some(source),
        },
    );
    browser
        .state()
        .shown_peek(browser.window.as_str())
        .expect("a peek")
        .tab_id
        .clone()
}

#[gpui::test]
fn a_rebound_search_tabs_runs_on_its_new_keys_and_not_its_old_ones(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    rebound(&browser, cx, &[("searchTabs", Some("⇧⌘E"))]);
    browser.keys(cx, "cmd-shift-a");
    assert!(
        !search_tabs_open(&browser),
        "the old ⇧⌘A no longer opens it"
    );
    browser.keys(cx, "cmd-shift-e");
    assert!(search_tabs_open(&browser), "the new ⇧⌘E opens it");
}

#[gpui::test]
fn cmd_d_duplicates_once_bookmark_lets_it_go(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    rebound(
        &browser,
        cx,
        &[("bookmarkPage", None), ("duplicateTab", Some("⌘D"))],
    );
    let page = browser
        .state()
        .active_tab(browser.window.as_str())
        .expect("a page")
        .url
        .clone();
    let before = browser.tab_count();
    browser.keys(cx, "cmd-d");
    assert_eq!(browser.tab_count(), before + 1, "⌘D duplicates the tab");
    assert!(!bookmarked(&browser, &page), "⌘D bookmarks nothing");
}

#[gpui::test]
fn cmd_d_still_duplicates_after_reopening_from_saved_settings(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    rebound(
        &browser,
        cx,
        &[("bookmarkPage", None), ("duplicateTab", Some("⌘D"))],
    );
    let saved = browser.state().settings.shortcuts.clone();
    let browser = browser.reopened(cx);
    let shortcuts = &browser.state().settings.shortcuts;
    assert_eq!(
        shortcuts.get("bookmarkPage"),
        Some(&vec![String::new()]),
        "the cleared Bookmark stays cleared"
    );
    assert_eq!(
        shortcuts.get("duplicateTab"),
        saved.get("duplicateTab"),
        "Duplicate Tab keeps ⌘D"
    );
    assert_eq!(
        crate::keybindings::hint(&browser.state(), "bookmarkPage"),
        None,
        "no default key comes back to Bookmark"
    );
    let page = browser
        .state()
        .active_tab(browser.window.as_str())
        .expect("a page")
        .url
        .clone();
    let before = browser.tab_count();
    browser.keys(cx, "cmd-d");
    assert_eq!(
        browser.tab_count(),
        before + 1,
        "⌘D duplicates the tab after reopening"
    );
    assert!(
        !bookmarked(&browser, &page),
        "⌘D bookmarks nothing after reopening"
    );
}

#[gpui::test]
fn copy_url_copies_the_peek_from_the_chrome(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    peeked(&browser, cx);
    browser.open_peek_fully(cx);
    browser.keys(cx, "cmd-shift-c");
    assert_eq!(copied(cx).as_deref(), Some(PEEK_URL));
}

#[gpui::test]
fn copy_url_copies_the_peek_while_its_page_has_the_keyboard(cx: &mut TestAppContext) {
    let browser = Browser::open(cx);
    let peek = peeked(&browser, cx);
    browser.host.set_native_views(
        peek.clone(),
        Some(ardia_engine::NativeViewHandle(
            std::ptr::NonNull::<u8>::dangling().as_ptr().cast(),
        )),
        None,
    );
    browser.redraw(cx);
    browser.open_peek_fully(cx);
    std::thread::sleep(PAGE_FOCUS_RESTORE_WINDOW + Duration::from_millis(50));
    frames(&browser, cx, 40);
    let page_focused = browser
        .handle
        .update(cx, |view, window, cx| {
            view.natives
                .focus_handle(&peek, cx)
                .is_some_and(|handle| handle.is_focused(window))
        })
        .expect("the window is open");
    assert!(page_focused, "the peek page has the keyboard");
    browser.keys(cx, "cmd-shift-c");
    assert_eq!(copied(cx).as_deref(), Some(PEEK_URL));
}
