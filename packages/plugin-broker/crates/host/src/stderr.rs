use crate::platform::stderr_io;

pub fn make_nonblocking() -> bool {
    stderr_io::make_nonblocking()
}

fn with_newline(text: &str, wait: bool) {
    stderr_io::write_all(text.as_bytes(), wait);
    if !text.ends_with('\n') {
        stderr_io::write_all(b"\n", wait);
    }
}

pub fn log(text: &str) {
    with_newline(text, true);
}

pub fn note(text: &str) {
    with_newline(text, false);
}

pub fn last_words(message: &'static str) {
    stderr_io::last_words(message);
}

pub const LAST_WORDS_PREFIX: &[u8] = b"[ardia] ";

#[cfg(unix)]
pub fn last_line(message: &str) -> ([u8; 256], usize) {
    let mut line = [0u8; 256];
    let body = message.as_bytes();
    let length = (LAST_WORDS_PREFIX.len() + body.len() + 1).min(line.len());
    line[..LAST_WORDS_PREFIX.len()].copy_from_slice(LAST_WORDS_PREFIX);
    let room = length - LAST_WORDS_PREFIX.len() - 1;
    line[LAST_WORDS_PREFIX.len()..LAST_WORDS_PREFIX.len() + room].copy_from_slice(&body[..room]);
    line[length - 1] = b'\n';
    (line, length)
}
