use std::net::TcpStream;

use sha2::{Digest, Sha256};
use tungstenite::handshake::server::Request;

use super::super::staging::valid_extension_id;
use super::{MAX_MESSAGE_BYTES, MAX_QUEUE_BYTES, READ_WAIT};

pub fn fresh_token() -> String {
    let mut hasher = Sha256::new();
    for _ in 0..3 {
        hasher.update(uuid::Uuid::new_v4().as_bytes());
    }
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub fn same_secret(expected: &str, given: &str) -> bool {
    let expected = expected.as_bytes();
    let given = given.as_bytes();
    let mut differs = expected.len() ^ given.len();
    for (index, byte) in expected.iter().enumerate() {
        differs |= usize::from(byte ^ given.get(index).copied().unwrap_or(0));
    }
    differs == 0
}

pub fn extension_origin(origin: Option<&str>) -> Option<String> {
    let id = origin?.strip_prefix("chrome-extension://")?;
    valid_extension_id(id).then(|| id.to_owned())
}

pub fn handshake_refusal(request: &Request, port: u16) -> Option<&'static str> {
    let header = |name: &str| {
        request
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
    };
    if header("host") != Some(format!("127.0.0.1:{port}").as_str()) {
        return Some("wrong host");
    }
    if extension_origin(header("origin")).is_none() {
        return Some("only a Chrome extension may connect");
    }
    None
}

pub fn socket_config() -> tungstenite::protocol::WebSocketConfig {
    tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE_BYTES))
        .max_frame_size(Some(MAX_MESSAGE_BYTES))
        .max_write_buffer_size(MAX_QUEUE_BYTES)
}

#[allow(clippy::result_large_err)]
pub fn handshake<C>(
    stream: TcpStream,
    callback: C,
    open: impl Fn() -> bool,
) -> Option<tungstenite::WebSocket<TcpStream>>
where
    C: tungstenite::handshake::server::Callback,
{
    stream.set_nonblocking(true).ok()?;
    let mut attempt = tungstenite::accept_hdr_with_config(stream, callback, Some(socket_config()));
    let socket = loop {
        match attempt {
            Ok(socket) => break socket,
            Err(tungstenite::HandshakeError::Interrupted(mid)) if open() => {
                std::thread::sleep(READ_WAIT);
                attempt = mid.handshake();
            }
            Err(_) => return None,
        }
    };
    socket.get_ref().set_nonblocking(false).ok()?;
    Some(socket)
}
