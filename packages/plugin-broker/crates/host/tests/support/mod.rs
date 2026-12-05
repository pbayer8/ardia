#![allow(dead_code)]

use serde_json::{json, Value};
use std::io::Read;
#[cfg(unix)]
use std::io::Write;
#[cfg(unix)]
use std::os::fd::AsRawFd;
#[cfg(unix)]
use std::os::unix::net::UnixStream;
#[cfg(unix)]
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

pub fn host_binary() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_ardia-plugin-host"))
}

pub fn crate_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

pub fn repo_dir() -> PathBuf {
    crate_dir().join("../../../..").canonicalize().unwrap()
}

pub fn sdk_bench() -> PathBuf {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT.get_or_init(build_sdk_bench).clone()
}

fn build_sdk_bench() -> PathBuf {
    let source = crate_dir().join("tests/fixtures/sdk-bench");
    let script = source.join("build.mjs");
    let folder =
        std::env::temp_dir().join(format!("ardia-host-test-sdk-bench-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(folder.join("dist")).unwrap();
    let bundle = folder.join("dist/index.js");
    let output = Command::new("node")
        .arg(&script)
        .arg(&bundle)
        .current_dir(&source)
        .output()
        .unwrap_or_else(|error| {
            panic!("the sdk-bench fixture needs node to build its bundle ({error}); install Node 24 or newer")
        });
    assert!(
        output.status.success(),
        "node {} {} failed ({})\n{}{}\nthe build imports esbuild: run `pnpm install` at the repo root, or install it beside the crate the way .github/workflows/rust.yml does",
        script.display(),
        bundle.display(),
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    let size = std::fs::metadata(&bundle)
        .map(|meta| meta.len())
        .unwrap_or(0);
    assert!(
        size > 1000,
        "the sdk-bench build wrote {size} bytes to {}",
        bundle.display()
    );
    folder
}

pub fn scratch_plugin(name: &str, source: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ardia-host-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.js"), source).unwrap();
    dir
}

#[cfg(windows)]
pub struct WinPipe {
    handle: windows_sys::Win32::Foundation::HANDLE,
    read_event: windows_sys::Win32::Foundation::HANDLE,
    write_event: windows_sys::Win32::Foundation::HANDLE,
    read_ov: Box<windows_sys::Win32::System::IO::OVERLAPPED>,
    read_buf: Box<[u8]>,
    read_active: bool,
    closed: bool,
}

#[cfg(windows)]
impl WinPipe {
    fn open_pair() -> (Self, windows_sys::Win32::Foundation::HANDLE) {
        use std::ptr::{null, null_mut};
        use std::sync::atomic::{AtomicU64, Ordering};
        use windows_sys::Win32::Foundation::{
            CloseHandle, GetLastError, ERROR_IO_PENDING, INVALID_HANDLE_VALUE,
        };
        use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
        use windows_sys::Win32::Storage::FileSystem::{
            CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, FILE_GENERIC_READ,
            FILE_GENERIC_WRITE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
        };
        use windows_sys::Win32::System::Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE, PIPE_WAIT,
        };
        use windows_sys::Win32::System::Threading::CreateEventW;
        use windows_sys::Win32::System::IO::{GetOverlappedResult, OVERLAPPED};

        static SEQ: AtomicU64 = AtomicU64::new(1);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let name: Vec<u16> = format!(
            "\\\\.\\pipe\\ardia-host-itest-{}-{id}\0",
            std::process::id()
        )
        .encode_utf16()
        .collect();
        let server = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                1,
                64 << 10,
                64 << 10,
                0,
                null(),
            )
        };
        assert_ne!(server, INVALID_HANDLE_VALUE);
        let connect_event = unsafe { CreateEventW(null(), 1, 0, null()) };
        assert!(!connect_event.is_null());
        let mut connect_ov: OVERLAPPED = unsafe { std::mem::zeroed() };
        connect_ov.hEvent = connect_event;
        let connected = unsafe { ConnectNamedPipe(server, &mut connect_ov) };
        let pending = connected == 0 && unsafe { GetLastError() } == ERROR_IO_PENDING;
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: null_mut(),
            bInheritHandle: 0,
        };
        let client = unsafe {
            CreateFileW(
                name.as_ptr(),
                FILE_GENERIC_READ | FILE_GENERIC_WRITE,
                0,
                &sa,
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                null_mut(),
            )
        };
        assert_ne!(client, INVALID_HANDLE_VALUE);
        if pending {
            let mut ignored = 0u32;
            assert_ne!(
                unsafe { GetOverlappedResult(server, &connect_ov, &mut ignored, 1) },
                0
            );
        }
        unsafe { CloseHandle(connect_event) };
        let read_event = unsafe { CreateEventW(null(), 1, 0, null()) };
        let write_event = unsafe { CreateEventW(null(), 1, 0, null()) };
        assert!(!read_event.is_null() && !write_event.is_null());
        let mut read_ov: Box<OVERLAPPED> = Box::new(unsafe { std::mem::zeroed() });
        read_ov.hEvent = read_event;
        (
            WinPipe {
                handle: server,
                read_event,
                write_event,
                read_ov,
                read_buf: vec![0u8; 65536].into_boxed_slice(),
                read_active: false,
                closed: false,
            },
            client,
        )
    }

    fn write_all(&mut self, mut bytes: &[u8]) -> std::io::Result<()> {
        use windows_sys::Win32::Foundation::{GetLastError, ERROR_IO_PENDING};
        use windows_sys::Win32::Storage::FileSystem::WriteFile;
        use windows_sys::Win32::System::Threading::ResetEvent;
        use windows_sys::Win32::System::IO::{GetOverlappedResult, OVERLAPPED};
        if self.closed {
            return Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "closed",
            ));
        }
        while !bytes.is_empty() {
            let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
            ov.hEvent = self.write_event;
            unsafe { ResetEvent(self.write_event) };
            let chunk = bytes.len().min(64 << 10) as u32;
            let ok = unsafe {
                WriteFile(
                    self.handle,
                    bytes.as_ptr(),
                    chunk,
                    std::ptr::null_mut(),
                    &mut ov,
                )
            };
            let mut written = 0u32;
            if ok != 0 {
                if unsafe { GetOverlappedResult(self.handle, &ov, &mut written, 0) } == 0 {
                    return Err(std::io::Error::last_os_error());
                }
            } else {
                if unsafe { GetLastError() } != ERROR_IO_PENDING {
                    return Err(std::io::Error::last_os_error());
                }
                if unsafe { GetOverlappedResult(self.handle, &ov, &mut written, 1) } == 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            if written == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::WriteZero,
                    "write zero",
                ));
            }
            bytes = &bytes[written as usize..];
        }
        Ok(())
    }

    fn read_some(&mut self, wait: Duration) -> std::io::Result<Option<Vec<u8>>> {
        use windows_sys::Win32::Foundation::{GetLastError, ERROR_IO_PENDING, WAIT_OBJECT_0};
        use windows_sys::Win32::Storage::FileSystem::ReadFile;
        use windows_sys::Win32::System::Threading::{ResetEvent, WaitForSingleObject};
        use windows_sys::Win32::System::IO::GetOverlappedResult;
        if self.closed {
            return Ok(Some(Vec::new()));
        }
        if !self.read_active {
            unsafe {
                ResetEvent(self.read_event);
                *self.read_ov = std::mem::zeroed();
                self.read_ov.hEvent = self.read_event;
            }
            let ok = unsafe {
                ReadFile(
                    self.handle,
                    self.read_buf.as_mut_ptr(),
                    self.read_buf.len() as u32,
                    std::ptr::null_mut(),
                    &mut *self.read_ov,
                )
            };
            if ok != 0 {
                let mut read = 0u32;
                if unsafe { GetOverlappedResult(self.handle, &*self.read_ov, &mut read, 0) } == 0 {
                    return Ok(Some(Vec::new()));
                }
                return Ok(Some(self.read_buf[..read as usize].to_vec()));
            }
            if unsafe { GetLastError() } == ERROR_IO_PENDING {
                self.read_active = true;
            } else {
                return Ok(Some(Vec::new()));
            }
        }
        let ms = wait.as_millis().min(u32::MAX as u128 - 1) as u32;
        if unsafe { WaitForSingleObject(self.read_event, ms) } != WAIT_OBJECT_0 {
            return Ok(None);
        }
        self.read_active = false;
        let mut read = 0u32;
        if unsafe { GetOverlappedResult(self.handle, &*self.read_ov, &mut read, 0) } == 0 {
            return Ok(Some(Vec::new()));
        }
        Ok(Some(self.read_buf[..read as usize].to_vec()))
    }

    fn close(&mut self) {
        use std::ptr::null;
        use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult};
        if self.closed {
            return;
        }
        self.closed = true;
        if self.read_active {
            unsafe { CancelIoEx(self.handle, null()) };
            let mut ignored = 0u32;
            unsafe { GetOverlappedResult(self.handle, &*self.read_ov, &mut ignored, 1) };
            self.read_active = false;
        }
        if !self.handle.is_null() && self.handle != INVALID_HANDLE_VALUE {
            unsafe { CloseHandle(self.handle) };
            self.handle = INVALID_HANDLE_VALUE;
        }
    }
}

#[cfg(windows)]
impl Drop for WinPipe {
    fn drop(&mut self) {
        use windows_sys::Win32::Foundation::CloseHandle;
        self.close();
        if !self.read_event.is_null() {
            unsafe { CloseHandle(self.read_event) };
        }
        if !self.write_event.is_null() {
            unsafe { CloseHandle(self.write_event) };
        }
    }
}

pub struct Host {
    pub child: Child,
    #[cfg(unix)]
    pub stream: UnixStream,
    #[cfg(windows)]
    pub pipe: WinPipe,
    pending: Vec<u8>,
    pub spawned: Instant,
}

pub struct Ended {
    pub code: Option<i32>,
    pub signal: Option<i32>,
    pub stderr: String,
}

impl Host {
    pub fn spawn(folder: &Path, entry: &str, extra: &[&str]) -> Host {
        let mut command = Command::new(host_binary());
        command.env_clear();
        #[cfg(windows)]
        if let Some(root) = std::env::var_os("SYSTEMROOT") {
            command.env("SYSTEMROOT", root);
        }
        command.arg("host");
        Host::spawn_command(&mut command, folder, entry, extra)
    }

    #[cfg(unix)]
    pub fn spawn_command(
        command: &mut Command,
        folder: &Path,
        entry: &str,
        extra: &[&str],
    ) -> Host {
        let (parent, child_end) = UnixStream::pair().unwrap();
        let child_fd = child_end.as_raw_fd();
        command
            .arg("--entry")
            .arg(entry)
            .args(extra)
            .current_dir(folder)
            .env("ARDIA_PLUGIN_FD", "3")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        unsafe {
            command.pre_exec(move || {
                if child_fd == 3 {
                    if libc::fcntl(3, libc::F_SETFD, 0) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                } else if libc::dup2(child_fd, 3) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                for fd in 4..64 {
                    let _ = libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
                }
                Ok(())
            });
        }
        let spawned = Instant::now();
        let child = command.spawn().unwrap();
        drop(child_end);
        parent
            .set_read_timeout(Some(Duration::from_millis(50)))
            .unwrap();
        Host {
            child,
            stream: parent,
            pending: Vec::new(),
            spawned,
        }
    }

    #[cfg(windows)]
    pub fn spawn_command(
        command: &mut Command,
        folder: &Path,
        entry: &str,
        extra: &[&str],
    ) -> Host {
        use std::sync::Mutex;
        use windows_sys::Win32::Foundation::{
            CloseHandle, SetHandleInformation, HANDLE_FLAG_INHERIT,
        };
        static SPAWN_LOCK: Mutex<()> = Mutex::new(());
        let (pipe, client) = WinPipe::open_pair();
        command
            .arg("--entry")
            .arg(entry)
            .args(extra)
            .current_dir(folder)
            .env("ARDIA_PLUGIN_HANDLE", (client as usize).to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let _guard = SPAWN_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        assert_ne!(
            unsafe { SetHandleInformation(client, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) },
            0
        );
        let spawned = Instant::now();
        let child = command.spawn();
        unsafe { CloseHandle(client) };
        let child = child.unwrap();
        Host {
            child,
            pipe,
            pending: Vec::new(),
            spawned,
        }
    }

    pub fn send(&mut self, message: &Value) {
        let mut line = serde_json::to_vec(message).unwrap();
        line.push(b'\n');
        self.send_raw(&line).unwrap();
    }

    pub fn send_raw(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        #[cfg(unix)]
        {
            self.stream.write_all(bytes)
        }
        #[cfg(windows)]
        {
            self.pipe.write_all(bytes)
        }
    }

    pub fn line(&mut self, within: Duration) -> Option<String> {
        let deadline = Instant::now() + within;
        loop {
            if let Some(at) = self.pending.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = self.pending.drain(..=at).collect();
                return Some(String::from_utf8_lossy(&line[..line.len() - 1]).into_owned());
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            #[cfg(unix)]
            {
                let mut chunk = [0u8; 65536];
                match self.stream.read(&mut chunk) {
                    Ok(0) => return None,
                    Ok(count) => self.pending.extend_from_slice(&chunk[..count]),
                    Err(error)
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ) => {}
                    Err(_) => return None,
                }
            }
            #[cfg(windows)]
            {
                match self.pipe.read_some(left.min(Duration::from_millis(50))) {
                    Ok(Some(chunk)) if chunk.is_empty() => return None,
                    Ok(Some(chunk)) => self.pending.extend_from_slice(&chunk),
                    Ok(None) => {}
                    Err(_) => return None,
                }
            }
        }
    }

    pub fn message(&mut self, within: Duration) -> Option<Value> {
        self.line(within)
            .map(|line| serde_json::from_str(&line).unwrap_or(Value::String(line)))
    }

    pub fn expect(&mut self, within: Duration, what: &str) -> Value {
        match self.message(within) {
            Some(value) => value,
            None => {
                let ended = self.end(Duration::from_secs(2));
                panic!(
                    "waited for {what} but got nothing; exit {:?} signal {:?}\nstderr:\n{}",
                    ended.code, ended.signal, ended.stderr
                );
            }
        }
    }

    pub fn request(&mut self, method: &str, within: Duration) -> Value {
        let deadline = Instant::now() + within;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let message = self.expect(left, &format!("a {method} request"));
            if message.get("method").and_then(Value::as_str) == Some(method) {
                return message;
            }
            self.answer(&message);
        }
    }

    pub fn answer(&mut self, message: &Value) {
        let (Some(id), Some(method)) = (
            message.get("id"),
            message.get("method").and_then(Value::as_str),
        ) else {
            return;
        };
        let result = match method {
            "hello" => {
                json!({ "app": "Ardia", "version": "test", "protocol": 2, "plugin": "test", "values": {} })
            }
            "storage.get" => json!({ "found": false }),
            "windows" => json!([]),
            "panel.open" => json!({ "ok": true, "windowId": "w1" }),
            _ => Value::Null,
        };
        let id = id.clone();
        self.send(&json!({ "id": id, "result": result }));
    }

    pub fn reply(&mut self, request: &Value, result: Value) {
        let id = request["id"].clone();
        self.send(&json!({ "id": id, "result": result }));
    }

    pub fn close(&mut self) {
        #[cfg(unix)]
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
        #[cfg(windows)]
        self.pipe.close();
    }

    #[cfg(target_os = "linux")]
    pub fn shrink_stderr_to_one_page(&self) {
        let fd = self
            .child
            .stderr
            .as_ref()
            .expect("a piped stderr")
            .as_raw_fd();
        let size = unsafe { libc::fcntl(fd, libc::F_SETPIPE_SZ, 4096) };
        assert_eq!(size, 4096, "F_SETPIPE_SZ");
    }

    pub fn wait_without_reading_stderr(&mut self, within: Duration) -> Option<i32> {
        let deadline = Instant::now() + within;
        while Instant::now() < deadline {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status.code();
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        None
    }

    #[cfg(unix)]
    pub fn signal(&self, signal: i32) {
        unsafe { libc::kill(self.child.id() as i32, signal) };
    }

    pub fn end(&mut self, within: Duration) -> Ended {
        let deadline = Instant::now() + within;
        let status = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = self.child.kill();
                break self.child.wait().unwrap();
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        let mut stderr = String::new();
        if let Some(mut pipe) = self.child.stderr.take() {
            let _ = pipe.read_to_string(&mut stderr);
        }
        #[cfg(unix)]
        let signal = status.signal();
        #[cfg(not(unix))]
        let signal = None;
        Ended {
            code: status.code(),
            signal,
            stderr,
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        if let Ok(None) = self.child.try_wait() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
