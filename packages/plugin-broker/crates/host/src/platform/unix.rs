use crate::entry;
use crate::governor::{TERMINATE, WAKE_FD};
use crate::platform::{IoStep, WaitReady};
use std::ffi::{c_void, CString};
use std::io;
use std::os::fd::RawFd;
use std::sync::atomic::Ordering;
use std::time::Duration;

pub type RawHandle = RawFd;

fn errno() -> i32 {
    io::Error::last_os_error().raw_os_error().unwrap_or(0)
}

pub fn hard_exit(code: i32) -> ! {
    unsafe { libc::_exit(code) }
}

pub fn thread_cpu_ns() -> u64 {
    let mut now = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut now) };
    now.tv_sec as u64 * 1_000_000_000 + now.tv_nsec as u64
}

#[cfg(target_os = "macos")]
pub(crate) unsafe fn usable_size(block: *mut c_void) -> usize {
    if block.is_null() {
        return 0;
    }
    unsafe { libc::malloc_size(block.cast_const()) }
}

#[cfg(not(target_os = "macos"))]
pub(crate) unsafe fn usable_size(block: *mut c_void) -> usize {
    if block.is_null() {
        return 0;
    }
    unsafe { libc::malloc_usable_size(block) }
}

#[cfg(target_os = "macos")]
unsafe fn random_bytes(at: *mut c_void, wanted: usize) -> isize {
    let size = wanted.min(256);
    if unsafe { libc::getentropy(at, size) } == 0 {
        size as isize
    } else {
        -1
    }
}

#[cfg(not(target_os = "macos"))]
unsafe fn random_bytes(at: *mut c_void, wanted: usize) -> isize {
    unsafe { libc::getrandom(at, wanted, 0) }
}

pub fn random_fill(bytes: &mut [u8]) -> Result<(), &'static str> {
    let mut filled = 0;
    while filled < bytes.len() {
        let got =
            unsafe { random_bytes(bytes[filled..].as_mut_ptr().cast(), bytes.len() - filled) };
        if got > 0 {
            filled += got as usize;
        } else if got < 0 && errno() != libc::EINTR {
            return Err("getrandom failed, so the plugin host can't make random values");
        }
    }
    Ok(())
}

extern "C" fn on_terminate(_signal: i32) {
    TERMINATE.store(true, Ordering::Relaxed);
    let fd = WAKE_FD.load(Ordering::Relaxed);
    if fd >= 0 {
        let byte = 1u8;
        unsafe { libc::write(fd, (&byte as *const u8).cast(), 1) };
    }
}

pub fn close_pipe(pipe: &[RawFd; 2]) {
    for &fd in pipe {
        if fd >= 0 {
            unsafe { libc::close(fd) };
        }
    }
}

pub fn cloexec_nonblocking(fd: RawFd) -> bool {
    unsafe {
        if libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) != 0 {
            return false;
        }
        let flags = libc::fcntl(fd, libc::F_GETFL);
        flags >= 0 && libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) == 0
    }
}

pub fn wake_pipe_with(configure: impl Fn(RawFd) -> bool) -> Option<[RawFd; 2]> {
    let mut pipe: [RawFd; 2] = [-1; 2];
    if unsafe { libc::pipe(pipe.as_mut_ptr()) } != 0 {
        return None;
    }
    if pipe.iter().all(|&fd| configure(fd)) {
        Some(pipe)
    } else {
        close_pipe(&pipe);
        None
    }
}

#[cfg(target_os = "macos")]
fn wake_pipe() -> Option<[RawFd; 2]> {
    wake_pipe_with(cloexec_nonblocking)
}

#[cfg(not(target_os = "macos"))]
fn wake_pipe() -> Option<[RawFd; 2]> {
    let mut pipe: [RawFd; 2] = [-1; 2];
    (unsafe { libc::pipe2(pipe.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) } == 0)
        .then_some(pipe)
}

pub struct Wake {
    read_fd: RawFd,
    write_fd: RawFd,
    kept_until_exit: bool,
}

impl Wake {
    pub fn install() -> Result<Self, String> {
        let pipe = wake_pipe().ok_or("the plugin host couldn't make its wake pipe")?;
        WAKE_FD.store(pipe[1], Ordering::Relaxed);
        let handled = unsafe {
            libc::signal(libc::SIGPIPE, libc::SIG_IGN);
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = on_terminate as *const () as usize;
            action.sa_flags = libc::SA_RESTART;
            libc::sigemptyset(&mut action.sa_mask);
            libc::sigaction(libc::SIGTERM, &action, std::ptr::null_mut()) == 0
        };
        if !handled {
            WAKE_FD.store(-1, Ordering::Relaxed);
            close_pipe(&pipe);
            return Err("the plugin host couldn't handle SIGTERM".into());
        }
        Ok(Wake {
            read_fd: pipe[0],
            write_fd: pipe[1],
            kept_until_exit: false,
        })
    }

    pub fn read_fd(&self) -> RawFd {
        self.read_fd
    }

    pub fn kept_handles(&self) -> [RawFd; 2] {
        [self.read_fd, self.write_fd]
    }

    pub fn keep_until_exit(&mut self) {
        self.kept_until_exit = true;
    }
}

impl Drop for Wake {
    fn drop(&mut self) {
        if self.kept_until_exit {
            return;
        }
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = libc::SIG_DFL;
            libc::sigemptyset(&mut action.sa_mask);
            libc::sigaction(libc::SIGTERM, &action, std::ptr::null_mut());
        }
        let _ = WAKE_FD.compare_exchange(self.write_fd, -1, Ordering::Relaxed, Ordering::Relaxed);
        close_pipe(&[self.read_fd, self.write_fd]);
    }
}

pub fn channel_handle() -> Result<RawHandle, String> {
    let fd = std::env::var("ARDIA_PLUGIN_FD")
        .ok()
        .and_then(|text| text.parse::<RawFd>().ok())
        .unwrap_or(3);
    let mut info: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd, &mut info) } != 0 {
        return Err(format!("ARDIA_PLUGIN_FD {fd} isn't open"));
    }
    Ok(fd)
}

pub struct Transport {
    fd: RawFd,
}

impl Transport {
    pub fn new(fd: RawHandle) -> Self {
        Transport { fd }
    }

    pub fn raw_handle(&self) -> RawHandle {
        self.fd
    }

    pub fn open(&mut self) -> io::Result<()> {
        unsafe {
            let flags = libc::fcntl(self.fd, libc::F_GETFL);
            if flags < 0 || libc::fcntl(self.fd, libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::fcntl(self.fd, libc::F_SETFD, libc::FD_CLOEXEC) < 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }

    pub fn try_read(&mut self, buf: &mut [u8]) -> IoStep {
        loop {
            let count = unsafe { libc::read(self.fd, buf.as_mut_ptr().cast(), buf.len()) };
            if count > 0 {
                return IoStep::Bytes(count as usize);
            }
            let error = errno();
            if count < 0 && error == libc::EINTR {
                continue;
            }
            if count < 0 && (error == libc::EAGAIN || error == libc::EWOULDBLOCK) {
                return IoStep::WouldBlock;
            }
            return IoStep::Closed;
        }
    }

    pub fn try_write(&mut self, buf: &[u8]) -> IoStep {
        loop {
            let count = unsafe { libc::write(self.fd, buf.as_ptr().cast(), buf.len()) };
            if count > 0 {
                return IoStep::Bytes(count as usize);
            }
            let error = errno();
            if count < 0 && error == libc::EINTR {
                continue;
            }
            if count < 0 && (error == libc::EAGAIN || error == libc::EWOULDBLOCK) {
                return IoStep::WouldBlock;
            }
            return IoStep::Closed;
        }
    }

    pub fn wait(&mut self, wake: &Wake, want_write: bool, timeout: Option<Duration>) -> WaitReady {
        let mut events = libc::POLLIN;
        if want_write {
            events |= libc::POLLOUT;
        }
        let mut fds = [
            libc::pollfd {
                fd: self.fd,
                events,
                revents: 0,
            },
            libc::pollfd {
                fd: wake.read_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        let timeout_ms = match timeout {
            None => -1,
            Some(wait) => wait.as_micros().div_ceil(1000).min(i32::MAX as u128) as i32,
        };
        let ready = unsafe { libc::poll(fds.as_mut_ptr(), 2, timeout_ms) };
        if ready < 0 && errno() != libc::EINTR {
            return WaitReady {
                error: true,
                ..WaitReady::default()
            };
        }
        WaitReady {
            readable: fds[0].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0,
            writable: fds[0].revents & libc::POLLOUT != 0,
            woken: fds[1].revents & libc::POLLIN != 0,
            error: false,
        }
    }
}

pub fn close_handle(handle: RawHandle) {
    unsafe { libc::close(handle) };
}

struct Fd(RawFd);

impl Drop for Fd {
    fn drop(&mut self) {
        unsafe { libc::close(self.0) };
    }
}

fn open_at(directory: RawFd, name: &str, flags: i32) -> Option<Fd> {
    let name = CString::new(name).ok()?;
    let fd = unsafe { libc::openat(directory, name.as_ptr(), flags | libc::O_CLOEXEC) };
    (fd >= 0).then_some(Fd(fd))
}

pub fn read_entry_from(root: RawFd, relative: &str) -> Result<String, String> {
    let Some(parts) = entry::parts(relative) else {
        return Err(format!(
            "--entry {relative} isn't a plain path inside the plugin's folder"
        ));
    };
    let mut directory = open_at(root, ".", libc::O_RDONLY | libc::O_DIRECTORY)
        .ok_or("the plugin's folder can't be opened")?;
    for part in &parts[..parts.len() - 1] {
        directory = open_at(
            directory.0,
            part,
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW,
        )
        .ok_or_else(|| format!("{relative} isn't inside the plugin's folder"))?;
    }
    let file = open_at(
        directory.0,
        parts[parts.len() - 1],
        libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK,
    )
    .ok_or_else(|| format!("{relative} wasn't found, or is a link"))?;
    drop(directory);
    read_entry_open(file.0, relative)
}

pub fn read_entry_open(fd: RawFd, relative: &str) -> Result<String, String> {
    let mut info: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd, &mut info) } != 0 || (info.st_mode & libc::S_IFMT) != libc::S_IFREG
    {
        return Err(format!("{relative} isn't a file"));
    }
    if info.st_size as u64 > entry::LIMIT as u64 {
        return Err(format!("{relative} is over 16 MB"));
    }
    let mut data = Vec::with_capacity(info.st_size as usize);
    let mut chunk = vec![0u8; 64 << 10];
    loop {
        let got = unsafe { libc::read(fd, chunk.as_mut_ptr().cast(), chunk.len()) };
        if got < 0 && errno() == libc::EINTR {
            continue;
        }
        if got < 0 {
            return Err(format!("{relative} couldn't be read"));
        }
        if got == 0 {
            break;
        }
        data.extend_from_slice(&chunk[..got as usize]);
        if data.len() > entry::LIMIT {
            return Err(format!("{relative} is over 16 MB"));
        }
    }
    String::from_utf8(data).map_err(|_| format!("{relative} isn't UTF-8 text"))
}

pub fn read_entry(relative: &str) -> Result<String, String> {
    read_entry_from(libc::AT_FDCWD, relative)
}

pub mod stderr_io {
    use super::errno;
    use crate::governor::TERMINATE;
    use std::sync::atomic::Ordering;

    const STDERR: i32 = 2;

    pub fn make_nonblocking() -> bool {
        let mut info: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstat(STDERR, &mut info) } != 0 {
            return false;
        }
        let kind = info.st_mode & libc::S_IFMT;
        if kind != libc::S_IFIFO && kind != libc::S_IFSOCK {
            return false;
        }
        unsafe {
            let flags = libc::fcntl(STDERR, libc::F_GETFL);
            flags >= 0 && libc::fcntl(STDERR, libc::F_SETFL, flags | libc::O_NONBLOCK) == 0
        }
    }

    const STDERR_WAIT_SLICE_MS: libc::c_int = 100;

    fn wait_writable() -> bool {
        loop {
            if TERMINATE.load(Ordering::Relaxed) {
                return false;
            }
            let mut fd = libc::pollfd {
                fd: STDERR,
                events: libc::POLLOUT,
                revents: 0,
            };
            let ready = unsafe { libc::poll(&mut fd, 1, STDERR_WAIT_SLICE_MS) };
            if ready > 0 {
                return fd.revents & (libc::POLLERR | libc::POLLNVAL) == 0;
            }
            if ready < 0 && errno() != libc::EINTR {
                return false;
            }
        }
    }

    pub fn write_all(mut bytes: &[u8], wait: bool) {
        while !bytes.is_empty() {
            let count = unsafe { libc::write(STDERR, bytes.as_ptr().cast(), bytes.len()) };
            if count > 0 {
                bytes = &bytes[count as usize..];
                continue;
            }
            let error = errno();
            if count < 0 && error == libc::EINTR {
                continue;
            }
            if count < 0
                && (error == libc::EAGAIN || error == libc::EWOULDBLOCK)
                && wait
                && wait_writable()
            {
                continue;
            }
            return;
        }
    }

    pub fn last_words(message: &'static str) {
        let (line, length) = crate::stderr::last_line(message);
        unsafe { libc::write(STDERR, line.as_ptr().cast(), length) };
    }
}

#[cfg(test)]
pub fn test_pair() -> (RawHandle, RawHandle) {
    let mut fds = [0; 2];
    assert_eq!(
        unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_STREAM, 0, fds.as_mut_ptr()) },
        0
    );
    (fds[0], fds[1])
}

#[cfg(test)]
pub fn test_write_all(handle: RawHandle, mut bytes: &[u8]) {
    while !bytes.is_empty() {
        let count = unsafe { libc::write(handle, bytes.as_ptr().cast(), bytes.len()) };
        assert!(count > 0);
        bytes = &bytes[count as usize..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usable_size_handles_null() {
        assert_eq!(unsafe { usable_size(std::ptr::null_mut()) }, 0);
    }

    #[test]
    fn wake_drop_closes_pipe_fds_unless_kept_until_exit() {
        let mut kept = Wake::install().unwrap();
        let kept_fds = kept.kept_handles();
        kept.keep_until_exit();
        drop(kept);
        assert!(unsafe { libc::fcntl(kept_fds[0], libc::F_GETFD) } >= 0);
        assert!(unsafe { libc::fcntl(kept_fds[1], libc::F_GETFD) } >= 0);
        assert_eq!(WAKE_FD.load(Ordering::Relaxed), kept_fds[1]);
        close_pipe(&kept_fds);

        let wake = Wake::install().unwrap();
        let [read_fd, write_fd] = wake.kept_handles();
        assert_eq!(WAKE_FD.load(Ordering::Relaxed), write_fd);
        drop(wake);
        assert_eq!(WAKE_FD.load(Ordering::Relaxed), -1);
        assert_eq!(unsafe { libc::fcntl(read_fd, libc::F_GETFD) }, -1);
        assert_eq!(unsafe { libc::fcntl(write_fd, libc::F_GETFD) }, -1);
    }
}
