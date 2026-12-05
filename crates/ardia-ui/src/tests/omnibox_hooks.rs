use std::sync::Arc;

use ardia_state::Action;
use ardia_state::omnibox::providers::{PluginProvider, ProviderRow};
use ardia_state::omnibox::site_search::ScopeKind;
use ardia_state::omnibox::suggest::Suggestion;
use ardia_state::windows::WindowKind;
use gpui::TestAppContext;

use super::support::Browser;
use crate::mock::{HookAsk, HostCall, MockUiHost};
use crate::{OpenWindowTarget, UiHost, open_little_ardia_window};

fn hook(id: &str, keyword: Option<&str>, global: bool) -> PluginProvider {
    PluginProvider {
        id: format!("{}{id}", crate::omnibox::hero::HOOK_PROVIDER_PREFIX),
        title: id.to_owned(),
        keyword: keyword.map(str::to_owned),
        global,
    }
}

fn row(title: &str) -> ProviderRow {
    ProviderRow {
        title: title.to_owned(),
        url: format!("https://hooks.example/{title}"),
        subtitle: None,
        icon: None,
    }
}

fn provider_titles(items: &[Suggestion]) -> Vec<String> {
    items
        .iter()
        .filter_map(|item| match item {
            Suggestion::Provider { title, .. } => Some(title.clone()),
            _ => None,
        })
        .collect()
}

fn ask_for(asks: Vec<HookAsk>, text: &str) -> HookAsk {
    asks.into_iter()
        .rev()
        .find(|ask| ask.text == text)
        .unwrap_or_else(|| panic!("a hook query for {text}"))
}

#[gpui::test]
fn enter_waits_for_a_keyword_hooks_first_row(cx: &mut TestAppContext) {
    let browser = Browser::open_with(cx, |host| {
        host.set_hook_providers(vec![hook("Notes", Some("nt"), false)])
    });
    let tab = browser.active();
    browser.keys(cx, "cmd-l");
    browser.typed(cx, "nt");
    browser.typed(cx, " ");
    let scoped = browser.view(cx, |view| view.panel.scope.as_ref().map(|s| s.kind));
    assert_eq!(scoped, Some(ScopeKind::Provider));
    browser.typed(cx, "plan");
    browser.keys(cx, "enter");
    let navigated = |browser: &Browser| {
        browser
            .host
            .calls()
            .into_iter()
            .find_map(|call| match call {
                HostCall::Navigate { tab: t, input, .. } if t == tab => Some(input),
                _ => None,
            })
    };
    assert_eq!(navigated(&browser), None, "Enter waits for the hook");
    let ask = ask_for(browser.host.take_hook_asks(), "plan");
    let _ = ask.answer.send(vec![row("plan-doc")]);
    cx.run_until_parked();
    assert_eq!(
        navigated(&browser).as_deref(),
        Some("https://hooks.example/plan-doc"),
        "the hook's first row opens once it arrives"
    );
}

#[gpui::test]
fn a_hook_answer_after_sharing_turns_on_never_counts_an_enter_made_with_it_off(
    cx: &mut TestAppContext,
) {
    let dir = std::env::temp_dir().join(format!("ardia-ui-provider-enter-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    std::fs::write(
        dir.join("telemetry.json"),
        serde_json::json!({"version": 2, "sharing": false, "installId": "11111111-2222-4333-8444-555555555555", "decidedAt": 1, "askDoneAt": 1, "epoch": "provider-enter-off"}).to_string(),
    )
    .expect("doc");
    let _telemetry = ardia_telemetry::scope::isolated();
    let (client, _) = ardia_telemetry::client::start(ardia_telemetry::Config {
        data_dir: dir.clone(),
        info: ardia_telemetry::AppInfo {
            isolated: true,
            ..ardia_telemetry::AppInfo::default()
        },
        url: None,
        poster: None,
        continuing: true,
        launch_props: serde_json::Map::new(),
        io_dir: None,
    });
    let browser = Browser::open_with(cx, |host| {
        host.set_hook_providers(vec![hook("Notes", Some("nt"), false)])
    });
    browser.keys(cx, "cmd-l");
    browser.typed(cx, "nt");
    browser.typed(cx, " ");
    browser.typed(cx, "plan");
    browser.keys(cx, "enter");
    client.set_sharing(true, ardia_telemetry::SharingSource::Settings, None);
    let on = ardia_telemetry::consent_now();
    assert!(on.is_some());
    let ask = ask_for(browser.host.take_hook_asks(), "plan");
    let _ = ask.answer.send(vec![row("plan-doc")]);
    cx.run_until_parked();
    let fields = ardia_telemetry::counts::take(on.as_ref());
    ardia_telemetry::client::stop();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        fields.get("omnibox_provider_enter_answers").is_none(),
        "an Enter made with sharing off was counted after it turned on: {fields:?}"
    );
}

#[gpui::test]
fn an_older_reply_for_the_same_text_never_replaces_newer_rows(cx: &mut TestAppContext) {
    let browser = Browser::open_with(cx, |host| {
        host.set_hook_providers(vec![hook("Global", None, true)])
    });
    browser.keys(cx, "cmd-l");
    browser.typed(cx, "a");
    let first = ask_for(browser.host.take_hook_asks(), "a");
    browser.typed(cx, "b");
    browser.keys(cx, "backspace");
    let latest = ask_for(browser.host.take_hook_asks(), "a");
    let _ = latest.answer.send(vec![row("newer")]);
    cx.run_until_parked();
    let cancelled = first.answer.is_canceled();
    let _ = first.answer.send(vec![row("older")]);
    cx.run_until_parked();
    let titles = browser.view(cx, |view| provider_titles(&view.panel.result.items));
    assert!(titles.contains(&"newer".to_owned()), "{titles:?}");
    assert!(!titles.contains(&"older".to_owned()), "{titles:?}");
    assert!(cancelled, "the superseded query is cancelled");
}

#[gpui::test]
fn going_back_to_earlier_text_never_shows_rows_answered_before_the_newer_text(
    cx: &mut TestAppContext,
) {
    let browser = Browser::open_with(cx, |host| {
        host.set_hook_providers(vec![hook("First", None, true), hook("Second", None, true)])
    });
    browser.keys(cx, "cmd-l");
    browser.typed(cx, "a");
    for ask in browser.host.take_hook_asks() {
        let title = format!(
            "{}-a",
            ask.id
                .trim_start_matches(crate::omnibox::hero::HOOK_PROVIDER_PREFIX)
        );
        let _ = ask.answer.send(vec![row(&title)]);
    }
    cx.run_until_parked();
    let titles = browser.view(cx, |view| provider_titles(&view.panel.result.items));
    assert!(titles.contains(&"Second-a".to_owned()), "{titles:?}");
    browser.typed(cx, "b");
    let asks = browser.host.take_hook_asks();
    let first = asks
        .into_iter()
        .find(|ask| ask.text == "ab" && ask.id.ends_with("First"))
        .expect("the first hook is asked for the newer text");
    let _ = first.answer.send(vec![row("First-ab")]);
    cx.run_until_parked();
    browser.keys(cx, "backspace");
    let titles = browser.view(cx, |view| provider_titles(&view.panel.result.items));
    assert!(
        !titles.contains(&"Second-a".to_owned()),
        "rows from before the newer text's answer stay gone: {titles:?}"
    );
    assert!(!titles.contains(&"First-ab".to_owned()), "{titles:?}");
}

#[gpui::test]
fn a_private_window_never_looks_up_hook_providers(cx: &mut TestAppContext) {
    cx.update(crate::bind_global_keybindings);
    let host = MockUiHost::fresh();
    host.set_hook_providers(vec![hook("Global", None, true)]);
    let window = host
        .open_window(WindowKind::Incognito, Some("https://private.example"))
        .expect("a private window");
    let shared: Arc<dyn UiHost> = host.clone();
    let handle = cx
        .update(|cx| {
            crate::open_browser_window(
                shared,
                OpenWindowTarget {
                    window_id: window.clone(),
                    ..OpenWindowTarget::default()
                },
                cx,
            )
        })
        .expect("opens");
    handle
        .update(cx, |_, window, _| window.activate_window())
        .expect("open");
    cx.run_until_parked();
    cx.simulate_keystrokes(handle, &crate::tests::support::chord("cmd-l"));
    cx.simulate_input(handle, "abc");
    cx.run_until_parked();
    assert_eq!(host.hook_lookups(), 0);
    assert!(host.take_hook_asks().is_empty());
}

#[gpui::test]
fn little_ardia_shows_global_hook_rows(cx: &mut TestAppContext) {
    cx.update(crate::bind_global_keybindings);
    let host = MockUiHost::fresh();
    host.set_hook_providers(vec![hook("Global", None, true)]);
    let id = host
        .open_window(WindowKind::LittleArdia, Some("https://news.example/story"))
        .expect("a little window");
    let shared: Arc<dyn UiHost> = host.clone();
    let handle = cx
        .update(|cx| {
            open_little_ardia_window(
                shared,
                OpenWindowTarget {
                    window_id: id.clone(),
                    ..OpenWindowTarget::default()
                },
                cx,
            )
        })
        .expect("little ardia opens")
        .downcast::<crate::little_ardia::LittleArdiaWindowView>()
        .expect("a little ardia window");
    handle
        .update(cx, |_, window, _| window.activate_window())
        .expect("open");
    cx.run_until_parked();
    cx.simulate_keystrokes(handle.into(), &crate::tests::support::chord("cmd-l"));
    cx.run_until_parked();
    cx.simulate_input(handle.into(), "deck");
    cx.run_until_parked();
    let ask = ask_for(host.take_hook_asks(), "deck");
    let _ = ask.answer.send(vec![row("deck-row")]);
    cx.run_until_parked();
    let titles = handle
        .read_with(cx, |view, _| provider_titles(&view.panel().result.items))
        .expect("open");
    assert_eq!(titles, ["deck-row"]);
}

#[gpui::test]
fn little_ardia_enter_waits_for_a_keyword_hooks_first_row(cx: &mut TestAppContext) {
    cx.update(crate::bind_global_keybindings);
    let host = MockUiHost::fresh();
    host.set_hook_providers(vec![hook("Notes", Some("nt"), false)]);
    let id = host
        .open_window(WindowKind::LittleArdia, Some("https://news.example/story"))
        .expect("a little window");
    let shared: Arc<dyn UiHost> = host.clone();
    let handle = cx
        .update(|cx| {
            open_little_ardia_window(
                shared,
                OpenWindowTarget {
                    window_id: id.clone(),
                    ..OpenWindowTarget::default()
                },
                cx,
            )
        })
        .expect("little ardia opens")
        .downcast::<crate::little_ardia::LittleArdiaWindowView>()
        .expect("a little ardia window");
    handle
        .update(cx, |_, window, _| window.activate_window())
        .expect("open");
    cx.run_until_parked();
    cx.simulate_keystrokes(handle.into(), &crate::tests::support::chord("cmd-l"));
    cx.run_until_parked();
    cx.simulate_input(handle.into(), "nt");
    cx.run_until_parked();
    cx.simulate_input(handle.into(), " ");
    cx.run_until_parked();
    let scoped = handle
        .read_with(cx, |view, _| view.panel().scope.as_ref().map(|s| s.kind))
        .expect("open");
    assert_eq!(scoped, Some(ScopeKind::Provider));
    cx.simulate_input(handle.into(), "plan");
    cx.run_until_parked();
    cx.simulate_keystrokes(handle.into(), "enter");
    cx.run_until_parked();
    let navigated = |host: &MockUiHost| {
        host.calls().into_iter().find_map(|call| match call {
            HostCall::Navigate { input, .. } => Some(input),
            _ => None,
        })
    };
    assert_eq!(navigated(&host), None, "Enter waits for the hook");
    let ask = ask_for(host.take_hook_asks(), "plan");
    let _ = ask.answer.send(vec![row("plan-doc")]);
    cx.run_until_parked();
    assert_eq!(
        navigated(&host).as_deref(),
        Some("https://hooks.example/plan-doc"),
        "the hook's first row opens once it arrives"
    );
}

#[gpui::test]
fn an_empty_split_pane_shows_global_hook_rows(cx: &mut TestAppContext) {
    let browser = Browser::open_with(cx, |host| {
        host.set_hook_providers(vec![hook("Global", None, true)])
    });
    browser.act(
        cx,
        Action::OpenSplitPane {
            window: browser.window.clone(),
            side: ardia_state::splits::SplitSide::Right,
            url: None,
        },
    );
    browser.redraw(cx);
    let empty = browser.active();
    browser.typed(cx, "deck");
    let ask = ask_for(browser.host.take_hook_asks(), "deck");
    let _ = ask.answer.send(vec![row("deck-row")]);
    cx.run_until_parked();
    let titles = browser.view(cx, |view| {
        view.split_empty
            .panes
            .get(&empty)
            .map(|pane| provider_titles(&pane.panel.result.items))
            .unwrap_or_default()
    });
    assert_eq!(titles, ["deck-row"]);
}

#[gpui::test]
fn an_empty_split_pane_keeps_a_keyword_and_space_as_typed_text(cx: &mut TestAppContext) {
    let browser = Browser::open_with(cx, |host| {
        host.set_hook_providers(vec![hook("Notes", Some("nt"), false)])
    });
    browser.act(
        cx,
        Action::OpenSplitPane {
            window: browser.window.clone(),
            side: ardia_state::splits::SplitSide::Right,
            url: None,
        },
    );
    browser.redraw(cx);
    let empty = browser.active();
    browser.typed(cx, "nt");
    browser.typed(cx, " ");
    browser.typed(cx, "plan");
    let (scope, text) = browser.view(cx, |view| {
        view.split_empty
            .panes
            .get(&empty)
            .map(|pane| (pane.panel.scope.clone(), pane.text.clone()))
            .expect("the empty pane")
    });
    assert_eq!(scope, None, "the split field never enters a keyword scope");
    assert_eq!(text, "nt plan");
}

#[gpui::test]
fn a_remote_provider_asks_once_typing_pauses_and_never_for_text_typed_past(
    cx: &mut TestAppContext,
) {
    let browser = Browser::open_with(cx, |host| {
        host.approve_automation();
        host.dispatch(Action::UpdateSettings {
            patch: ardia_state::settings::SettingsPatch::new().set(
                "omniboxProviders",
                serde_json::json!([{ "global": true, "suggest": "https://suggest.example/?q={query}" }]),
            ),
            from_sync: false,
        });
    });
    browser.keys(cx, "cmd-l");
    browser.typed(cx, "cat");
    let provider_asks = |browser: &Browser| -> Vec<String> {
        browser
            .host
            .take_suggestion_asks()
            .into_iter()
            .map(|ask| ask.url)
            .filter(|url| url.starts_with("https://suggest.example/"))
            .collect()
    };
    assert!(
        provider_asks(&browser).is_empty(),
        "nothing is sent before typing pauses"
    );
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(
            crate::omnibox::provider_queries::REMOTE_DEBOUNCE_MS / 2,
        ));
    browser.typed(cx, "s");
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(
            crate::omnibox::provider_queries::REMOTE_DEBOUNCE_MS,
        ));
    cx.run_until_parked();
    assert_eq!(provider_asks(&browser), ["https://suggest.example/?q=cats"]);
}

#[gpui::test]
fn scoped_keyword_hook_queries_with_empty_text_on_space(cx: &mut TestAppContext) {
    let browser = Browser::open_with(cx, |host| {
        host.set_hook_providers(vec![hook("Notes", Some("nt"), false)])
    });
    browser.keys(cx, "cmd-l");
    browser.typed(cx, "nt");
    browser.typed(cx, " ");
    let scoped = browser.view(cx, |view| view.panel.scope.as_ref().map(|s| s.kind));
    assert_eq!(scoped, Some(ScopeKind::Provider));
    let ask = ask_for(browser.host.take_hook_asks(), "");
    let _ = ask.answer.send(vec![row("recent-note")]);
    cx.run_until_parked();
    let titles = browser.view(cx, |view| provider_titles(&view.panel.result.items));
    assert_eq!(titles, vec!["recent-note".to_owned()]);
}

#[gpui::test]
fn scoped_keyword_hook_queries_with_empty_text_on_tab(cx: &mut TestAppContext) {
    let browser = Browser::open_with(cx, |host| {
        host.set_hook_providers(vec![hook("Notes", Some("nt"), false)])
    });
    browser.keys(cx, "cmd-l");
    browser.typed(cx, "nt");
    browser.keys(cx, "tab");
    let scoped = browser.view(cx, |view| view.panel.scope.as_ref().map(|s| s.kind));
    assert_eq!(scoped, Some(ScopeKind::Provider));
    let ask = ask_for(browser.host.take_hook_asks(), "");
    let _ = ask.answer.send(vec![row("tab-note")]);
    cx.run_until_parked();
    let titles = browser.view(cx, |view| provider_titles(&view.panel.result.items));
    assert_eq!(titles, vec!["tab-note".to_owned()]);
}
