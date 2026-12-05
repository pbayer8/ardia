use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use parking_lot::{Condvar, Mutex};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReadEnd {
    Closed,
    Oversized,
}

const READER_DRAIN_GRACE: Duration = Duration::from_secs(2);

#[derive(Default)]
struct ReaderDone {
    done: Mutex<bool>,
    ready: Condvar,
}

impl ReaderDone {
    fn finish(&self) {
        *self.done.lock() = true;
        self.ready.notify_all();
    }

    fn wait(&self, grace: Duration) {
        let deadline = std::time::Instant::now() + grace;
        let mut done = self.done.lock();
        while !*done {
            if self.ready.wait_until(&mut done, deadline).timed_out() {
                return;
            }
        }
    }
}

#[derive(Default)]
struct StartupGate {
    started: Mutex<Option<bool>>,
    settled: Condvar,
}

impl StartupGate {
    fn settle(&self, started: bool) {
        *self.started.lock() = Some(started);
        self.settled.notify_all();
    }

    fn started(&self) -> bool {
        let mut started = self.started.lock();
        loop {
            if let Some(started) = *started {
                return started;
            }
            self.settled.wait(&mut started);
        }
    }
}

#[cfg(unix)]
mod unix_stream;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(target_os = "macos")]
pub use macos::profile;

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod linux;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
use linux as platform;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as platform;

#[cfg(not(any(
    target_os = "macos",
    all(target_os = "linux", target_arch = "x86_64"),
    windows
)))]
mod unsupported {
    use std::time::Duration;

    use super::Launch;

    pub(super) const HOST_BINARY_CANDIDATES: [&str; 0] = [];

    pub(super) struct Transport;
    impl Transport {
        pub(super) fn close(&self) {}
    }

    pub(super) struct Writer;
    impl Writer {
        pub(super) fn write_within(&self, _line: &[u8], _deadline: Duration) -> bool {
            false
        }
    }

    pub(super) struct Reader;
    impl Reader {
        pub(super) fn read_lines(self, _on_line: impl FnMut(String)) -> super::ReadEnd {
            super::ReadEnd::Closed
        }
    }

    pub(super) struct Control;
    impl Control {
        pub(super) fn terminate(&self, _grace: Duration) {}
    }

    pub(super) struct Waiter;
    impl Waiter {
        pub(super) fn wait(self) -> (Option<i32>, Option<i32>) {
            (None, None)
        }
    }

    pub(super) struct Spawned {
        pub(super) pid: u32,
        pub(super) transport: Transport,
        pub(super) writer: Writer,
        pub(super) reader: Reader,
        pub(super) control: Control,
        pub(super) waiter: Waiter,
    }

    pub(super) fn launch(_launch: &Launch) -> Result<Spawned, String> {
        Err("plugin helpers aren't supported on this architecture yet".to_owned())
    }
}

#[cfg(not(any(
    target_os = "macos",
    all(target_os = "linux", target_arch = "x86_64"),
    windows
)))]
use unsupported as platform;

pub const CHANNEL_FD: i32 = 3;
pub const MAX_INCOMING_LINE: usize = 32 << 20;
pub const SEARCH_PATH: [&str; 6] = [
    "/usr/bin",
    "/bin",
    "/usr/sbin",
    "/sbin",
    "/opt/homebrew/bin",
    "/usr/local/bin",
];
const LOG_LIMIT: u64 = 4 << 20;
pub const HOST_ENV: &str = "ARDIA_PLUGIN_HOST";
const MAX_QUEUED_BYTES: usize = 34 << 20;
const WRITE_DEADLINE: Duration = Duration::from_secs(10);
const STALLED_GRACE: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Script,
    Program,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SandboxSpec {
    pub home: String,
    pub app_data: String,
    pub config: String,
    pub plugin: String,
    pub data: String,
    pub program: String,
    pub network: bool,
    pub kind: Kind,
}

pub(crate) fn strip_win32_verbatim(text: &str) -> String {
    if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{unc}");
    }
    if let Some(local) = text.strip_prefix(r"\\?\") {
        return local.to_owned();
    }
    text.to_owned()
}

pub(crate) fn strip_verbatim_str(text: &str) -> String {
    if cfg!(windows) {
        strip_win32_verbatim(text)
    } else {
        text.to_owned()
    }
}

pub(crate) fn strip_verbatim_path(path: PathBuf) -> PathBuf {
    if cfg!(windows)
        && let Some(text) = path.to_str()
    {
        let stripped = strip_win32_verbatim(text);
        if stripped.len() != text.len() {
            return PathBuf::from(stripped);
        }
    }
    path
}

pub(crate) fn normalize_path(path: &str) -> String {
    let normalized = if cfg!(windows) {
        strip_win32_verbatim(path).replace('\\', "/")
    } else {
        path.to_owned()
    };
    let trimmed = normalized.trim_end_matches('/');
    let out = if trimmed.is_empty() && normalized.starts_with('/') {
        "/".to_owned()
    } else {
        trimmed.to_owned()
    };
    if cfg!(windows) {
        out.to_ascii_lowercase()
    } else {
        out
    }
}

pub fn is_inside(path: &str, folder: &str) -> bool {
    let path = normalize_path(path);
    let folder = normalize_path(folder);
    path == folder
        || path.starts_with(&if folder.ends_with('/') {
            folder
        } else {
            format!("{folder}/")
        })
}

fn is_filesystem_root(path: &str) -> bool {
    let normalized = normalize_path(path);
    normalized == "/"
        || (normalized.len() == 2
            && normalized.as_bytes()[0].is_ascii_alphabetic()
            && normalized.as_bytes()[1] == b':')
}

impl SandboxSpec {
    pub fn checked(&self) -> Result<(), String> {
        for path in [&self.plugin, &self.data, &self.program] {
            if path.is_empty() || path.contains('\0') || path.contains('"') {
                return Err("a path the sandbox can't name".into());
            }
        }
        if is_filesystem_root(&self.plugin)
            || [&self.home, &self.config, &self.app_data]
                .iter()
                .any(|p| is_inside(p, &self.plugin))
        {
            return Err(
                "its folder takes in Ardia's data, its settings or your home folder".into(),
            );
        }
        let config_norm = normalize_path(&self.config);
        let app_data_norm = normalize_path(&self.app_data);
        let plugin_norm = normalize_path(&self.plugin);
        let plugins_root = format!("{config_norm}/plugins");
        let official_root = format!("{app_data_norm}/officialplugins");
        let official_root = if cfg!(windows) {
            official_root
        } else {
            format!("{app_data_norm}/OfficialPlugins")
        };
        let in_plugins = is_inside(&plugin_norm, &plugins_root) && plugin_norm != plugins_root;
        let in_official = is_inside(&plugin_norm, &official_root)
            && plugin_norm[official_root.len()..]
                .trim_start_matches('/')
                .split('/')
                .filter(|s| !s.is_empty())
                .count()
                == 2;
        if (is_inside(&self.plugin, &self.config) || is_inside(&self.plugin, &self.app_data))
            && !in_plugins
            && !in_official
        {
            return Err("its folder is in Ardia's data or config folder".into());
        }
        if !is_inside(&self.program, &self.plugin)
            && (is_inside(&self.program, &self.app_data) || is_inside(&self.program, &self.config))
        {
            return Err("its program is in Ardia's data or config folder".into());
        }
        if !is_inside(&self.data, &self.app_data) || is_inside(&self.app_data, &self.data) {
            return Err("its data folder is in the wrong place".into());
        }
        Ok(())
    }
}

pub fn resolved(path: &Path) -> Option<String> {
    let real = std::fs::canonicalize(path).ok()?;
    Some(strip_verbatim_str(&real.to_string_lossy()))
}

#[cfg(unix)]
fn runnable(meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.is_file() && meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn runnable(meta: &std::fs::Metadata) -> bool {
    meta.is_file()
}

pub fn host_binary() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(given) = std::env::var_os(HOST_ENV).filter(|v| !v.is_empty()) {
        candidates.push(PathBuf::from(given));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        for relative in platform::HOST_BINARY_CANDIDATES {
            candidates.push(dir.join(relative));
        }
    }
    candidates.into_iter().find_map(|c| {
        let real = strip_verbatim_path(std::fs::canonicalize(&c).ok()?);
        let meta = std::fs::metadata(&real).ok()?;
        runnable(&meta).then_some(real)
    })
}

fn is_bare_program_name(first: &str, windows: bool) -> bool {
    if first.is_empty()
        || first == "."
        || first == ".."
        || first.contains('/')
        || (windows && (first.contains('\\') || first.contains(':')))
    {
        return false;
    }
    let mut components = Path::new(first).components();
    matches!(components.next(), Some(std::path::Component::Normal(_)))
        && components.next().is_none()
}

fn is_batch_script(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
}

const INTERPRETED_EXTENSIONS: [&str; 15] = [
    "bat", "cmd", "ps1", "psm1", "psd1", "vbs", "vbe", "js", "jse", "wsf", "wsh", "hta", "msc",
    "py", "pyw",
];

fn needs_interpreter(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            INTERPRETED_EXTENSIONS
                .iter()
                .any(|known| ext.eq_ignore_ascii_case(known))
        })
}

fn pinned_relative(first: &str, windows: bool) -> String {
    if windows {
        first.replace('\\', "/")
    } else {
        first.to_owned()
    }
}

pub fn sidecar_in_plugin(first: &str) -> Option<PathBuf> {
    let local = !Path::new(first).is_absolute()
        && (first.contains('/') || (cfg!(windows) && first.contains('\\')));
    local.then(|| PathBuf::from(pinned_relative(first, cfg!(windows))))
}

pub fn sidecar_program(
    first: &str,
    folder: &Path,
    pinned: impl FnOnce(&str) -> Result<Option<PathBuf>, String>,
) -> Result<(String, String), String> {
    let local = !Path::new(first).is_absolute()
        && (first.contains('/') || (cfg!(windows) && first.contains('\\')));
    let checked = if local {
        pinned(&pinned_relative(first, cfg!(windows)))?
    } else {
        None
    };
    let launched = match &checked {
        Some(path) => path.to_string_lossy().into_owned(),
        None => local_program(first, folder).ok_or_else(|| {
            format!("{first} wasn't found, or isn't a program file inside the plugin's folder")
        })?,
    };
    if cfg!(windows) && needs_interpreter(&launched) {
        return Err(format!(
            "{first} is a script, and a sidecar has to be a program file. Name its interpreter first in sidecar.run, like [\"powershell.exe\", \"-File\", \"{first}\"]"
        ));
    }
    let program = match &checked {
        Some(_) => launched.clone(),
        None if local => folder.join(first).to_string_lossy().into_owned(),
        None => launched.clone(),
    };
    Ok((launched, program))
}

pub fn local_program(first: &str, plugin: &Path) -> Option<String> {
    found_program(first, plugin).filter(|program| !(cfg!(windows) && is_batch_script(program)))
}

fn found_program(first: &str, plugin: &Path) -> Option<String> {
    let as_path = Path::new(first);
    if as_path.is_absolute() {
        return resolved(as_path);
    }
    if cfg!(windows) && first.contains(':') {
        return None;
    }
    if first.contains('/') || (cfg!(windows) && first.contains('\\')) {
        let real = resolved(&plugin.join(first))?;
        let plugin_real =
            resolved(plugin).unwrap_or_else(|| strip_verbatim_str(&plugin.to_string_lossy()));
        return is_inside(&real, &plugin_real).then_some(real);
    }
    if !is_bare_program_name(first, cfg!(windows)) {
        return None;
    }
    #[cfg(unix)]
    {
        SEARCH_PATH.iter().find_map(|dir| {
            let candidate = Path::new(dir).join(first);
            let executable = std::fs::metadata(&candidate).is_ok_and(|m| runnable(&m));
            if executable {
                resolved(&candidate)
            } else {
                None
            }
        })
    }
    #[cfg(windows)]
    {
        let path_env = std::env::var_os("PATH")?;
        let extensions: Vec<String> = if as_path.extension().is_some() {
            vec![String::new()]
        } else {
            vec![".exe".into(), String::new()]
        };
        for dir in std::env::split_paths(&path_env) {
            for ext in &extensions {
                let candidate = dir.join(format!("{first}{ext}"));
                if std::fs::metadata(&candidate).is_ok_and(|m| runnable(&m)) {
                    return resolved(&candidate);
                }
            }
        }
        None
    }
}

#[derive(Clone, Debug)]
pub struct Launch {
    pub name: String,
    pub sandbox: SandboxSpec,
    pub launched: String,
    pub arguments: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    pub log: PathBuf,
    pub plugin_identity: Option<String>,
    pub plugin_folder: Option<Arc<std::fs::File>>,
    pub sidecar_in_plugin: Option<PathBuf>,
}

pub fn helper_environment(name: &str, data: &Path) -> Vec<(String, String)> {
    #[cfg(unix)]
    {
        vec![
            ("PATH".into(), SEARCH_PATH.join(":")),
            (
                "HOME".into(),
                data.join("home").to_string_lossy().into_owned(),
            ),
            (
                "TMPDIR".into(),
                format!("{}/", data.join("tmp").to_string_lossy()),
            ),
            ("LANG".into(), "en_US.UTF-8".into()),
            ("ARDIA_PLUGIN_NAME".into(), name.to_owned()),
            ("ARDIA_PLUGIN_FD".into(), CHANNEL_FD.to_string()),
            ("ARDIA_PLUGIN_PROTOCOL".into(), "1".into()),
        ]
    }
    #[cfg(windows)]
    {
        let home = data.join("home").to_string_lossy().into_owned();
        let tmp = data.join("tmp").to_string_lossy().into_owned();
        let mut env = vec![
            ("HOME".into(), home.clone()),
            ("USERPROFILE".into(), home),
            ("TEMP".into(), tmp.clone()),
            ("TMP".into(), tmp),
            ("ARDIA_PLUGIN_NAME".into(), name.to_owned()),
            ("ARDIA_PLUGIN_PROTOCOL".into(), "1".into()),
        ];
        for key in [
            "SYSTEMROOT",
            "SystemDrive",
            "ComSpec",
            "PATH",
            "LOCALAPPDATA",
        ] {
            if let Ok(value) = std::env::var(key)
                && !value.is_empty()
            {
                env.push((key.to_owned(), value));
            }
        }
        env
    }
}

#[derive(Default)]
struct Outbox {
    lines: std::collections::VecDeque<crate::counted::Counted<Vec<u8>>>,
    bytes: usize,
    closed: bool,
}

pub struct Running {
    pub pid: u32,
    outbox: Mutex<Outbox>,
    ready: Condvar,
    transport: platform::Transport,
    control: platform::Control,
}

impl Running {
    pub fn send(&self, line: &str) -> bool {
        if line.contains('\n') || line.contains('\r') {
            return false;
        }
        let mut outbox = self.outbox.lock();
        if outbox.closed {
            return false;
        }
        if outbox.bytes + line.len() + 1 > MAX_QUEUED_BYTES {
            drop(outbox);
            self.fail();
            return false;
        }
        let mut bytes = Vec::with_capacity(line.len() + 1);
        bytes.extend_from_slice(line.as_bytes());
        bytes.push(b'\n');
        outbox.bytes += bytes.len();
        outbox.lines.push_back(crate::counted::Counted::new(bytes));
        drop(outbox);
        self.ready.notify_one();
        true
    }

    pub fn close(&self) {
        self.stop_writing();
        self.transport.close();
    }

    fn refuse_oversized_line(&self) {
        log::warn!(
            "[plugins] pid {} sent a line over {} bytes, so its channel was closed and it was stopped",
            self.pid,
            MAX_INCOMING_LINE
        );
        self.close();
        self.terminate(STALLED_GRACE);
    }

    fn fail(&self) {
        log::warn!(
            "[plugins] pid {} stopped reading, so its channel was closed and it was stopped",
            self.pid
        );
        ardia_telemetry::counts::count("plugin_channels_stalled");
        self.close();
        self.terminate(STALLED_GRACE);
    }

    fn stop_writing(&self) {
        {
            let mut outbox = self.outbox.lock();
            outbox.closed = true;
            outbox.lines.clear();
            outbox.bytes = 0;
        }
        self.ready.notify_all();
    }

    fn write_queued(&self, writer: platform::Writer, deadline: Duration) {
        loop {
            let next = {
                let mut outbox = self.outbox.lock();
                while outbox.lines.is_empty() && !outbox.closed {
                    self.ready.wait(&mut outbox);
                }
                if outbox.closed {
                    return;
                }
                let Some(line) = outbox.lines.pop_front() else {
                    return;
                };
                outbox.bytes -= line.get().len();
                line
            };
            let _counting = next.enter();
            if !writer.write_within(next.get(), deadline) {
                if !self.outbox.lock().closed {
                    self.fail();
                }
                return;
            }
        }
    }

    pub fn terminate(&self, grace: Duration) {
        self.control.terminate(grace);
    }
}

#[cfg(any(target_os = "macos", windows))]
fn log_folder(path: &Path) -> std::io::Result<(super::beneath::Folder, &str)> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "no log name"))?;
    let parent = path
        .parent()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "no log folder"))?;
    Ok((super::beneath::Folder::open(parent)?, name))
}

#[cfg(any(target_os = "macos", windows))]
fn rotated_log(path: &Path) -> std::io::Result<std::fs::File> {
    let (folder, name) = log_folder(path)?;
    match folder.rename(name, &format!("{name}.1")) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    folder.append(name)
}

#[cfg(any(target_os = "macos", windows))]
struct LogSink {
    path: PathBuf,
    file: Option<std::fs::File>,
    written: u64,
}

#[cfg(any(target_os = "macos", windows))]
impl LogSink {
    fn open(path: &Path) -> std::io::Result<Self> {
        let (folder, name) = log_folder(path)?;
        let written = folder.regular_size(name)?.unwrap_or(0);
        let mut sink = Self {
            path: path.to_path_buf(),
            file: None,
            written,
        };
        if written > LOG_LIMIT {
            sink.rotate();
        } else {
            sink.file = Some(folder.append(name)?);
        }
        Ok(sink)
    }

    fn rotate(&mut self) -> bool {
        match rotated_log(&self.path) {
            Ok(file) => {
                self.file = Some(file);
                self.written = 0;
                true
            }
            Err(_) => {
                self.file = None;
                false
            }
        }
    }

    fn accept(&mut self, bytes: &[u8]) {
        use std::io::Write;
        let count = bytes.len() as u64;
        if self.written + count > LOG_LIMIT && !self.rotate() {
            return;
        }
        if self.file.is_none()
            && let Ok((folder, name)) = log_folder(&self.path)
            && let Ok(file) = folder.append(name)
        {
            self.written = file.metadata().map_or(self.written, |meta| meta.len());
            self.file = Some(file);
            if self.written + count > LOG_LIMIT && !self.rotate() {
                return;
            }
        }
        if let Some(file) = self.file.as_mut() {
            if file.write_all(bytes).is_ok() {
                self.written += count;
            } else {
                self.file = None;
            }
        }
    }
}

#[cfg(any(target_os = "macos", windows))]
pub(crate) fn bounded_log(path: &Path) -> std::io::Result<std::io::PipeWriter> {
    let sink = LogSink::open(path)?;
    let (reader, writer) = std::io::pipe()?;
    let carried = crate::counted::carried();
    std::thread::Builder::new()
        .name("plugin-log".into())
        .spawn(move || {
            let _counting = carried.enter();
            pump_log(reader, sink);
        })?;
    Ok(writer)
}

#[cfg(any(target_os = "macos", windows))]
fn pump_log(mut reader: std::io::PipeReader, mut sink: LogSink) {
    use std::io::Read;
    let mut chunk = vec![0u8; 64 << 10];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => return,
            Ok(count) => sink.accept(&chunk[..count]),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

#[cfg(test)]
thread_local! {
    pub(crate) static BEFORE_REFUSED_WATCHER: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

fn watcher_refused() -> bool {
    #[cfg(test)]
    if let Some(before) = BEFORE_REFUSED_WATCHER.with(|hook| hook.borrow_mut().take()) {
        before();
        return true;
    }
    false
}

#[cfg(test)]
thread_local! {
    pub(crate) static REFUSE_READER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn reader_refused() -> bool {
    #[cfg(test)]
    return REFUSE_READER.with(|refuse| refuse.replace(false));
    #[cfg(not(test))]
    false
}

pub fn spawn(
    launch: &Launch,
    publish: impl FnOnce(&Arc<Running>) -> bool,
    on_line: impl FnMut(String) + Send + 'static,
    on_exit: impl FnOnce(Option<i32>, Option<i32>) + Send + 'static,
) -> Result<Arc<Running>, String> {
    launch.sandbox.checked()?;
    let spawned = platform::launch(launch)?;
    let running = Arc::new(Running {
        pid: spawned.pid,
        outbox: Mutex::new(Outbox::default()),
        ready: Condvar::new(),
        transport: spawned.transport,
        control: spawned.control,
    });
    let published = publish(&running);
    if !published {
        running.close();
        running.terminate(Duration::ZERO);
    }
    let name = launch.name.clone();
    let watched = Arc::clone(&running);
    let waiter = spawned.waiter;
    let drained = Arc::new(ReaderDone::default());
    let exit_drained = Arc::clone(&drained);
    let startup = Arc::new(StartupGate::default());
    let exit_startup = Arc::clone(&startup);
    let watch = move || {
        let (code, signal) = waiter.wait();
        watched.stop_writing();
        exit_drained.wait(READER_DRAIN_GRACE);
        if exit_startup.started() {
            on_exit(code, signal);
        }
    };
    let watcher = if watcher_refused() {
        Err(std::io::Error::other("the watcher was refused"))
    } else {
        std::thread::Builder::new()
            .name(format!("plugin-{name}-wait"))
            .spawn(watch)
    };
    if let Err(e) = watcher {
        running.close();
        running.terminate(Duration::ZERO);
        return Err(format!("no watcher ({e})"));
    }
    if !published {
        drained.finish();
        startup.settle(true);
        return Ok(running);
    }
    let queued = Arc::clone(&running);
    let reading = Arc::clone(&running);
    let reader_drained = Arc::clone(&drained);
    let writer = spawned.writer;
    let reader = spawned.reader;
    let started = std::thread::Builder::new()
        .name(format!("plugin-{name}-writes"))
        .spawn(move || queued.write_queued(writer, WRITE_DEADLINE))
        .and_then(|_| {
            if reader_refused() {
                return Err(std::io::Error::other("the reader was refused"));
            }
            std::thread::Builder::new()
                .name(format!("plugin-{name}-lines"))
                .spawn(move || {
                    if reader.read_lines(on_line) == ReadEnd::Oversized {
                        reading.refuse_oversized_line();
                    }
                    reader_drained.finish();
                })
        });
    if let Err(e) = started {
        startup.settle(false);
        drained.finish();
        running.close();
        running.terminate(Duration::ZERO);
        return Err(format!("no reader ({e})"));
    }
    startup.settle(true);
    Ok(running)
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read};
    use std::os::unix::net::UnixStream;
    use std::process::{Child, Command};

    #[test]
    fn a_plugin_that_stops_reading_is_stopped_once_a_write_stalls() {
        use std::os::unix::process::CommandExt;
        let (ours, _theirs) = UnixStream::pair().unwrap();
        let mut child = Command::new("/bin/sleep")
            .arg("30")
            .process_group(0)
            .spawn()
            .unwrap();
        let pid = child.id();
        let running = Arc::new(Running {
            pid,
            outbox: Mutex::new(Outbox::default()),
            ready: Condvar::new(),
            transport: platform::Transport::new(ours.try_clone().unwrap()),
            control: platform::Control::new(pid),
        });
        let writer = Arc::clone(&running);
        let started = std::time::Instant::now();
        let thread = std::thread::spawn(move || {
            writer.write_queued(platform::Writer::new(ours), Duration::from_millis(300))
        });
        let line = "x".repeat(64 * 1024);
        while running.send(&line) && started.elapsed() < Duration::from_secs(5) {
            if running.outbox.lock().bytes > 8 << 20 {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        while !thread.is_finished() {
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "the writer never gave up"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(running.outbox.lock().closed);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            assert!(started.elapsed() < Duration::from_secs(10), "still running");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(!status.success());
        assert!(started.elapsed() < Duration::from_secs(8));
    }

    fn sleeping_helper() -> (Child, Arc<Running>, UnixStream, UnixStream) {
        use std::os::unix::process::CommandExt;
        let (ours, theirs) = UnixStream::pair().unwrap();
        let child = Command::new("/bin/sleep")
            .arg("30")
            .process_group(0)
            .spawn()
            .unwrap();
        let pid = child.id();
        let running = Arc::new(Running {
            pid,
            outbox: Mutex::new(Outbox::default()),
            ready: Condvar::new(),
            transport: platform::Transport::new(ours.try_clone().unwrap()),
            control: platform::Control::new(pid),
        });
        (child, running, ours, theirs)
    }

    fn stopped_within(child: &mut Child, limit: Duration) -> bool {
        let started = std::time::Instant::now();
        while started.elapsed() < limit {
            if child.try_wait().unwrap().is_some() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = child.kill();
        false
    }

    #[test]
    fn a_plugin_whose_channel_breaks_is_stopped() {
        let (mut child, running, ours, theirs) = sleeping_helper();
        let channel = ours.try_clone().unwrap();
        let writer = Arc::clone(&running);
        let thread = std::thread::spawn(move || {
            writer.write_queued(platform::Writer::new(ours), Duration::from_secs(5))
        });
        assert!(running.send("{}"));
        let mut first = String::new();
        BufReader::new(&theirs).read_line(&mut first).unwrap();
        assert_eq!(first, "{}\n");
        let _held_by_a_forked_child = theirs;
        channel.shutdown(std::net::Shutdown::Write).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        assert!(running.send("{}"));
        assert!(stopped_within(&mut child, Duration::from_secs(4)));
        assert!(running.outbox.lock().closed);
        thread.join().unwrap();
    }

    #[test]
    fn a_line_read_a_trickle_at_a_time_still_meets_its_deadline() {
        let (mut child, running, ours, mut theirs) = sleeping_helper();
        let reading = std::thread::spawn(move || {
            let mut chunk = [0u8; 512];
            let started = std::time::Instant::now();
            while started.elapsed() < Duration::from_secs(8) {
                if matches!(theirs.read(&mut chunk), Ok(0) | Err(_)) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(40));
            }
        });
        let writer = Arc::clone(&running);
        let thread = std::thread::spawn(move || {
            writer.write_queued(platform::Writer::new(ours), Duration::from_millis(400))
        });
        assert!(running.send(&"x".repeat(4 << 20)));
        assert!(stopped_within(&mut child, Duration::from_secs(4)));
        assert!(running.outbox.lock().closed);
        thread.join().unwrap();
        reading.join().unwrap();
    }

    fn spec(plugin: &str, program: &str) -> SandboxSpec {
        SandboxSpec {
            home: "/Users/me".into(),
            app_data: "/Users/me/Library/Ardia".into(),
            config: "/Users/me/.config/ardia".into(),
            plugin: plugin.into(),
            data: "/Users/me/Library/Ardia/PluginData/notes".into(),
            program: program.into(),
            network: false,
            kind: Kind::Program,
        }
    }

    #[test]
    fn profiles_stay_offline_unless_asked() {
        let offline = profile(false, Kind::Script);
        assert!(offline.starts_with("(version 1)\n(deny default)"));
        assert!(!offline.contains("network-outbound"));
        assert!(offline.ends_with("(allow process-exec (literal (param \"PROGRAM\")))"));
        assert!(profile(true, Kind::Program).contains("(allow network-outbound (remote ip))"));
    }

    #[test]
    fn sandboxes_refuse_folders_in_ardias_data_and_name_the_path_chain() {
        let ok = spec("/Users/me/.config/ardia/plugins/notes", "/usr/bin/python3");
        let args = ok.arguments().unwrap();
        assert_eq!(args[0], "-p");
        assert!(args.contains(&"PLUGIN=/Users/me/.config/ardia/plugins/notes".to_owned()));
        assert!(args.contains(&"INSTALL=/usr/bin/python3".to_owned()));
        assert!(args.iter().any(|a| a == "PATH_UP_0=/Users/me"));
        assert!(
            spec("/Users/me/Library/Ardia/Scratch", "/usr/bin/x")
                .checked()
                .is_err()
        );
        assert!(spec("/Users", "/usr/bin/x").checked().is_err());
        assert!(
            spec(
                "/Users/me/.config/ardia/plugins/notes",
                "/Users/me/Library/Ardia/x"
            )
            .checked()
            .is_err()
        );
        let official = spec(
            "/Users/me/Library/Ardia/OfficialPlugins/cli/abc",
            "/usr/bin/x",
        );
        assert!(official.checked().is_ok());
    }

    #[test]
    fn the_log_refuses_links_and_special_files_in_the_data_folder() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        let target = dir.path().join("outside.txt");
        std::fs::write(&target, "kept").unwrap();
        std::os::unix::fs::symlink(&target, data.join("plugin.log")).unwrap();
        assert!(LogSink::open(&data.join("plugin.log")).is_err());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "kept");
        std::fs::remove_file(data.join("plugin.log")).unwrap();
        std::fs::create_dir(data.join("plugin.log")).unwrap();
        assert!(LogSink::open(&data.join("plugin.log")).is_err());
        std::fs::remove_dir(data.join("plugin.log")).unwrap();
        let fifo = std::ffi::CString::new(data.join("plugin.log").to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        assert!(LogSink::open(&data.join("plugin.log")).is_err());
        std::fs::remove_file(data.join("plugin.log")).unwrap();
        let linked = dir.path().join("linked");
        std::os::unix::fs::symlink(&data, &linked).unwrap();
        assert!(LogSink::open(&linked.join("plugin.log")).is_err());
        let mut log = LogSink::open(&data.join("plugin.log")).unwrap();
        log.accept(b"line\n");
        assert_eq!(
            std::fs::read_to_string(data.join("plugin.log")).unwrap(),
            "line\n"
        );
    }

    #[test]
    fn a_log_that_cant_be_rotated_drops_output_until_it_can() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        let log = data.join("plugin.log");
        std::fs::write(&log, vec![b'a'; LOG_LIMIT as usize]).unwrap();
        let blocked = data.join("plugin.log.1");
        std::fs::create_dir(&blocked).unwrap();
        std::fs::write(blocked.join("kept"), "kept").unwrap();
        let mut sink = LogSink::open(&log).unwrap();
        sink.accept(b"dropped while the rename fails\n");
        sink.accept(b"still dropped\n");
        assert_eq!(std::fs::metadata(&log).unwrap().len(), LOG_LIMIT);
        std::fs::remove_dir_all(&blocked).unwrap();
        sink.accept(b"kept\n");
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "kept\n");
        assert_eq!(std::fs::metadata(&blocked).unwrap().len(), LOG_LIMIT);
    }

    #[test]
    fn an_oversized_log_that_cant_be_rotated_still_lets_the_helper_start() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        let log = data.join("plugin.log");
        std::fs::write(&log, vec![b'a'; LOG_LIMIT as usize + 1]).unwrap();
        let blocked = data.join("plugin.log.1");
        std::fs::create_dir(&blocked).unwrap();
        std::fs::write(blocked.join("kept"), "kept").unwrap();
        let mut sink = LogSink::open(&log).unwrap();
        assert!(sink.file.is_none());
        sink.accept(b"dropped\n");
        assert_eq!(std::fs::metadata(&log).unwrap().len(), LOG_LIMIT + 1);
        std::fs::remove_dir_all(&blocked).unwrap();
        sink.accept(b"kept\n");
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "kept\n");
    }

    fn helper(dir: &Path, script: &str) -> Launch {
        let plugin = dir.join("cfg/plugins/echo");
        std::fs::create_dir_all(&plugin).unwrap();
        let data = dir.join("data/PluginData/echo");
        std::fs::create_dir_all(data.join("tmp")).unwrap();
        let real = |p: &Path| resolved(p).unwrap();
        Launch {
            name: "echo".into(),
            sandbox: SandboxSpec {
                home: real(dir),
                app_data: real(&dir.join("data")),
                config: real(&dir.join("cfg")),
                plugin: real(&plugin),
                data: real(&data),
                program: "/bin/sh".into(),
                network: false,
                kind: Kind::Program,
            },
            launched: "/bin/sh".into(),
            arguments: vec!["-c".into(), script.into()],
            cwd: plugin.clone(),
            env: helper_environment("echo", &data),
            log: data.join("plugin.log"),
            plugin_identity: None,
            plugin_folder: None,
            sidecar_in_plugin: None,
        }
    }

    #[test]
    fn a_spawned_helper_talks_over_fd_3() {
        let dir = tempfile::tempdir().unwrap();
        let launch = helper(
            dir.path(),
            "echo '{\"id\":1,\"method\":\"hello\"}' >&3; read line <&3; echo \"$line\" >&3",
        );
        let (lines, received) = std::sync::mpsc::channel();
        let (exits, exited) = std::sync::mpsc::channel();
        let running = spawn(
            &launch,
            |_| true,
            move |line| {
                let _ = lines.send(line);
            },
            move |code, _| {
                let _ = exits.send(code);
            },
        )
        .unwrap();
        let first = received.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(first, "{\"id\":1,\"method\":\"hello\"}");
        assert!(running.send("{\"id\":1,\"result\":{}}"));
        assert_eq!(
            received.recv_timeout(Duration::from_secs(10)).unwrap(),
            "{\"id\":1,\"result\":{}}"
        );
        assert_eq!(
            exited.recv_timeout(Duration::from_secs(10)).unwrap(),
            Some(0)
        );
    }

    #[test]
    fn a_helper_whose_reader_cant_start_is_never_reported_as_exited() {
        let dir = tempfile::tempdir().unwrap();
        let launch = helper(dir.path(), "sleep 30");
        let (exits, exited) = std::sync::mpsc::channel();
        REFUSE_READER.with(|refuse| refuse.set(true));
        let refused = spawn(
            &launch,
            |_| true,
            |_| {},
            move |code, signal| {
                let _ = exits.send((code, signal));
            },
        );
        assert!(refused.is_err_and(|reason| reason.contains("no reader")));
        assert_eq!(
            exited.recv_timeout(Duration::from_secs(10)),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
        );
    }

    #[test]
    fn a_fast_helper_is_published_before_its_first_line_or_its_exit() {
        let dir = tempfile::tempdir().unwrap();
        let launch = helper(
            dir.path(),
            "echo '{\"id\":1,\"method\":\"hello\"}' >&3; exit 4",
        );
        let published = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (seen, saw) = std::sync::mpsc::channel();
        let (on_line, on_exit) = (published.clone(), published.clone());
        let exit_seen = seen.clone();
        spawn(
            &launch,
            |_| {
                std::thread::sleep(Duration::from_millis(500));
                published.store(true, std::sync::atomic::Ordering::SeqCst);
                true
            },
            move |line| {
                let _ = seen.send((line, on_line.load(std::sync::atomic::Ordering::SeqCst)));
            },
            move |code, _| {
                let _ = exit_seen.send((
                    format!("exit {code:?}"),
                    on_exit.load(std::sync::atomic::Ordering::SeqCst),
                ));
            },
        )
        .unwrap();
        let mut got = vec![
            saw.recv_timeout(Duration::from_secs(10)).unwrap(),
            saw.recv_timeout(Duration::from_secs(10)).unwrap(),
        ];
        got.sort();
        assert_eq!(
            got,
            vec![
                ("exit Some(4)".to_owned(), true),
                ("{\"id\":1,\"method\":\"hello\"}".to_owned(), true),
            ]
        );
    }

    #[test]
    fn a_helper_that_floods_stderr_keeps_its_log_bounded_while_it_runs() {
        let dir = tempfile::tempdir().unwrap();
        let launch = helper(
            dir.path(),
            "head -c 9000000 /dev/zero | tr '\\0' y >&2; echo '{\"id\":1,\"method\":\"done\"}' >&3; sleep 1",
        );
        let log = launch.log.clone();
        let (lines, received) = std::sync::mpsc::channel();
        let (exits, exited) = std::sync::mpsc::channel();
        spawn(
            &launch,
            |_| true,
            move |line| {
                let _ = lines.send(line);
            },
            move |code, _| {
                let _ = exits.send(code);
            },
        )
        .unwrap();
        received.recv_timeout(Duration::from_secs(30)).unwrap();
        let size = std::fs::metadata(&log).unwrap().len();
        assert!(
            size <= LOG_LIMIT,
            "plugin.log grew to {size} bytes while the helper ran"
        );
        assert_eq!(
            exited.recv_timeout(Duration::from_secs(10)).unwrap(),
            Some(0)
        );
        let rotated = log.with_file_name("plugin.log.1");
        assert!(std::fs::metadata(&rotated).unwrap().len() <= LOG_LIMIT);
    }

    #[test]
    fn a_result_written_just_before_exit_is_delivered_before_the_exit() {
        let dir = tempfile::tempdir().unwrap();
        let launch = helper(dir.path(), "echo '{\"id\":1,\"result\":{}}' >&3; exit 0");
        let (events, seen) = std::sync::mpsc::channel();
        let exit_events = events.clone();
        spawn(
            &launch,
            |_| {
                std::thread::sleep(Duration::from_millis(500));
                true
            },
            move |line| {
                let _ = events.send(format!("line {line}"));
            },
            move |code, _| {
                let _ = exit_events.send(format!("exit {code:?}"));
            },
        )
        .unwrap();
        let first = seen.recv_timeout(Duration::from_secs(10)).unwrap();
        let second = seen.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(first, "line {\"id\":1,\"result\":{}}");
        assert_eq!(second, "exit Some(0)");
    }

    #[test]
    fn a_helper_that_sends_an_oversized_line_is_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let launch = helper(
            dir.path(),
            "head -c 34000000 /dev/zero | tr '\\0' x >&3; sleep 60",
        );
        let (exits, exited) = std::sync::mpsc::channel();
        spawn(
            &launch,
            |_| true,
            |_| {},
            move |code, signal| {
                let _ = exits.send((code, signal));
            },
        )
        .unwrap();
        let (code, signal) = exited
            .recv_timeout(Duration::from_secs(30))
            .expect("the run stops instead of waiting on a reader that gave up");
        assert!(code != Some(0) || signal.is_some(), "{code:?} {signal:?}");
    }

    #[test]
    fn a_line_written_just_before_exit_survives_while_a_child_still_holds_the_channel() {
        let dir = tempfile::tempdir().unwrap();
        let launch = helper(
            dir.path(),
            r#"perl -MPOSIX -e 'defined(POSIX::setsid()) or exit 1; open(my $channel, ">&=", 3) or exit 2; open(my $marker, ">", "$ENV{TMPDIR}detached") or exit 3; print $marker "held"; close $marker; sleep 3' & tries=0; while [ ! -s "${TMPDIR}detached" ] && [ "$tries" -lt 200 ]; do sleep 0.05; tries=$((tries + 1)); done; echo '{"id":1,"method":"last"}' >&3; exit 0"#,
        );
        let (lines, received) = std::sync::mpsc::channel();
        let (exits, exited) = std::sync::mpsc::channel();
        spawn(
            &launch,
            |_| {
                std::thread::sleep(Duration::from_millis(500));
                true
            },
            move |line| {
                let _ = lines.send(line);
            },
            move |code, _| {
                let _ = exits.send(code);
            },
        )
        .unwrap();
        assert_eq!(
            exited.recv_timeout(Duration::from_secs(10)).unwrap(),
            Some(0)
        );
        assert_eq!(
            received.recv_timeout(Duration::from_secs(10)).unwrap(),
            "{\"id\":1,\"method\":\"last\"}"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("data/PluginData/echo/tmp/detached")).unwrap(),
            "held",
            "the child detached and held the channel before the leader exited"
        );
    }

    #[test]
    fn a_helper_that_stops_reading_never_blocks_the_sender() {
        let dir = tempfile::tempdir().unwrap();
        let launch = helper(dir.path(), "sleep 30");
        let running = spawn(&launch, |_| true, |_| {}, |_, _| {}).unwrap();
        let sender = Arc::clone(&running);
        let (done, finished) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let line = "x".repeat(1 << 20);
            let refused = (0..64).filter(|_| !sender.send(&line)).count();
            let _ = done.send(refused);
        });
        let refused = finished
            .recv_timeout(Duration::from_secs(10))
            .expect("sending to a stuck plugin blocked");
        assert!(refused > 0);
        assert!(!running.send("{}"));
        running.terminate(Duration::ZERO);
    }
}

#[cfg(test)]
mod portable_tests {
    use super::*;

    #[test]
    fn a_windows_relative_sidecar_is_looked_up_with_the_pinned_separator() {
        assert_eq!(pinned_relative(r"bin\helper.exe", true), "bin/helper.exe");
        assert_eq!(pinned_relative("bin/helper.exe", true), "bin/helper.exe");
        assert_eq!(pinned_relative(r"bin\helper", false), r"bin\helper");
    }

    #[cfg(windows)]
    #[test]
    fn a_windows_official_sidecar_named_with_backslashes_resolves_its_pinned_file() {
        let dir = tempfile::tempdir().unwrap();
        let plugin = dir.path().join("plugin");
        std::fs::create_dir_all(&plugin).unwrap();
        let verified = dir.path().join("verified").join("bin").join("helper.exe");
        let mut asked = String::new();
        let (launched, _) = sidecar_program(r"bin\helper.exe", &plugin, |relative| {
            asked = relative.to_owned();
            Ok(Some(verified.clone()))
        })
        .unwrap();
        assert_eq!(asked, "bin/helper.exe");
        assert_eq!(launched, verified.to_string_lossy());
    }

    #[test]
    fn batch_scripts_are_recognised_whatever_their_case() {
        assert!(is_batch_script(r"C:\tools\helper.cmd"));
        assert!(is_batch_script(r"C:\tools\HELPER.BAT"));
        assert!(!is_batch_script(r"C:\tools\helper.exe"));
        assert!(!is_batch_script(r"C:\tools\helper.cmd.exe"));
        assert!(!is_batch_script("/usr/bin/batch"));
    }

    #[test]
    fn interpreter_only_files_are_recognised_whatever_their_case() {
        for script in [
            r"C:\tools\helper.ps1",
            r"C:\tools\HELPER.VBS",
            r"C:\tools\helper.Js",
            r"C:\tools\helper.wsf",
            r"C:\tools\helper.CMD",
            r"C:\tools\helper.py",
        ] {
            assert!(needs_interpreter(script), "{script}");
        }
        for program in [
            r"C:\tools\helper.exe",
            r"C:\tools\helper.ps1.exe",
            r"C:\tools\helper",
            "/usr/bin/ps1",
        ] {
            assert!(!needs_interpreter(program), "{program}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_powershell_sidecar_is_refused_before_anything_is_granted() {
        let dir = tempfile::tempdir().unwrap();
        let plugin = dir.path().join("plugin");
        std::fs::create_dir_all(plugin.join("bin")).unwrap();
        std::fs::write(plugin.join("bin").join("helper.PS1"), "Write-Output hi\r\n").unwrap();
        let refused = sidecar_program(r"bin\helper.PS1", &plugin, |_| Ok(None)).unwrap_err();
        assert!(refused.contains("powershell.exe"), "{refused}");
        let verified = dir.path().join("verified").join("helper.vbs");
        assert!(
            sidecar_program("bin/helper.vbs", &plugin, |_| Ok(Some(verified.clone()))).is_err()
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_verified_official_batch_script_is_refused_like_any_other() {
        let dir = tempfile::tempdir().unwrap();
        let plugin = dir.path().join("plugin");
        std::fs::create_dir_all(&plugin).unwrap();
        let verified = dir.path().join("verified").join("helper.cmd");
        let refused = sidecar_program(r".\helper.cmd", &plugin, |_| Ok(Some(verified.clone())));
        assert!(refused.is_err(), "{refused:?}");
        let program = dir.path().join("verified").join("helper.exe");
        let (launched, recorded) =
            sidecar_program(r".\helper.exe", &plugin, |_| Ok(Some(program.clone()))).unwrap();
        assert_eq!(launched, program.to_string_lossy());
        assert_eq!(recorded, launched);
    }

    #[cfg(windows)]
    #[test]
    fn windows_never_resolves_a_batch_script_as_a_sidecar() {
        let dir = tempfile::tempdir().unwrap();
        let plugin = dir.path().join("plugin");
        std::fs::create_dir_all(&plugin).unwrap();
        std::fs::write(plugin.join("helper.cmd"), "@echo off\r\n").unwrap();
        std::fs::write(plugin.join("helper.exe"), b"MZ").unwrap();
        let script = plugin.join("helper.cmd");
        assert_eq!(local_program(&script.to_string_lossy(), &plugin), None);
        assert_eq!(local_program("helper.cmd", &plugin), None);
        assert_eq!(local_program(r".\helper.cmd", &plugin), None);
        assert!(local_program(r".\helper.exe", &plugin).is_some());
    }

    #[cfg(unix)]
    #[test]
    fn a_backslash_is_an_ordinary_file_name_character_on_unix() {
        assert_eq!(
            normalize_path("/home/u/.config/ardia/plugins\\x"),
            "/home/u/.config/ardia/plugins\\x"
        );
        assert!(!is_inside(
            "/home/u/.config/ardia/plugins\\x",
            "/home/u/.config/ardia/plugins"
        ));
        let ok = SandboxSpec {
            home: "/home/u".into(),
            app_data: "/home/u/.local/share/ardia".into(),
            config: "/home/u/.config/ardia".into(),
            plugin: "/home/u/.config/ardia/plugins/notes".into(),
            data: "/home/u/.local/share/ardia/PluginData/notes".into(),
            program: "/usr/lib/ardia/ardia-plugin-host".into(),
            network: false,
            kind: Kind::Script,
        };
        assert!(ok.checked().is_ok());
        let beside_plugins = SandboxSpec {
            plugin: "/home/u/.config/ardia/plugins\\notes".into(),
            ..ok.clone()
        };
        assert!(beside_plugins.checked().is_err());
        let in_app = SandboxSpec {
            plugin: "/home/u/.local/share/ardia/Scratch".into(),
            ..ok
        };
        assert!(in_app.checked().is_err());
    }

    #[cfg(windows)]
    #[test]
    fn sandbox_spec_validation_works_across_path_styles() {
        let ok = SandboxSpec {
            home: r"C:\Users\me".into(),
            app_data: r"C:\Users\me\AppData\Local\Ardia".into(),
            config: r"C:\Users\me\.config\ardia".into(),
            plugin: r"C:\Users\me\.config\ardia\plugins\notes".into(),
            data: r"C:\Users\me\AppData\Local\Ardia\PluginData\notes".into(),
            program: r"C:\Program Files\Ardia\ardia-plugin-host.exe".into(),
            network: false,
            kind: Kind::Script,
        };
        assert!(ok.checked().is_ok());
        let bad_root = SandboxSpec {
            plugin: r"C:\".into(),
            ..ok.clone()
        };
        assert!(bad_root.checked().is_err());
        let bad_in_app = SandboxSpec {
            plugin: r"C:\Users\me\AppData\Local\Ardia\Scratch".into(),
            ..ok
        };
        assert!(bad_in_app.checked().is_err());
    }

    #[cfg(windows)]
    #[test]
    fn win32_verbatim_and_unc_paths_normalize_consistently() {
        assert_eq!(
            strip_win32_verbatim(r"\\?\C:\Users\me\plugin"),
            r"C:\Users\me\plugin"
        );
        assert_eq!(
            strip_win32_verbatim(r"\\?\UNC\server\share\plugin"),
            r"\\server\share\plugin"
        );
        assert_eq!(
            normalize_path(r"\\?\UNC\server\share\plugin\"),
            normalize_path(r"\\server\share\plugin")
        );
        assert!(is_inside(
            r"\\?\UNC\server\share\plugin\main.js",
            r"\\server\share\plugin"
        ));
    }

    #[test]
    fn bare_program_name_rejects_drive_relative_and_traversal_names() {
        assert!(is_bare_program_name("node", true));
        assert!(is_bare_program_name("node.exe", true));
        assert!(!is_bare_program_name("D:tool", true));
        assert!(!is_bare_program_name("C:tool.exe", true));
        assert!(!is_bare_program_name("tool:ads", true));
        assert!(!is_bare_program_name(".", true));
        assert!(!is_bare_program_name("..", true));
        assert!(!is_bare_program_name("", true));
        assert!(!is_bare_program_name(r"sub\tool", true));
        assert!(!is_bare_program_name("sub/tool", false));
    }
}
