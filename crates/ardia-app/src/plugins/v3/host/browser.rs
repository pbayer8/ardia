use std::collections::HashMap;
use std::sync::{Arc, Weak};

use ardia_shell::{HostModule, Signature};
use ardia_state::windows::WindowKind;
use ardia_state::{Action, BrowserState, NewTab, TabId, WindowId};
use parking_lot::Mutex;
use serde_json::{Value, json};

use super::{PluginCtx, STOPPED, options_arg, text_arg};

pub const TABS: &str = "ardia/tabs";
pub const BROWSER: &str = "ardia/browser";
pub const MAX_URL_BYTES: usize = 8 * 1024;
pub const TAB_INFO: &str = "{ id: string; windowId: string; url: string; title: string; profile: string; profileName: string; space: string; loading: boolean; active: boolean; pinned: boolean; private: boolean }";
pub const CONTROL_METHODS: &[&str] = &[
    "tabs.list",
    "tabs.get",
    "tabs.navigate",
    "tabs.reload",
    "tabs.back",
    "tabs.forward",
    "tabs.duplicate",
    "tabs.snapshot",
    "tabs.waitSettled",
    "windows.get",
    "windows.focus",
    "spaces.list",
    "profiles.list",
    "bookmarks.search",
    "bookmarks.tree",
    "history.search",
];
pub const PAGE_METHODS: &[&str] = &["tabs.snapshot", "tabs.waitSettled"];

pub fn call_refusal(method: &str, cdp: bool) -> Option<String> {
    if !CONTROL_METHODS.contains(&method) {
        return Some(format!("{method} isn't open to plugins"));
    }
    (PAGE_METHODS.contains(&method) && !cdp)
        .then(|| format!("{method} reads page contents, so the plugin must ask for cdp"))
}

#[derive(Clone, Debug, PartialEq)]
pub struct TabInfo {
    pub id: String,
    pub window: String,
    pub url: String,
    pub title: String,
    pub profile: String,
    pub profile_name: String,
    pub loading: bool,
    pub active: bool,
    pub pinned: bool,
    pub private: bool,
}

impl TabInfo {
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "windowId": self.window,
            "url": self.url,
            "title": self.title,
            "profile": self.profile,
            "profileName": self.profile_name,
            "space": self.profile_name,
            "loading": self.loading,
            "active": self.active,
            "pinned": self.pinned,
            "private": self.private,
        })
    }
}

fn window_visible(state: &BrowserState, window: &WindowId, private_windows: bool) -> bool {
    state.window(window.as_str()).is_some_and(|listed| {
        let private = listed.kind == WindowKind::Incognito || listed.profile_id.is_incognito();
        matches!(
            listed.kind,
            WindowKind::Main | WindowKind::LittleArdia | WindowKind::Incognito
        ) && (private_windows || !private)
    })
}

pub fn tab_info(state: &BrowserState, tab: &TabId) -> Option<TabInfo> {
    let found = state.tab(tab.as_str())?;
    let profile_name = state
        .profile(found.profile_id.as_str())
        .map(|profile| profile.name.clone())
        .unwrap_or_default();
    Some(TabInfo {
        id: found.id.to_string(),
        window: found.window_id.to_string(),
        url: found.url.clone(),
        title: found
            .custom_title
            .clone()
            .unwrap_or_else(|| found.title.clone()),
        profile: found.profile_id.to_string(),
        profile_name,
        loading: found.live.loading,
        active: state
            .active_tab(found.window_id.as_str())
            .is_some_and(|active| active.id == found.id),
        pinned: found.pin.is_some(),
        private: found.profile_id.is_incognito(),
    })
}

pub fn focused_window(state: &BrowserState, private_windows: bool) -> Option<WindowId> {
    state
        .focus_order
        .iter()
        .chain(state.window_order.iter())
        .find(|window| window_visible(state, window, private_windows))
        .cloned()
}

pub fn active_tab(state: &BrowserState, private_windows: bool) -> Option<TabInfo> {
    let window = focused_window(state, private_windows)?;
    let active = state.active_tab(window.as_str())?;
    tab_info(state, &active.id)
}

pub fn visible_tabs(state: &BrowserState, private_windows: bool) -> HashMap<String, TabInfo> {
    state
        .tabs
        .values()
        .filter(|tab| window_visible(state, &tab.window_id, private_windows))
        .filter_map(|tab| tab_info(state, &tab.id))
        .map(|info| (info.id.clone(), info))
        .collect()
}

#[derive(Clone, Debug, PartialEq)]
pub enum TabEvent {
    Active(Option<TabInfo>),
    Opened(TabInfo),
    Updated(TabInfo),
    Closed(String),
}

impl TabEvent {
    pub fn name(&self) -> &'static str {
        match self {
            TabEvent::Active(_) => "activeChanged",
            TabEvent::Opened(_) => "opened",
            TabEvent::Updated(_) => "updated",
            TabEvent::Closed(_) => "closed",
        }
    }

    pub fn payload(&self) -> Value {
        match self {
            TabEvent::Active(tab) => tab.as_ref().map_or(Value::Null, TabInfo::to_json),
            TabEvent::Opened(tab) | TabEvent::Updated(tab) => tab.to_json(),
            TabEvent::Closed(id) => json!({ "id": id }),
        }
    }
}

#[derive(Default)]
pub struct TabWatch {
    seen: HashMap<String, TabInfo>,
    active: Option<TabInfo>,
    last: Option<Arc<BrowserState>>,
}

impl TabWatch {
    pub fn prime(&mut self, state: &Arc<BrowserState>, private_windows: bool) {
        self.seen = visible_tabs(state, private_windows);
        self.active = active_tab(state, private_windows);
        self.last = Some(Arc::clone(state));
    }

    pub fn changes(&mut self, state: &Arc<BrowserState>, private_windows: bool) -> Vec<TabEvent> {
        if let Some(last) = self.last.as_ref()
            && Arc::ptr_eq(&last.tabs, &state.tabs)
            && Arc::ptr_eq(&last.windows, &state.windows)
            && Arc::ptr_eq(&last.focus_order, &state.focus_order)
            && Arc::ptr_eq(&last.profiles, &state.profiles)
        {
            return Vec::new();
        }
        let previous = self.last.replace(Arc::clone(state));
        let mut events = Vec::new();
        let mut next: HashMap<String, TabInfo> = HashMap::with_capacity(self.seen.len());
        for tab in state.tabs.values() {
            if !window_visible(state, &tab.window_id, private_windows) {
                continue;
            }
            let id = tab.id.to_string();
            let unchanged = previous.as_ref().is_some_and(|previous| {
                previous
                    .tabs
                    .get(&tab.id)
                    .is_some_and(|old| Arc::ptr_eq(old, tab))
                    && Arc::ptr_eq(&previous.windows, &state.windows)
                    && Arc::ptr_eq(&previous.profiles, &state.profiles)
            });
            let info = match (unchanged, self.seen.get(&id)) {
                (true, Some(known)) => known.clone(),
                _ => match tab_info(state, &tab.id) {
                    Some(info) => info,
                    None => continue,
                },
            };
            match self.seen.get(&id) {
                None => events.push(TabEvent::Opened(info.clone())),
                Some(known) if *known != info => events.push(TabEvent::Updated(info.clone())),
                Some(_) => {}
            }
            next.insert(id, info);
        }
        for id in self.seen.keys() {
            if !next.contains_key(id) {
                events.push(TabEvent::Closed(id.clone()));
            }
        }
        self.seen = next;
        let active = active_tab(state, private_windows);
        if active != self.active {
            events.push(TabEvent::Active(active.clone()));
            self.active = active;
        }
        events
    }
}

fn watch_tabs(ctx: &Arc<PluginCtx>) {
    let private_windows = ctx.effective.private_windows;
    let watch = Arc::new(Mutex::new(TabWatch::default()));
    if let Some(state) = ctx.env.state() {
        watch.lock().prime(&state, private_windows);
    }
    let weak: Weak<PluginCtx> = Arc::downgrade(ctx);
    let guard = ctx.env.watch(Box::new(move |state| {
        let Some(ctx) = weak.upgrade() else {
            return;
        };
        if !ctx.alive() {
            return;
        }
        let events = watch.lock().changes(&state, private_windows);
        if events.is_empty() {
            return;
        }
        ardia_telemetry::plugins_v3::note_many(
            ardia_telemetry::plugins_v3::Event::TabEventsSent,
            events.len() as u64,
        );
        for event in events {
            ctx.emit(TABS, event.name(), &event.payload());
        }
    }));
    if let Some(guard) = guard {
        ctx.teardown.on_close(Box::new(move || drop(guard)));
    }
}

pub fn disallowed_url(url: &str) -> bool {
    let trimmed = url.trim_start();
    if is_app_page(trimmed) {
        return true;
    }
    let Some((scheme, _)) = trimmed.split_once(':') else {
        return false;
    };
    let valid_scheme = scheme
        .bytes()
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic())
        && scheme
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'));
    if !valid_scheme {
        return false;
    }
    matches!(
        scheme.to_ascii_lowercase().as_str(),
        "file"
            | "view-source"
            | "chrome"
            | "chrome-untrusted"
            | "chrome-search"
            | "chrome-native"
            | "chrome-extension"
            | "devtools"
            | "javascript"
            | "filesystem"
            | "blob"
            | "data"
    )
}

fn looks_like_local_path(input: &str) -> bool {
    let bytes = input.as_bytes();
    let drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/');
    drive || matches!(bytes.first(), Some(b'/' | b'\\' | b'~'))
}

fn is_app_page(url: &str) -> bool {
    url.split_once(':').is_some_and(|(scheme, _)| {
        scheme.eq_ignore_ascii_case(ardia_state::omnibox::url::APP_SCHEME)
    }) && !ardia_state::tabs::is_new_tab_address(url)
}

pub fn plugin_openable_url(url: &str) -> Result<String, String> {
    if url.is_empty() || url.len() > MAX_URL_BYTES || url.chars().any(char::is_control) {
        return Err(format!("url must be 1 to {MAX_URL_BYTES} bytes"));
    }
    let input = url.trim();
    if input.is_empty() || looks_like_local_path(input) {
        return Err("plugins can't open local or privileged URLs".into());
    }
    let Some(resolved) = ardia_state::omnibox::url::fixup_url(input) else {
        return Err("plugins can only open http, https, about:blank or new-tab URLs".into());
    };
    if resolved.eq_ignore_ascii_case("about:blank") {
        return Ok("about:blank".into());
    }
    if ardia_state::tabs::is_new_tab_address(&resolved) {
        return Ok(resolved);
    }
    match crate::control_decide::url_parts(&resolved) {
        Some(parts) if parts.scheme == "http" || parts.scheme == "https" => Ok(resolved),
        _ => Err("plugins can't open local or privileged URLs".into()),
    }
}

pub fn plugin_may_open(url: &str) -> bool {
    plugin_openable_url(url).is_ok()
}

fn is_file_url(url: &str) -> bool {
    url.trim_start()
        .get(..5)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("file:"))
}

fn target_tab_is_local_file(state: &BrowserState, params: &Value, private_windows: bool) -> bool {
    let explicit = params
        .get("tab")
        .or_else(|| params.get("tabId"))
        .and_then(Value::as_str);
    match explicit {
        Some(raw) => state
            .tab(raw)
            .is_some_and(|tab| is_file_url(&tab.url) || disallowed_url(&tab.url)),
        None => active_tab(state, private_windows)
            .is_some_and(|tab| is_file_url(&tab.url) || disallowed_url(&tab.url)),
    }
}

fn checked_url(args: &[Value]) -> Result<String, String> {
    let url = text_arg(args, 0, "url")?;
    plugin_openable_url(&url)
}

fn visible_tab(ctx: &PluginCtx, raw: &str) -> Result<TabId, String> {
    let state = ctx.env.state().ok_or(STOPPED)?;
    let tab = TabId::new(raw);
    let found = state
        .tab(tab.as_str())
        .ok_or_else(|| format!("there's no tab {raw}"))?;
    if !window_visible(&state, &found.window_id, ctx.effective.private_windows) {
        return Err(format!("there's no tab {raw}"));
    }
    Ok(tab)
}

pub fn tabs_module(ctx: &Arc<PluginCtx>) -> HostModule {
    if ctx.manifest.capabilities.tabs {
        watch_tabs(ctx);
    }
    let active_ctx = Arc::clone(ctx);
    let list_ctx = Arc::clone(ctx);
    let open_ctx = Arc::clone(ctx);
    let activate_ctx = Arc::clone(ctx);
    let close_ctx = Arc::clone(ctx);
    let navigate_ctx = Arc::clone(ctx);
    HostModule::new(TABS)
        .doc("The active tab and live tab events, as they happen.")
        .sync_fn(
            "active",
            Signature::new().returns(format!("{TAB_INFO} | null")),
            move |_| {
                let state = active_ctx.env.state().ok_or(STOPPED)?;
                Ok(active_tab(&state, active_ctx.effective.private_windows)
                    .map_or(Value::Null, |tab| tab.to_json()))
            },
        )
        .sync_fn(
            "list",
            Signature::new().returns(format!("{TAB_INFO}[]")),
            move |_| {
                let state = list_ctx.env.state().ok_or(STOPPED)?;
                let mut tabs: Vec<TabInfo> =
                    visible_tabs(&state, list_ctx.effective.private_windows)
                        .into_values()
                        .collect();
                tabs.sort_by(|a, b| (&a.window, &a.id).cmp(&(&b.window, &b.id)));
                Ok(Value::Array(tabs.iter().map(TabInfo::to_json).collect()))
            },
        )
        .async_fn(
            "open",
            Signature::new()
                .param("url", "string")
                .param("options", "{ background?: boolean; windowId?: string }")
                .returns("string | null"),
            move |args, responder| {
                open_ctx.io(responder, move |ctx| {
                    let url = checked_url(&args)?;
                    let options = options_arg(&args, 1);
                    let state = ctx.env.state().ok_or(STOPPED)?;
                    let window = match options.get("windowId").and_then(Value::as_str) {
                        Some(raw) => {
                            let window = WindowId::new(raw);
                            if !window_visible(&state, &window, ctx.effective.private_windows) {
                                return Err(format!("there's no window {raw}"));
                            }
                            window
                        }
                        None => focused_window(&state, ctx.effective.private_windows)
                            .ok_or("there's no browser window open")?,
                    };
                    let tab = ctx.env.dispatch(Action::NewTab {
                        window,
                        tab: NewTab {
                            url: Some(url),
                            background: options
                                .get("background")
                                .and_then(Value::as_bool)
                                .unwrap_or(false),
                            ..NewTab::default()
                        },
                    })?;
                    Ok(tab.map_or(Value::Null, |tab| Value::String(tab.to_string())))
                });
            },
        )
        .async_fn(
            "activate",
            Signature::new().param("tabId", "string").returns("void"),
            move |args, responder| {
                activate_ctx.io(responder, move |ctx| {
                    let tab = visible_tab(ctx, &text_arg(&args, 0, "tabId")?)?;
                    ctx.env.dispatch(Action::ActivateTab { tab })?;
                    Ok(Value::Null)
                });
            },
        )
        .async_fn(
            "close",
            Signature::new().param("tabId", "string").returns("void"),
            move |args, responder| {
                close_ctx.io(responder, move |ctx| {
                    let tab = visible_tab(ctx, &text_arg(&args, 0, "tabId")?)?;
                    ctx.env.dispatch(Action::CloseTabs {
                        tabs: vec![tab],
                        last_closes_window: false,
                    })?;
                    Ok(Value::Null)
                });
            },
        )
        .async_fn(
            "navigate",
            Signature::new()
                .param("tabId", "string")
                .param("url", "string")
                .returns("void"),
            move |args, responder| {
                navigate_ctx.io(responder, move |ctx| {
                    let tab = visible_tab(ctx, &text_arg(&args, 0, "tabId")?)?;
                    let input = checked_url(args.get(1..).unwrap_or(&[]))?;
                    ctx.env.dispatch(Action::Navigate { tab, input })?;
                    Ok(Value::Null)
                });
            },
        )
        .event("activeChanged", format!("{TAB_INFO} | null"))
        .event("opened", TAB_INFO)
        .event("updated", TAB_INFO)
        .event("closed", "{ id: string }")
}

pub(crate) fn prepare_browser_call(
    method: &str,
    mut params: Value,
    state: Option<&BrowserState>,
    cdp: bool,
    private_windows: bool,
) -> Result<Value, String> {
    if let Some(refusal) = call_refusal(method, cdp) {
        return Err(refusal);
    }
    if matches!(method, "windows.get" | "windows.focus") {
        let state = state.ok_or(STOPPED)?;
        let raw = params
            .get("window")
            .or_else(|| params.get("windowId"))
            .and_then(Value::as_str);
        match raw {
            Some(raw) => {
                let window = WindowId::new(raw);
                if !window_visible(state, &window, private_windows) {
                    return Err(format!("there's no window {raw}"));
                }
            }
            None => {
                if focused_window(state, private_windows).is_none() {
                    return Err("there's no browser window open".into());
                }
            }
        }
    }
    if !private_windows
        && method.starts_with("tabs.")
        && let Some(state) = state
    {
        if let Some(raw) = params
            .get("window")
            .or_else(|| params.get("windowId"))
            .and_then(Value::as_str)
            && !window_visible(state, &WindowId::new(raw), false)
        {
            return Err(format!("there's no window {raw}"));
        }
        if let Some(raw) = params
            .get("tab")
            .or_else(|| params.get("tabId"))
            .and_then(Value::as_str)
            && state
                .tab(raw)
                .is_some_and(|tab| !window_visible(state, &tab.window_id, false))
        {
            return Err(format!("there's no tab {raw}"));
        }
    }
    if method == "tabs.navigate"
        && let Some(raw) = params.get("url").and_then(Value::as_str)
    {
        let resolved = plugin_openable_url(raw)?;
        if let Some(map) = params.as_object_mut() {
            map.insert("url".into(), Value::String(resolved));
        }
    }
    if PAGE_METHODS.contains(&method)
        && state.is_some_and(|state| target_tab_is_local_file(state, &params, private_windows))
    {
        return Err("plugins can't read local or privileged tabs".into());
    }
    Ok(params)
}

pub fn browser_module(ctx: &Arc<PluginCtx>) -> HostModule {
    let call_ctx = Arc::clone(ctx);
    let windows_ctx = Arc::clone(ctx);
    HostModule::new(BROWSER)
        .doc("Browser windows and Ardia's control methods for tabs, Spaces, bookmarks and history.")
        .async_fn(
            "call",
            Signature::new()
                .param("method", "string")
                .param("params", "Record<string, unknown>")
                .returns("unknown"),
            move |args, responder| {
                if !call_ctx.alive() {
                    return responder.reject(STOPPED);
                }
                let method = match text_arg(&args, 0, "method") {
                    Ok(method) => method,
                    Err(problem) => return responder.reject(problem),
                };
                let state = call_ctx.env.state();
                let params = match prepare_browser_call(
                    &method,
                    args.get(1).cloned().unwrap_or(json!({})),
                    state.as_deref(),
                    call_ctx.manifest.capabilities.cdp,
                    call_ctx.effective.private_windows,
                ) {
                    Ok(params) => params,
                    Err(problem) => return responder.reject(problem),
                };
                call_ctx.env.control(
                    &method,
                    params,
                    Box::new(move |outcome| match outcome {
                        Ok(value) => responder.resolve(value),
                        Err(problem) => responder.reject(problem),
                    }),
                );
            },
        )
        .sync_fn(
            "windows",
            Signature::new().returns(
                "{ id: string; profile: string; tabs: number; focused: boolean; private: boolean }[]",
            ),
            move |_| {
                let state = windows_ctx.env.state().ok_or(STOPPED)?;
                let private_windows = windows_ctx.effective.private_windows;
                let focused = focused_window(&state, private_windows);
                Ok(Value::Array(
                    state
                        .window_order
                        .iter()
                        .filter(|window| window_visible(&state, window, private_windows))
                        .filter_map(|window| state.window(window.as_str()))
                        .map(|window| {
                            json!({
                                "id": window.id.to_string(),
                                "profile": window.profile_id.to_string(),
                                "tabs": window.tab_ids.len(),
                                "focused": focused.as_ref() == Some(&window.id),
                                "private": window.profile_id.is_incognito(),
                            })
                        })
                        .collect(),
                ))
            },
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_contents_need_the_disclosed_cdp_capability() {
        assert_eq!(call_refusal("tabs.list", false), None);
        for method in PAGE_METHODS {
            assert!(CONTROL_METHODS.contains(method));
            assert!(call_refusal(method, false).is_some_and(|why| why.contains("cdp")));
            assert_eq!(call_refusal(method, true), None);
        }
        assert!(call_refusal("eval_command", true).is_some_and(|why| why.contains("isn't open")));
    }

    #[test]
    fn checked_url_refuses_local_and_privileged_schemes() {
        for blocked in [
            "file:///etc/passwd",
            "  FILE:///Users/me/.ssh/id_ed25519",
            "chrome://settings",
            "chrome-untrusted://media-app",
            "chrome-search://local-ntp",
            "devtools://devtools/bundled/inspector.html",
            "view-source:file:///etc/passwd",
            "javascript:alert(1)",
            "data:text/html,hi",
        ] {
            assert!(disallowed_url(blocked), "{blocked} must be refused");
            assert!(checked_url(&[json!(blocked)]).is_err(), "{blocked}");
        }
        for fixed_up in [
            "/etc/passwd",
            "  /Users/me/.ssh/id_ed25519",
            "~/secret",
            "~",
            "C:\\Users\\me\\secret.txt",
            "c:/Windows/win.ini",
            "\\\\server\\share\\secret.txt",
            "about:settings",
            "ardia://settings",
            "ardia://history",
            "view-source:ardia://settings",
            "custom-app://do/thing",
            "mailto:me@example.com",
            "search words",
        ] {
            assert!(
                !plugin_may_open(fixed_up),
                "{fixed_up} resolves to a local, privileged or non-web destination"
            );
            assert!(checked_url(&[json!(fixed_up)]).is_err(), "{fixed_up}");
        }
        for (allowed, expected) in [
            ("https://example.com/path", "https://example.com/path"),
            ("http://localhost:3000", "http://localhost:3000"),
            ("about:blank", "about:blank"),
            ("ABOUT:BLANK", "about:blank"),
            ("ardia://newtab", "ardia://newtab"),
            ("example.com", "https://example.com"),
            ("example.com/path?q=1", "https://example.com/path?q=1"),
        ] {
            assert!(plugin_may_open(allowed), "{allowed} should be allowed");
            assert!(!disallowed_url(allowed), "{allowed} should be allowed");
            assert_eq!(
                checked_url(&[json!(allowed)]).as_deref(),
                Ok(expected),
                "{allowed}"
            );
        }
    }
}
