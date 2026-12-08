use std::path::Path;

use serde_json::{Map, Value, json};

pub const SHIM_DIR: &str = "ardia_bridge";
pub const BACKGROUND_FILE: &str = "ardia_bridge/background.js";
pub const WORKER_FILE: &str = "ardia_bridge/worker.js";
pub const WORKER_BESIDE: &str = "ardia_bridge_worker.js";
pub const CONTENT_FILE: &str = "ardia_bridge/content.js";
pub const PORT_NAME: &str = "ardia-plugin-bridge";
pub const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BridgeConfig {
    pub port: u16,
    pub token: String,
    pub plugin_id: String,
}

fn literal(value: &Value) -> String {
    serde_json::to_string(value)
        .unwrap_or_else(|_| "null".into())
        .replace('<', "\\u003c")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

pub fn mark(plugin_id: &str, scope: &str) -> String {
    literal(&Value::String(format!(
        "__ardiaPluginBridge:{plugin_id}:{scope}"
    )))
}

const API: &str = r#"const handlers = new Map();
  const deliver = (topic, payload, source) => {
    for (const key of [topic, "*"]) {
      for (const handler of handlers.get(key) || []) {
        try { handler(payload, { topic, source }); } catch (error) { console.error(error); }
      }
    }
  };
  const on = (topic, handler) => {
    const key = String(topic);
    if (typeof handler !== "function") throw new TypeError("handler must be a function");
    const list = handlers.get(key) || [];
    list.push(handler);
    handlers.set(key, list);
    return () => handlers.set(key, (handlers.get(key) || []).filter((known) => known !== handler));
  };"#;

pub fn background_js(config: &BridgeConfig) -> String {
    let settings = literal(&json!({
        "port": config.port,
        "token": config.token,
        "pluginId": config.plugin_id,
        "portName": PORT_NAME,
    }));
    format!(
        r#"(() => {{
  if (globalThis.ardiaPluginBridge) return;
  const config = {settings};
  {API}
  const pending = new Map();
  const ports = new Set();
  let socket = null;
  let ready = false;
  let queue = [];
  let nextId = 1;
  let backoff = 250;
  const fail = (id, why) => {{
    const waiting = pending.get(id);
    if (!waiting) return;
    pending.delete(id);
    waiting.reject(new Error(why));
  }};
  const push = (frame) => {{
    const text = JSON.stringify(frame);
    if (ready && socket) {{
      socket.send(text);
      return true;
    }}
    if (queue.length >= 256) return false;
    queue.push({{ text, request: frame.type === "request" ? frame.id : null }});
    return true;
  }};
  const connect = () => {{
    socket = new WebSocket("ws://127.0.0.1:" + config.port + "/");
    socket.onopen = () => socket.send(JSON.stringify({{ type: "auth", token: config.token, pluginId: config.pluginId }}));
    socket.onmessage = (event) => {{
      let frame;
      try {{ frame = JSON.parse(event.data); }} catch (error) {{ return; }}
      if (!frame || typeof frame !== "object") return;
      if (frame.type === "ready") {{
        ready = true;
        backoff = 250;
        for (const item of queue.splice(0)) socket.send(item.text);
        return;
      }}
      if (frame.type === "response") {{
        const waiting = pending.get(frame.id);
        if (!waiting) return;
        pending.delete(frame.id);
        if (frame.ok) waiting.resolve(frame.payload);
        else waiting.reject(new Error(frame.error || "the plugin refused the request"));
        return;
      }}
      if (frame.type === "message") {{
        deliver(frame.topic, frame.payload, "plugin");
        for (const port of ports) {{
          try {{ port.postMessage({{ type: "message", topic: frame.topic, payload: frame.payload }}); }} catch (error) {{ ports.delete(port); }}
        }}
      }}
    }};
    socket.onclose = () => {{
      ready = false;
      socket = null;
      queue = queue.filter((item) => item.request === null);
      for (const id of [...pending.keys()]) fail(id, "the plugin bridge disconnected");
      setTimeout(connect, backoff);
      backoff = Math.min(backoff * 2, 10000);
    }};
  }};
  const request = (topic, payload, source) => {{
    const id = nextId++;
    return new Promise((resolve, reject) => {{
      pending.set(id, {{ resolve, reject }});
      const frame = {{ type: "request", id, topic: String(topic), payload: payload === undefined ? null : payload, source }};
      if (!push(frame)) fail(id, "the plugin bridge queue is full");
    }});
  }};
  const api = Object.freeze({{
    pluginId: config.pluginId,
    send: (topic, payload) => push({{ type: "send", topic: String(topic), payload: payload === undefined ? null : payload, source: "background" }}),
    request: (topic, payload) => request(topic, payload, "background"),
    on,
  }});
  chrome.runtime.onConnect.addListener((port) => {{
    if (port.name !== config.portName || (port.sender && port.sender.id !== chrome.runtime.id)) return;
    ports.add(port);
    port.onDisconnect.addListener(() => ports.delete(port));
    port.onMessage.addListener((message) => {{
      if (!message || typeof message !== "object") return;
      const source = "content";
      if (message.type === "send") {{
        push({{ type: "send", topic: String(message.topic), payload: message.payload === undefined ? null : message.payload, source }});
      }} else if (message.type === "request") {{
        request(message.topic, message.payload, source).then(
          (payload) => port.postMessage({{ type: "response", id: message.id, ok: true, payload }}),
          (error) => port.postMessage({{ type: "response", id: message.id, ok: false, error: String((error && error.message) || error) }}),
        );
      }}
    }});
  }});
  globalThis.ardiaPluginBridge = api;
  globalThis.__ardiaPlugin = api;
  connect();
}})();
"#
    )
}

pub fn content_js(plugin_id: &str, scope: &str) -> String {
    let mark = mark(plugin_id, scope);
    let plugin = literal(&Value::String(plugin_id.to_owned()));
    let port_name = literal(&Value::String(PORT_NAME.to_owned()));
    format!(
        r#"(() => {{
  const coreKey = Symbol.for({mark} + ":core");
  if (globalThis[coreKey]) return;
  {API}
  const pending = new Map();
  let nextId = 1;
  let port = null;
  let listening = false;
  const alive = () => {{
    try {{ return Boolean(chrome.runtime && chrome.runtime.id); }} catch (error) {{ return false; }}
  }};
  const open = () => {{
    port = chrome.runtime.connect({{ name: {port_name} }});
    port.onMessage.addListener((message) => {{
      if (!message || typeof message !== "object") return;
      if (message.type === "response") {{
        const waiting = pending.get(message.id);
        if (!waiting) return;
        pending.delete(message.id);
        if (message.ok) waiting.resolve(message.payload);
        else waiting.reject(new Error(message.error || "the plugin refused the request"));
      }} else if (message.type === "message") {{
        deliver(message.topic, message.payload, "plugin");
      }}
    }});
    port.onDisconnect.addListener(() => {{
      port = null;
      if (listening && alive()) setTimeout(() => {{ if (!port && alive()) open(); }}, 1000);
    }});
  }};
  const subscribe = (topic, handler) => {{
    const off = on(topic, handler);
    listening = true;
    if (!port) open();
    return off;
  }};
  const post = (message) => {{
    if (!port) open();
    try {{ port.postMessage(message); }} catch (error) {{ port = null; open(); port.postMessage(message); }}
  }};
  const api = Object.freeze({{
    pluginId: {plugin},
    send: (topic, payload) => post({{ type: "send", topic: String(topic), payload: payload === undefined ? null : payload, source: "content" }}),
    request: (topic, payload) => {{
      const id = nextId++;
      return new Promise((resolve, reject) => {{
        pending.set(id, {{ resolve, reject }});
        post({{ type: "request", id, topic: String(topic), payload: payload === undefined ? null : payload, source: "content" }});
      }});
    }},
    on: subscribe,
  }});
  Object.defineProperty(globalThis, coreKey, {{ value: api }});
  globalThis.ardiaPluginBridge = api;
  globalThis.__ardiaPlugin = api;
}})();
"#
    )
}

pub fn shim_files(plugin_id: &str, scope: &str) -> Vec<(String, String)> {
    vec![(CONTENT_FILE.to_owned(), content_js(plugin_id, scope))]
}

pub use super::bridge_resources::{exposes_shim, glob_matches};

pub fn worker_file(original: Option<&str>) -> String {
    match original.map(|path| path.rsplit_once('/')) {
        None => WORKER_FILE.to_owned(),
        Some(None) => WORKER_BESIDE.to_owned(),
        Some(Some((dir, _))) => format!("{dir}/{WORKER_BESIDE}"),
    }
}

pub fn worker_inside(path: &str) -> Result<String, String> {
    let inner = path
        .strip_prefix("./")
        .or_else(|| path.strip_prefix('/'))
        .unwrap_or(path);
    if !inner.contains(['?', '#']) && super::contributions::valid_relative(inner) {
        Ok(inner.to_owned())
    } else {
        Err(format!(
            "background.service_worker {path:?} isn't a path inside the extension"
        ))
    }
}

fn prepend(entry: &mut Map<String, Value>, file: &str) {
    let mut js = vec![Value::String(file.to_owned())];
    js.extend(
        entry
            .get("js")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
    );
    entry.insert("js".into(), Value::Array(js));
}

pub fn patch_manifest(
    manifest: &mut Map<String, Value>,
    plugin_id: &str,
    scope: &str,
) -> Result<Vec<(String, String)>, String> {
    if manifest.get("manifest_version").and_then(Value::as_i64) != Some(3) {
        return Err("only Manifest V3 extensions can use the plugin bridge".into());
    }
    if exposes_shim(manifest) {
        return Err(format!(
            "manifest must not expose or reference {SHIM_DIR}/, which holds the bridge secret"
        ));
    }
    let background = manifest
        .get("background")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let module = background.get("type").and_then(Value::as_str) == Some("module");
    let original = match background.get("service_worker") {
        None => None,
        Some(Value::String(path)) => Some(worker_inside(path)?),
        Some(_) => return Err("background.service_worker must be a path".into()),
    };
    let wrapper = worker_file(original.as_deref());
    let imports: Vec<String> = std::iter::once(format!("/{BACKGROUND_FILE}"))
        .chain(original.map(|path| format!("/{path}")))
        .collect();
    let worker = if module {
        imports
            .iter()
            .map(|path| format!("import {};\n", literal(&Value::String(path.clone()))))
            .collect::<String>()
    } else {
        let listed: Vec<String> = imports
            .iter()
            .map(|path| literal(&Value::String(path.clone())))
            .collect();
        format!("importScripts({});\n", listed.join(", "))
    };
    let mut next_background = background;
    next_background.insert("service_worker".into(), Value::String(wrapper.clone()));
    manifest.insert("background".into(), Value::Object(next_background));
    if let Some(Value::Array(entries)) = manifest.get_mut("content_scripts") {
        for entry in entries.iter_mut().filter_map(Value::as_object_mut) {
            if entry.get("world").and_then(Value::as_str) != Some("MAIN") {
                prepend(entry, CONTENT_FILE);
            }
        }
    }
    let mut files = vec![(wrapper, worker)];
    files.extend(shim_files(plugin_id, scope));
    Ok(files)
}

pub fn inject(dir: &Path, config: &BridgeConfig, scope: &str) -> Result<(), String> {
    let path = dir.join("manifest.json");
    let text = crate::plugins::folders::read_regular_capped(&path, MAX_MANIFEST_BYTES)
        .map_err(|_| "the extension has no readable manifest.json".to_owned())?;
    let mut manifest: Map<String, Value> = serde_json::from_str(&text)
        .map_err(|error| format!("manifest.json isn't valid JSON ({error})"))?;
    let mut files = patch_manifest(&mut manifest, &config.plugin_id, scope)?;
    files.push((BACKGROUND_FILE.to_owned(), background_js(config)));
    let shim = dir.join(SHIM_DIR);
    std::fs::create_dir(&shim).map_err(|error| match error.kind() {
        std::io::ErrorKind::AlreadyExists => {
            format!("the extension already has its own {SHIM_DIR}")
        }
        _ => error.to_string(),
    })?;
    for (relative, body) in files {
        if !super::contributions::valid_relative(&relative) {
            return Err(format!("{relative:?} isn't a path inside the extension"));
        }
        let path = dir.join(&relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        write_new(&path, body.as_bytes()).map_err(|error| match error.kind() {
            std::io::ErrorKind::AlreadyExists => {
                format!("the extension already has its own {relative}")
            }
            _ => error.to_string(),
        })?;
    }
    let patched =
        serde_json::to_vec_pretty(&Value::Object(manifest)).map_err(|error| error.to_string())?;
    super::staging::write_atomic(&path, &patched).map_err(|error| error.to_string())
}

fn write_with(path: &Path, bytes: &[u8], fresh: bool) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true);
    if fresh {
        options.create_new(true);
    } else {
        options.create(true).truncate(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    use std::io::Write as _;
    options
        .open(path)
        .and_then(|mut file| file.write_all(bytes))
}

pub fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    write_with(path, bytes, false).map_err(|error| error.to_string())
}

pub fn write_new(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_with(path, bytes, true)
}
