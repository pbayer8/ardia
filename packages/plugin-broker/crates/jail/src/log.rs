use std::io;
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::path::Path;
use std::time::{Duration, Instant};

use crate::sys;

pub const LOG_NAME: &str = "plugin.log";
pub const ROTATED_NAME: &str = "plugin.log.1";
pub const ROTATE_AT: u64 = 1 << 20;
pub const EMPTY_AT: u64 = 2 << 20;
pub const BUFFER_CAP: usize = 1 << 20;
const STUCK_PASSES: u32 = 20;
const STUCK_PAUSE: Duration = Duration::from_millis(50);

#[derive(Debug, PartialEq, Eq)]
pub enum Drained {
    Bytes(usize),
    Idle,
    Closed,
    Backpressure,
}

pub struct LogPump {
    dir: OwnedFd,
    file: Option<OwnedFd>,
    pending: Vec<u8>,
}

impl LogPump {
    pub fn new(dir: OwnedFd) -> LogPump {
        LogPump {
            dir,
            file: None,
            pending: Vec::new(),
        }
    }

    fn open(&mut self) -> io::Result<RawFd> {
        if self.file.is_none() {
            let flags = libc::O_WRONLY
                | libc::O_APPEND
                | libc::O_CREAT
                | libc::O_NOFOLLOW
                | libc::O_NONBLOCK;
            let file = sys::openat(self.dir.as_raw_fd(), Path::new(LOG_NAME), flags, 0o600)?;
            let info = sys::fstat(file.as_raw_fd())?;
            if info.st_mode & libc::S_IFMT != libc::S_IFREG || info.st_nlink != 1 {
                return Err(sys::invalid("the plugin log isn't a regular, private file"));
            }
            self.file = Some(file);
        }
        Ok(self.file.as_ref().unwrap().as_raw_fd())
    }

    fn rotate(&mut self) -> io::Result<()> {
        self.file = None;
        let from = sys::cstring(Path::new(LOG_NAME))?;
        let to = sys::cstring(Path::new(ROTATED_NAME))?;
        sys::check(unsafe {
            libc::renameat(
                self.dir.as_raw_fd(),
                from.as_ptr(),
                self.dir.as_raw_fd(),
                to.as_ptr(),
            )
        })?;
        Ok(())
    }

    fn append(&mut self, data: &[u8]) -> io::Result<()> {
        let fd = self.open()?;
        let size = sys::fstat(fd)?.st_size as u64;
        if size >= EMPTY_AT {
            sys::check(unsafe { libc::ftruncate(fd, 0) })?;
        } else if size + data.len() as u64 > ROTATE_AT && size > 0 && self.rotate().is_err() {
            let fd = self.open()?;
            sys::check(unsafe { libc::ftruncate(fd, 0) })?;
        }
        let fd = self.open()?;
        sys::write_all(fd, data)
    }

    pub fn flush(&mut self) -> io::Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let data = std::mem::take(&mut self.pending);
        match self.append(&data) {
            Ok(()) => Ok(()),
            Err(error) => {
                self.pending = data;
                Err(error)
            }
        }
    }

    pub fn drain(&mut self, from: RawFd) -> io::Result<Drained> {
        if self.pending.len() >= BUFFER_CAP {
            self.flush()?;
            if self.pending.len() >= BUFFER_CAP {
                return Ok(Drained::Backpressure);
            }
        }
        let mut chunk = vec![0u8; 65536.min(BUFFER_CAP - self.pending.len())];
        let count = match sys::read_some(from, &mut chunk) {
            Ok(0) => {
                self.flush()?;
                return Ok(Drained::Closed);
            }
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(Drained::Idle),
            Err(error) => return Err(error),
        };
        self.pending.extend_from_slice(&chunk[..count]);
        let _ = self.flush();
        Ok(Drained::Bytes(count))
    }
}

impl LogPump {
    pub fn drop_pending(&mut self) {
        self.pending.clear();
    }
}

fn writer_gone(fd: RawFd) -> bool {
    let mut poll = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    let ready = unsafe { libc::poll(&mut poll, 1, 0) };
    if ready < 0 {
        return io::Error::last_os_error().kind() != io::ErrorKind::Interrupted;
    }
    ready > 0 && poll.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0
}

fn discard_until_closed(fd: RawFd) {
    let mut chunk = vec![0u8; 65536];
    loop {
        match sys::read_some(fd, &mut chunk) {
            Ok(0) => return,
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                if !matches!(
                    sys::wait_readable(fd, Instant::now() + Duration::from_secs(1)),
                    Ok(true)
                ) {
                    return;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

pub fn pump_until_closed(log: &mut LogPump, fd: RawFd) {
    let mut stuck = 0u32;
    loop {
        match log.drain(fd) {
            Ok(Drained::Closed) => return,
            Ok(Drained::Idle) => {
                stuck = 0;
                if sys::wait_readable(fd, Instant::now() + Duration::from_secs(1)).is_err() {
                    return;
                }
            }
            Ok(Drained::Bytes(_)) => stuck = 0,
            Ok(Drained::Backpressure) | Err(_) => {
                if writer_gone(fd) {
                    let _ = log.flush();
                    log.drop_pending();
                    discard_until_closed(fd);
                    return;
                }
                stuck += 1;
                if stuck >= STUCK_PASSES {
                    if log.pending.is_empty() {
                        return;
                    }
                    log.drop_pending();
                    stuck = 0;
                }
                std::thread::sleep(STUCK_PAUSE);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn the_pump_ends_when_the_plugin_exits_while_its_log_cannot_be_written() {
        let dir = std::env::temp_dir().join(format!("jail-log-stuck-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(LOG_NAME)).unwrap();
        let mut pump = LogPump::new(
            sys::openat(libc::AT_FDCWD, &dir, libc::O_RDONLY | libc::O_DIRECTORY, 0).unwrap(),
        );
        let (read, write) = sys::pipe().unwrap();
        sys::set_nonblocking(read.as_raw_fd()).unwrap();
        let (wrote, written) = std::sync::mpsc::channel();
        let writer = std::thread::spawn(move || {
            let line = vec![b'x'; 65536];
            let wanted = BUFFER_CAP / line.len() + 8;
            let sent = (0..wanted)
                .take_while(|_| sys::write_all(write.as_raw_fd(), &line).is_ok())
                .count();
            drop(write);
            let _ = wrote.send(sent == wanted);
        });
        let (done, finished) = std::sync::mpsc::channel();
        let fd = read.as_raw_fd();
        let pumping = std::thread::spawn(move || {
            pump_until_closed(&mut pump, fd);
            let _ = done.send(());
            drop(read);
        });
        assert!(
            finished.recv_timeout(Duration::from_secs(10)).is_ok(),
            "the log pump kept running after the plugin closed stderr"
        );
        assert_eq!(
            written.recv_timeout(Duration::from_secs(1)),
            Ok(true),
            "the writer delivered the whole fixture before the pipe closed"
        );
        writer.join().unwrap();
        pumping.join().unwrap();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_log_rotates_at_one_megabyte() {
        let dir = std::env::temp_dir().join(format!("jail-log-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut pump = LogPump::new(
            sys::openat(libc::AT_FDCWD, &dir, libc::O_RDONLY | libc::O_DIRECTORY, 0).unwrap(),
        );
        let (read, write) = sys::pipe().unwrap();
        sys::set_nonblocking(read.as_raw_fd()).unwrap();
        let line = vec![b'x'; 60000];
        for _ in 0..20 {
            sys::write_all(write.as_raw_fd(), &line).unwrap();
            while let Drained::Bytes(_) = pump.drain(read.as_raw_fd()).unwrap() {}
        }
        drop(write);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            match pump.drain(read.as_raw_fd()).unwrap() {
                Drained::Closed => break,
                Drained::Bytes(_) | Drained::Backpressure => {}
                Drained::Idle => {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "the pipe never closed after its last writer was dropped"
                    );
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
        }
        let current = fs::metadata(dir.join(LOG_NAME)).unwrap().len();
        let rotated = fs::metadata(dir.join(ROTATED_NAME)).unwrap().len();
        assert!(current <= ROTATE_AT, "{current}");
        assert!(rotated <= ROTATE_AT && rotated > 0, "{rotated}");
        assert_eq!(current + rotated, 1_200_000);
        fs::remove_dir_all(dir).unwrap();
    }
}
