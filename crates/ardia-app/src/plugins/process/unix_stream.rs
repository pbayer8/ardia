use std::io::{self, BufRead, BufReader, Read};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::time::Duration;

use super::MAX_INCOMING_LINE;

pub(super) struct Transport {
    stream: UnixStream,
}

impl Transport {
    pub(super) fn new(stream: UnixStream) -> Self {
        Self { stream }
    }

    pub(super) fn close(&self) {
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }
}

pub(super) struct Writer {
    stream: UnixStream,
}

impl Writer {
    pub(super) fn new(stream: UnixStream) -> Self {
        Self { stream }
    }

    pub(super) fn write_within(&self, line: &[u8], deadline: Duration) -> bool {
        write_within(&self.stream, line, deadline)
    }
}

pub(super) struct Reader {
    stream: UnixStream,
}

impl Reader {
    pub(super) fn new(stream: UnixStream) -> Self {
        Self { stream }
    }

    pub(super) fn read_lines(self, on_line: impl FnMut(String)) -> super::ReadEnd {
        read_lines(self.stream, on_line)
    }
}

pub(super) fn pair() -> io::Result<(Transport, Writer, Reader, UnixStream)> {
    let (ours, theirs) = UnixStream::pair()?;
    let reader = ours.try_clone()?;
    let writer = ours.try_clone()?;
    Ok((
        Transport::new(ours),
        Writer::new(writer),
        Reader::new(reader),
        theirs,
    ))
}

fn writable_chunk(fd: std::os::fd::RawFd) -> usize {
    let mut lowat: libc::c_int = 0;
    let mut size = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
    let read = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_SNDLOWAT,
            (&mut lowat as *mut libc::c_int).cast(),
            &mut size,
        )
    };
    if read == 0 && lowat > 0 {
        (lowat as usize).clamp(512, 64 * 1024)
    } else {
        2048
    }
}

fn write_within(writer: &UnixStream, line: &[u8], deadline: Duration) -> bool {
    let fd = writer.as_raw_fd();
    let chunk = writable_chunk(fd);
    let started = std::time::Instant::now();
    let mut rest = line;
    while !rest.is_empty() {
        let left = deadline.saturating_sub(started.elapsed());
        if left.is_zero() {
            return false;
        }
        let mut ready = libc::pollfd {
            fd,
            events: libc::POLLOUT,
            revents: 0,
        };
        let wait = left.as_millis().clamp(1, i32::MAX as u128) as i32;
        let polled = unsafe { libc::poll(&mut ready, 1, wait) };
        if polled < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return false;
        }
        if polled == 0 {
            continue;
        }
        if ready.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
            return false;
        }
        let sent = unsafe {
            libc::send(
                fd,
                rest.as_ptr().cast(),
                rest.len().min(chunk),
                libc::MSG_DONTWAIT,
            )
        };
        if sent > 0 {
            rest = &rest[sent as usize..];
            continue;
        }
        if sent == 0 {
            return false;
        }
        let error = io::Error::last_os_error();
        if !matches!(
            error.kind(),
            io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
        ) {
            return false;
        }
    }
    true
}

fn read_lines(stream: UnixStream, mut on_line: impl FnMut(String)) -> super::ReadEnd {
    let mut reader = BufReader::new(stream);
    let mut buffer = Vec::new();
    loop {
        buffer.clear();
        let read = (&mut reader)
            .take(MAX_INCOMING_LINE as u64 + 1)
            .read_until(b'\n', &mut buffer);
        match read {
            Ok(0) | Err(_) => return super::ReadEnd::Closed,
            Ok(_) => {
                if buffer.len() > MAX_INCOMING_LINE {
                    return super::ReadEnd::Oversized;
                }
                let text = String::from_utf8_lossy(&buffer);
                let text = text.trim_end_matches(['\n', '\r']);
                if !text.is_empty() {
                    on_line(text.to_owned());
                }
            }
        }
    }
}
