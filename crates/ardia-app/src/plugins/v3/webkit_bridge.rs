use std::sync::Arc;

use serde_json::{Value, json};

use super::bridge::{MAX_MESSAGE_BYTES, MAX_TOPIC_BYTES};
use super::scripts::{Rule, WEBKIT_STYLE_MARK, WebKitScript};

pub const HANDLER_NAME: &str = "ardiaPluginBridge";
pub const DELIVER: &str = "__ardiaPluginBridgeDeliver";
pub const MAX_PENDING: usize = 256;
pub const MAX_FRAMES: usize = 256;
pub const STOPPED: &str = "the plugin stopped before it answered";

pub type Inbound = Arc<dyn Fn(Value) + Send + Sync>;

#[derive(Clone, Default)]
pub struct WebKitPlan {
    pub scripts: Vec<WebKitScript>,
    pub allow_private: bool,
    pub inbound: Option<Inbound>,
    pub generation: u64,
    pub bridge_frames: Vec<Rule>,
}

impl WebKitPlan {
    pub fn cleared(generation: u64) -> WebKitPlan {
        WebKitPlan {
            generation,
            ..WebKitPlan::default()
        }
    }

    pub fn is_cleared(&self) -> bool {
        self.scripts.is_empty() && self.inbound.is_none()
    }
}

#[derive(Default)]
pub struct Fence {
    latest: std::collections::BTreeMap<String, (u64, bool)>,
}

impl Fence {
    pub fn admit(&mut self, owner: &str, generation: u64, clear: bool) -> bool {
        let admitted = match self.latest.get(owner) {
            None => true,
            Some(&(seen, _)) if generation > seen => true,
            Some(&(seen, cleared)) if generation == seen => clear || !cleared,
            Some(_) => false,
        };
        if admitted {
            self.latest.insert(owner.to_owned(), (generation, clear));
        }
        admitted
    }
}

pub fn admits(private: bool, allow_private: bool) -> bool {
    !private || allow_private
}

pub fn world_name(owner: &str) -> String {
    format!("ardia-{owner}")
}

pub fn owner_of_world(world: &str) -> Option<&str> {
    world
        .strip_prefix("ardia-")
        .filter(|owner| owner.starts_with("plugin:"))
}

fn literal(value: &Value) -> String {
    serde_json::to_string(value)
        .unwrap_or_else(|_| "null".into())
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

pub fn shim_js(plugin_id: &str) -> String {
    let plugin = literal(&Value::String(plugin_id.to_owned()));
    let handler = literal(&Value::String(HANDLER_NAME.to_owned()));
    let deliver = literal(&Value::String(DELIVER.to_owned()));
    format!(
        r#"(() => {{
  if (globalThis.ardiaPluginBridge) return;
  const handlers = globalThis.webkit && globalThis.webkit.messageHandlers;
  const port = handlers && handlers[{handler}];
  if (!port) return;
  const listeners = new Map();
  const deliver = (topic, payload) => {{
    for (const key of [topic, "*"]) {{
      for (const listener of listeners.get(key) || []) {{
        try {{ listener(payload, {{ topic, source: "plugin" }}); }} catch (error) {{ console.error(error); }}
      }}
    }}
  }};
  const on = (topic, listener) => {{
    const key = String(topic);
    if (typeof listener !== "function") throw new TypeError("handler must be a function");
    listeners.set(key, [...(listeners.get(key) || []), listener]);
    return () => listeners.set(key, (listeners.get(key) || []).filter((known) => known !== listener));
  }};
  const post = (type, topic, payload) => port.postMessage(JSON.stringify({{ type, topic: String(topic), payload: payload === undefined ? null : payload }}));
  const api = Object.freeze({{
    pluginId: {plugin},
    send: (topic, payload) => {{ post("send", topic, payload).catch(() => {{}}); }},
    request: (topic, payload) => post("request", topic, payload).then((text) => JSON.parse(text)),
    on,
  }});
  Object.defineProperty(globalThis, {deliver}, {{ value: (frame) => {{
    if (frame && frame.type === "message") deliver(String(frame.topic), frame.payload);
  }} }});
  globalThis.ardiaPluginBridge = api;
  globalThis.__ardiaPlugin = api;
}})();
"#
    )
}

pub fn shim_script(plugin_id: &str) -> WebKitScript {
    WebKitScript {
        source: shim_js(plugin_id),
        at_start: true,
        main_world: false,
        all_frames: true,
        style: false,
    }
}

pub fn style_sync_js(owner: &str, scripts: &[WebKitScript]) -> String {
    let owner = literal(&Value::String(owner.to_owned()));
    let mark = literal(&Value::String(WEBKIT_STYLE_MARK.to_owned()));
    let mut out = format!(
        "(() => {{\n  const mark = {mark};\n  for (const old of document.querySelectorAll(\"style[\" + mark + \"]\")) {{\n    if (old.getAttribute(mark) === {owner}) old.remove();\n  }}\n}})();\n"
    );
    for script in scripts.iter().filter(|script| script.style) {
        out.push_str(&script.source);
    }
    out
}

pub fn subframe_styles(scripts: &[WebKitScript]) -> Vec<WebKitScript> {
    scripts
        .iter()
        .filter(|script| script.style && script.all_frames)
        .cloned()
        .collect()
}

pub fn deliver_js(frame: &Value) -> String {
    let deliver = literal(&Value::String(DELIVER.to_owned()));
    format!(
        "(() => {{ const deliver = globalThis[{deliver}]; if (typeof deliver === \"function\") deliver({}); }})();",
        literal(frame)
    )
}

#[derive(Clone, Debug, PartialEq)]
pub struct PageFrame {
    pub request: bool,
    pub topic: String,
    pub payload: Value,
}

impl PageFrame {
    pub fn to_bridge(&self, id: Option<u64>) -> Value {
        let mut frame = json!({
            "type": if self.request { "request" } else { "send" },
            "topic": self.topic,
            "payload": self.payload,
            "source": "content",
        });
        if let Some(id) = id {
            frame["id"] = json!(id);
        }
        frame
    }
}

pub fn page_frame(text: &str) -> Result<PageFrame, String> {
    if text.len() > MAX_MESSAGE_BYTES {
        return Err(format!(
            "a bridge message holds at most {} KB",
            MAX_MESSAGE_BYTES / 1024
        ));
    }
    let frame: Value =
        serde_json::from_str(text).map_err(|_| "a bridge message must be JSON".to_owned())?;
    let request = match frame.get("type").and_then(Value::as_str) {
        Some("send") => false,
        Some("request") => true,
        _ => return Err("a bridge message is a send or a request".into()),
    };
    let topic = frame
        .get("topic")
        .and_then(Value::as_str)
        .filter(|topic| {
            !topic.is_empty()
                && topic.len() <= MAX_TOPIC_BYTES
                && !topic.chars().any(char::is_control)
        })
        .ok_or_else(|| format!("topic must be 1 to {MAX_TOPIC_BYTES} bytes"))?;
    Ok(PageFrame {
        request,
        topic: topic.to_owned(),
        payload: frame.get("payload").cloned().unwrap_or(Value::Null),
    })
}

pub enum Answer {
    Ok(String),
    Err(String),
}

pub fn response_of(frame: &Value) -> Option<(u64, Answer)> {
    if frame.get("type").and_then(Value::as_str) != Some("response") {
        return None;
    }
    let id = frame.get("id").and_then(Value::as_u64)?;
    let answer = if frame.get("ok").and_then(Value::as_bool) == Some(true) {
        Answer::Ok(literal(frame.get("payload").unwrap_or(&Value::Null)))
    } else {
        Answer::Err(
            frame
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("the plugin refused the request")
                .to_owned(),
        )
    };
    Some((id, answer))
}

pub fn tracks_frames(scripts: &[WebKitScript]) -> bool {
    let tracker = super::style_shim::frame_register_js();
    scripts
        .iter()
        .any(|script| !script.style && script.source == tracker)
}

pub fn message_targets<W: Clone + PartialEq, F: Clone>(
    views: &[(W, bool)],
    frames: &[(W, F)],
) -> Vec<(W, Option<F>)> {
    let admitted = |web: &W| views.iter().any(|(known, ok)| *ok && known == web);
    views
        .iter()
        .filter(|(_, ok)| *ok)
        .map(|(web, _)| (web.clone(), None))
        .chain(
            frames
                .iter()
                .filter(|(web, _)| admitted(web))
                .map(|(web, frame)| (web.clone(), Some(frame.clone()))),
        )
        .collect()
}

pub fn frame_matches(rules: &[Rule], href: &str) -> bool {
    rules
        .iter()
        .any(|rule| super::url_match::matches_url(&rule.matches, &rule.exclude_matches, href))
}

struct Frames<T> {
    styled: Vec<T>,
    bridged: Vec<T>,
}

impl<T> Default for Frames<T> {
    fn default() -> Self {
        Frames {
            styled: Vec::new(),
            bridged: Vec::new(),
        }
    }
}

fn add_capped<T>(frames: &mut Vec<T>, frame: T, alive: &impl Fn(&T) -> bool) {
    frames.retain(|known| alive(known));
    if frames.len() >= MAX_FRAMES {
        frames.remove(0);
    }
    frames.push(frame);
}

pub struct FrameBook<T> {
    owners: std::collections::BTreeMap<String, Frames<T>>,
}

impl<T> Default for FrameBook<T> {
    fn default() -> Self {
        FrameBook {
            owners: std::collections::BTreeMap::new(),
        }
    }
}

impl<T: Clone> FrameBook<T> {
    pub fn register(
        &mut self,
        owner: &str,
        frame: T,
        signal: &str,
        bridge_rules: Option<&[Rule]>,
        href: &str,
        alive: impl Fn(&T) -> bool,
    ) {
        if signal == super::style_shim::FRAME_SIGNAL {
            return self.note(owner, frame, false, alive);
        }
        let bridged = signal == super::style_shim::BRIDGE_SIGNAL
            && bridge_rules.is_some_and(|rules| frame_matches(rules, href));
        if bridged {
            let frames = self.owners.entry(owner.to_owned()).or_default();
            add_capped(&mut frames.bridged, frame, &alive);
        }
    }

    pub fn note(&mut self, owner: &str, frame: T, bridged: bool, alive: impl Fn(&T) -> bool) {
        let frames = self.owners.entry(owner.to_owned()).or_default();
        if bridged {
            add_capped(&mut frames.bridged, frame.clone(), &alive);
        }
        add_capped(&mut frames.styled, frame, &alive);
    }

    pub fn live(&mut self, owner: &str, alive: impl Fn(&T) -> bool) -> Vec<T> {
        let Some(frames) = self.owners.get_mut(owner) else {
            return Vec::new();
        };
        frames.styled.retain(|known| alive(known));
        frames.styled.clone()
    }

    pub fn bridged(&mut self, owner: &str, alive: impl Fn(&T) -> bool) -> Vec<T> {
        let Some(frames) = self.owners.get_mut(owner) else {
            return Vec::new();
        };
        frames.bridged.retain(|known| alive(known));
        frames.bridged.clone()
    }

    pub fn keep(&mut self, owner: &str, tracking: bool) {
        if !tracking {
            self.owners.remove(owner);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::v3::scripts::{ScriptSet, parse_script, parse_style};

    #[test]
    fn private_views_get_only_plugins_allowed_in_private_windows() {
        assert!(admits(false, false));
        assert!(admits(false, true));
        assert!(admits(true, true));
        assert!(!admits(true, false));
        assert_eq!(owner_of_world(&world_name("plugin:x")), Some("plugin:x"));
        assert_eq!(owner_of_world("ardia"), None);
        assert_eq!(owner_of_world("ardia-other"), None);
    }

    #[test]
    fn live_style_sync_replaces_only_its_owners_styles() {
        let declared = vec!["https://example.com/*".to_owned()];
        let mut set = ScriptSet::default();
        set.put_style(
            parse_style(
                &json!({ "id": "look", "matches": ["https://example.com/*"], "css": "body{color:red}</style>" }),
                Some(declared.as_slice()),
                "look".into(),
            )
            .unwrap(),
        )
        .unwrap();
        set.put_script(
            parse_script(
                &json!({ "matches": ["https://example.com/*"], "code": "window.done = 1" }),
                Some(declared.as_slice()),
                "run".into(),
            )
            .unwrap(),
        )
        .unwrap();
        let owner = "plugin:p\"x";
        let scripts = set.webkit(owner, None);
        let sync = style_sync_js(owner, &scripts);
        assert!(sync.contains("old.getAttribute(mark) === \"plugin:p\\\"x\""));
        assert!(sync.contains("body{color:red}"));
        assert!(!sync.contains("window.done"), "only styles are re-applied");
        let cleared = style_sync_js(owner, &[]);
        assert!(cleared.contains("old.remove()"));
        assert!(!cleared.contains("createElement"));
        let style = scripts.iter().find(|script| script.style).unwrap();
        assert!(style.source.contains(&literal(&json!(owner))));
    }

    #[test]
    fn the_webkit_bridge_reaches_only_isolated_scripts_and_validates_frames() {
        let declared = vec!["https://example.com/*".to_owned()];
        let mut set = ScriptSet::default();
        set.put_script(
            parse_script(
                &json!({ "matches": ["https://example.com/*"], "code": "1", "world": "MAIN" }),
                Some(declared.as_slice()),
                "main".into(),
            )
            .unwrap(),
        )
        .unwrap();
        assert!(
            set.webkit("plugin:p", Some("p"))
                .iter()
                .all(|script| !script.source.contains(HANDLER_NAME)),
            "main-world scripts never get the handler"
        );
        set.put_script(
            parse_script(
                &json!({ "matches": ["https://example.com/*"], "code": "2" }),
                Some(declared.as_slice()),
                "isolated".into(),
            )
            .unwrap(),
        )
        .unwrap();
        let scripts = set.webkit("plugin:p", Some("p"));
        assert!(scripts[0].source.contains(HANDLER_NAME));
        assert!(!scripts[0].main_world && scripts[0].at_start && scripts[0].all_frames);
        assert_eq!(set.webkit("plugin:p", None).len(), scripts.len() - 1);
        let frame =
            page_frame(r#"{"type":"request","topic":"page-seen","payload":{"a":1}}"#).unwrap();
        assert!(frame.request);
        let sent = frame.to_bridge(Some(9));
        assert_eq!(sent["source"], "content");
        assert_eq!(sent["id"], 9);
        for bad in [
            "nope",
            r#"{"type":"auth","topic":"x"}"#,
            r#"{"type":"send","topic":""}"#,
            r#"{"type":"send","topic":"a\u0001"}"#,
            r#"{"type":"send"}"#,
        ] {
            assert!(page_frame(bad).is_err(), "{bad}");
        }
        assert!(page_frame(&format!("\"{}\"", "a".repeat(MAX_MESSAGE_BYTES))).is_err());
        let (id, answer) = response_of(
            &json!({ "type": "response", "id": 4, "ok": true, "payload": { "label": "x" } }),
        )
        .unwrap();
        assert_eq!(id, 4);
        assert!(matches!(answer, Answer::Ok(text) if text == r#"{"label":"x"}"#));
        assert!(response_of(&json!({ "type": "message", "id": 4 })).is_none());
        assert!(deliver_js(&json!({ "type": "message", "topic": "t" })).contains(DELIVER));
    }

    #[test]
    fn plugin_messages_reach_tracked_iframes_in_admitted_views_only() {
        let views = [("normal", true), ("private", false)];
        let frames = [
            ("normal", "ad-frame"),
            ("private", "secret-frame"),
            ("closed", "gone-frame"),
        ];
        assert_eq!(
            message_targets(&views, &frames),
            vec![("normal", None), ("normal", Some("ad-frame"))]
        );

        let declared = vec!["https://example.com/*".to_owned()];
        let mut set = ScriptSet::default();
        set.put_script(
            parse_script(
                &json!({ "matches": ["https://example.com/*"], "code": "1", "allFrames": true }),
                Some(declared.as_slice()),
                "frames".into(),
            )
            .unwrap(),
        )
        .unwrap();
        assert!(tracks_frames(&set.webkit("plugin:p", Some("p"))));
        assert!(!tracks_frames(&set.webkit("plugin:p", None)));
    }

    #[test]
    fn unmatched_iframes_never_push_a_bridged_frame_out_of_the_book() {
        let widget = vec!["https://widget.example.com/*".to_owned()];
        let top = vec!["https://*.example.org/*".to_owned()];
        let mut set = ScriptSet::default();
        set.put_script(
            parse_script(
                &json!({ "matches": widget, "code": "1", "allFrames": true }),
                Some(widget.as_slice()),
                "widget".into(),
            )
            .unwrap(),
        )
        .unwrap();
        set.put_script(
            parse_script(
                &json!({ "matches": top, "code": "2" }),
                Some(top.as_slice()),
                "top".into(),
            )
            .unwrap(),
        )
        .unwrap();
        let rules = set.bridge_frame_rules();
        assert_eq!(rules.len(), 1, "top-frame-only scripts get no iframes");
        let alive = |_: &String| true;
        let mut book: FrameBook<String> = FrameBook::default();
        let mut note = |frame: String, href: &str| {
            let bridged = frame_matches(&rules, href);
            book.note("plugin:p", frame, bridged, alive);
        };
        note("widget".into(), "https://widget.example.com/embed?x=1#top");
        for index in 0..MAX_FRAMES + 44 {
            note(
                format!("ad-{index}"),
                &format!("https://ads.example.net/slot/{index}"),
            );
        }
        note("sub".into(), "https://a.example.org/inner");
        let bridged = book.bridged("plugin:p", alive);
        assert_eq!(bridged, vec!["widget".to_owned()]);
        assert_eq!(book.live("plugin:p", alive).len(), MAX_FRAMES);
        let views = [("tab".to_owned(), true)];
        let frames: Vec<(String, String)> = bridged
            .into_iter()
            .map(|frame| ("tab".to_owned(), frame))
            .collect();
        assert_eq!(
            message_targets(&views, &frames),
            vec![
                ("tab".to_owned(), None),
                ("tab".to_owned(), Some("widget".to_owned()))
            ],
            "plugin messages still reach the matching iframe"
        );
    }
}
