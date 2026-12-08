use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tungstenite::Message;
use tungstenite::client::IntoClientRequest as _;

use super::bridge::{Bridge, MAX_CLIENTS, MAX_WAITING, READ_WAIT};
use super::bridge_shim;
use super::fake_engine::config;
use super::page_scripts_tests::run_node;

const UPGRADE: &str = "GET / HTTP/1.1\r\nHost: 127.0.0.1:4242\r\nOrigin: chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n";

fn dial(port: u16) -> tungstenite::WebSocket<TcpStream> {
    let mut request = format!("ws://127.0.0.1:{port}/")
        .into_client_request()
        .unwrap();
    request.headers_mut().insert(
        "origin",
        format!("chrome-extension://{}", "a".repeat(32))
            .parse()
            .unwrap(),
    );
    let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    tungstenite::client::client_with_config(request, stream, None)
        .map(|(socket, _)| socket)
        .unwrap()
}

fn ready(socket: &mut tungstenite::WebSocket<TcpStream>, token: &str) -> bool {
    let auth = json!({ "type": "auth", "token": token, "pluginId": "p" });
    if socket.send(Message::text(auth.to_string())).is_err() {
        return false;
    }
    loop {
        match socket.read() {
            Ok(Message::Text(text)) => {
                let frame: Value = serde_json::from_str(text.as_str()).unwrap_or_default();
                return frame["type"] == "ready";
            }
            Ok(Message::Close(_)) | Err(_) => return false,
            Ok(_) => {}
        }
    }
}

#[test]
fn a_handshake_split_past_the_read_wait_still_connects() {
    let bridge = Bridge::start("p", Arc::new(|_| {})).unwrap();
    let config = bridge.config();
    let mut stream = TcpStream::connect(("127.0.0.1", config.port)).unwrap();
    let upgrade = UPGRADE.replace("4242", &config.port.to_string());
    let (head, tail) = upgrade.split_at(upgrade.len() / 2);
    stream.write_all(head.as_bytes()).unwrap();
    std::thread::sleep(READ_WAIT * 3);
    stream.write_all(tail.as_bytes()).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut answer = [0u8; 12];
    stream.read_exact(&mut answer).unwrap();
    assert_eq!(&answer, b"HTTP/1.1 101");
    assert!(bridge.close());
}

#[test]
fn silent_connections_never_keep_a_secret_holder_out() {
    let bridge = Bridge::start("p", Arc::new(|_| {})).unwrap();
    let config = bridge.config();
    let mut silent: Vec<TcpStream> = (0..MAX_WAITING + 4)
        .map(|_| TcpStream::connect(("127.0.0.1", config.port)).unwrap())
        .collect();
    let mut handshaken: Vec<_> = (0..MAX_CLIENTS * 2).map(|_| dial(config.port)).collect();
    let mut trusted = dial(config.port);
    assert!(
        ready(&mut trusted, &config.token),
        "the real extension connects"
    );
    let mut more: Vec<_> = (1..MAX_CLIENTS).map(|_| dial(config.port)).collect();
    assert!(more.iter_mut().all(|socket| ready(socket, &config.token)));
    let mut extra = dial(config.port);
    assert!(
        !ready(&mut extra, &config.token),
        "authenticated clients still stop at the cap"
    );
    assert_eq!(bridge.clients().len(), MAX_CLIENTS);
    silent.clear();
    handshaken.clear();
    assert!(bridge.close());
}

const SOCKET_RUN: &str = r#"
const vm = require("node:vm");
const fs = require("node:fs");
const source = fs.readFileSync(process.argv[1], "utf8");
const sockets = [];
class WebSocket { constructor() { this.sent = []; sockets.push(this); } send(text) { this.sent.push(JSON.parse(text)); } }
const timers = [];
const chrome = { runtime: { id: "x", onConnect: { addListener() {} } } };
const context = vm.createContext({ console, WebSocket, chrome, setTimeout: (run) => timers.push(run) });
vm.runInContext(source, context);
const bridge = context.ardiaPluginBridge;
const outcome = (promise) => promise.then((value) => ["resolved", value], (error) => ["rejected", error.message]);
const queuedBeforeReady = outcome(bridge.request("t", 1));
const first = sockets[0];
first.onopen();
first.onmessage({ data: JSON.stringify({ type: "ready" }) });
const sentAfterReady = outcome(bridge.request("t", 2));
first.onclose();
first.onmessage({ data: JSON.stringify({ type: "response", id: 1, ok: true, payload: "late" }) });
const flood = [];
for (let index = 0; index < 257; index += 1) flood.push(bridge.request("t", index));
const settled = flood.map(outcome);
const overflow = settled[256];
const dropped = settled[0];
timers.shift()();
sockets[1].onclose();
timers.shift()();
const third = sockets[2];
third.onopen();
third.onmessage({ data: JSON.stringify({ type: "ready" }) });
Promise.all([queuedBeforeReady, sentAfterReady, overflow, dropped]).then((results) => {
  process.stdout.write(JSON.stringify({ results, resent: third.sent.filter((frame) => frame.type === "request").length }));
});
"#;

#[test]
fn bridge_requests_fail_when_the_socket_drops_or_the_queue_is_full() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("background.js");
    std::fs::write(&file, bridge_shim::background_js(&config())).unwrap();
    let report: Value = serde_json::from_str(&run_node(SOCKET_RUN, &[&file])).unwrap();
    let disconnected = json!(["rejected", "the plugin bridge disconnected"]);
    assert_eq!(report["results"][0], disconnected);
    assert_eq!(report["results"][1], disconnected);
    assert_eq!(
        report["results"][2],
        json!(["rejected", "the plugin bridge queue is full"])
    );
    assert_eq!(report["results"][3], disconnected);
    assert_eq!(
        report["resent"], 0,
        "a rejected request is never sent later"
    );
}
