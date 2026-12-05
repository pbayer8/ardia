use std::path::{Path, PathBuf};

use serde_json::Value;

use super::programs::LEASES;

pub const KNOWN_ROOTS: [&str; 3] = [
    "Library/Application Support/Ardia/CLI",
    "AppData/Local/Ardia/CLI",
    ".local/share/ardia/cli",
];
pub const LOCK: &str = ".lock";
pub const CLI_HOME_KEY: &str = "cliHome";
const MAX_COMPONENT: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegacySpec {
    pub program: String,
    pub root: String,
    pub current: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegacyInstall {
    pub owner: String,
    pub program: String,
    pub base: PathBuf,
    pub relative: String,
    pub current: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Adoption {
    #[default]
    None,
    Adopted,
    Already,
    Failed,
    Busy,
}

pub fn is_component(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= MAX_COMPONENT
        && text != "."
        && text != ".."
        && !text.contains('/')
        && !text.contains('\\')
        && !text.contains('\0')
}

pub fn is_known_root(root: &str) -> bool {
    KNOWN_ROOTS.contains(&root) && root.split('/').all(is_component)
}

pub fn parse_spec(value: &Value, reserved: &[String]) -> Option<LegacySpec> {
    let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
    let spec = LegacySpec {
        program: text("program")?,
        root: text("root")?,
        current: text("current")?,
    };
    (reserved.contains(&spec.program) && is_known_root(&spec.root) && is_component(&spec.current))
        .then_some(spec)
}

pub fn is_legacy_version(name: &str) -> bool {
    if !is_component(name) {
        return false;
    }
    let name = name.strip_suffix(".partial").unwrap_or(name);
    let (core, pre) = match name.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (name, None),
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let numbers: Vec<&str> = core.split('.').collect();
    let core_ok = numbers.len() == 3 && numbers.iter().all(|n| digits(n));
    let pre_ok = pre.is_none_or(|pre| {
        pre.split_once('.').is_some_and(|(word, n)| {
            !word.is_empty() && word.bytes().all(|b| b.is_ascii_lowercase()) && digits(n)
        })
    });
    core_ok && pre_ok
}

impl LegacyInstall {
    pub fn folder(&self) -> PathBuf {
        if self.relative.is_empty() {
            self.base.clone()
        } else {
            self.base.join(&self.relative)
        }
    }

    pub fn launcher(&self) -> PathBuf {
        self.folder()
            .join(&self.current)
            .join("bin")
            .join(&self.program)
    }
}

pub fn resolve(
    owner: &str,
    spec: &LegacySpec,
    home: Option<&Path>,
    isolated: bool,
    cli_home: Option<&str>,
) -> Option<LegacyInstall> {
    let (base, relative) = if isolated {
        let base = PathBuf::from(cli_home?);
        (base.is_absolute().then_some(base)?, String::new())
    } else {
        let xdg_data_home = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from);
        legacy_root_for(std::env::consts::OS, home, xdg_data_home.as_deref())?
    };
    Some(LegacyInstall {
        owner: owner.to_owned(),
        program: spec.program.clone(),
        base,
        relative,
        current: spec.current.clone(),
    })
}

pub fn legacy_root_for(
    os: &str,
    home: Option<&Path>,
    xdg_data_home: Option<&Path>,
) -> Option<(PathBuf, String)> {
    match os {
        "macos" => Some((home?.to_path_buf(), KNOWN_ROOTS[0].to_owned())),
        "windows" => Some((home?.to_path_buf(), KNOWN_ROOTS[1].to_owned())),
        _ => match xdg_data_home.filter(|path| path.is_absolute()) {
            Some(data_home) => Some((data_home.to_path_buf(), "ardia/cli".to_owned())),
            None => Some((home?.to_path_buf(), KNOWN_ROOTS[2].to_owned())),
        },
    }
}

fn rand_tag() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..8].to_owned()
}

enum LockState {
    Acquired(os::Lock),
    Busy(Option<os::Lock>),
    Failed(Option<os::Lock>),
}

pub struct Held {
    root: Option<os::Root>,
    lock: Option<os::Lock>,
    pub outcome: Adoption,
}

impl Held {
    pub fn held(&self) -> bool {
        self.lock.is_some() && matches!(self.outcome, Adoption::Adopted | Adoption::Already)
    }
}

pub fn installed(entry: &LegacyInstall) -> bool {
    let Some(root) = os::open_root(entry) else {
        return false;
    };
    os::read_pointer(&root, &entry.current).is_some_and(|target| {
        is_legacy_version(&target) && os::has_owned_launcher(&root, &target, &entry.program)
    })
}

fn same_pointer(target: &str, managed: &Path) -> bool {
    if cfg!(windows) {
        super::process::normalize_path(target)
            == super::process::normalize_path(&managed.to_string_lossy())
    } else {
        Path::new(target) == managed
    }
}

#[cfg(any(all(unix, not(target_os = "macos")), test))]
fn linux_stat_alive(pid_stat: &str) -> bool {
    let Some(after_comm) = pid_stat.rfind(')').and_then(|at| at.checked_add(1)) else {
        return false;
    };
    pid_stat
        .get(after_comm..)
        .and_then(|rest| rest.split_ascii_whitespace().next())
        .is_some_and(|state| !matches!(state, "Z" | "X"))
}

pub fn lock(entry: &LegacyInstall, managed: &Path) -> Held {
    let Some(root) = os::open_root(entry) else {
        return Held {
            root: None,
            lock: None,
            outcome: Adoption::None,
        };
    };
    let lock = match os::lock_exclusive(&root) {
        LockState::Acquired(lock) => lock,
        LockState::Busy(lock) => {
            return Held {
                root: None,
                lock,
                outcome: Adoption::Busy,
            };
        }
        LockState::Failed(lock) => {
            return Held {
                root: None,
                lock,
                outcome: Adoption::Failed,
            };
        }
    };
    let outcome = match os::read_pointer(&root, &entry.current) {
        None => Adoption::None,
        Some(target) if same_pointer(&target, managed) => Adoption::Already,
        Some(target)
            if is_legacy_version(&target)
                && os::has_owned_launcher(&root, &target, &entry.program) =>
        {
            Adoption::Adopted
        }
        Some(_) => Adoption::None,
    };
    Held {
        root: Some(root),
        lock: Some(lock),
        outcome,
    }
}

pub fn adopt_locked(held: &Held, entry: &LegacyInstall, managed: &Path) -> Adoption {
    let Some(root) = held.root.as_ref().filter(|_| held.held()) else {
        return Adoption::Failed;
    };
    let Some(target) = os::read_pointer(root, &entry.current) else {
        return Adoption::Failed;
    };
    let mut outcome = Adoption::Already;
    if !same_pointer(&target, managed) {
        if !is_legacy_version(&target) || !os::has_owned_launcher(root, &target, &entry.program) {
            return Adoption::Failed;
        }
        if !os::swap_pointer(root, &entry.current, managed)
            || !os::read_pointer(root, &entry.current)
                .as_deref()
                .is_some_and(|after| same_pointer(after, managed))
        {
            return Adoption::Failed;
        }
        outcome = Adoption::Adopted;
    }
    for name in os::list_entries(root)
        .into_iter()
        .filter(|n| is_legacy_version(n))
    {
        if !os::has_owned_launcher(root, &name, &entry.program) || os::is_leased(root, &name) {
            continue;
        }
        os::trash_version(root, &name);
    }
    outcome
}

#[cfg(unix)]
mod os {
    use std::ffi::{CStr, CString};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    use super::{LEASES, LOCK, LegacyInstall, LockState, is_component, rand_tag};

    pub(super) type Root = OwnedFd;
    pub(super) type Lock = OwnedFd;
    const SHARED_LOCK_GRACE: std::time::Duration = std::time::Duration::from_millis(500);

    fn c_name(name: &str) -> Option<CString> {
        CString::new(name).ok()
    }

    fn open_dir_at(parent: RawFd, name: &str, follow: bool) -> Option<OwnedFd> {
        let name = c_name(name)?;
        let mut flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC;
        if !follow {
            flags |= libc::O_NOFOLLOW;
        }
        let fd = unsafe { libc::openat(parent, name.as_ptr(), flags) };
        (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd) })
    }

    fn stat_fd(fd: RawFd) -> Option<libc::stat> {
        let mut info: libc::stat = unsafe { std::mem::zeroed() };
        (unsafe { libc::fstat(fd, &mut info) } == 0).then_some(info)
    }

    fn stat_at(dir: RawFd, name: &str) -> Option<libc::stat> {
        let name = c_name(name)?;
        let mut info: libc::stat = unsafe { std::mem::zeroed() };
        (unsafe { libc::fstatat(dir, name.as_ptr(), &mut info, libc::AT_SYMLINK_NOFOLLOW) } == 0)
            .then_some(info)
    }

    fn is_type(info: &libc::stat, kind: libc::mode_t) -> bool {
        info.st_mode & libc::S_IFMT == kind
    }

    fn owned_folder_at(parent: RawFd, name: &str) -> Option<OwnedFd> {
        let fd = open_dir_at(parent, name, false)?;
        let info = stat_fd(fd.as_raw_fd())?;
        (is_type(&info, libc::S_IFDIR) && info.st_uid == unsafe { libc::geteuid() }).then_some(fd)
    }

    fn open_path(path: &Path) -> Option<OwnedFd> {
        let path = CString::new(path.as_os_str().as_bytes()).ok()?;
        let fd = unsafe {
            libc::open(
                path.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
            )
        };
        (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd) })
    }

    pub(super) fn open_root(entry: &LegacyInstall) -> Option<Root> {
        if !entry.base.is_absolute() {
            return None;
        }
        if entry.relative.is_empty() {
            let parent = open_path(entry.base.parent()?)?;
            let name = entry.base.file_name()?.to_str()?;
            return owned_folder_at(parent.as_raw_fd(), name);
        }
        let mut fd = open_path(&entry.base)?;
        for part in entry.relative.split('/') {
            if !is_component(part) {
                return None;
            }
            fd = owned_folder_at(fd.as_raw_fd(), part)?;
        }
        Some(fd)
    }

    pub(super) fn lock_exclusive(root: &Root) -> LockState {
        let Some(name) = c_name(LOCK) else {
            return LockState::Failed(None);
        };
        let fd = unsafe {
            libc::openat(
                root.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDWR | libc::O_CREAT | libc::O_CLOEXEC | libc::O_NOFOLLOW,
                0o644 as libc::c_uint,
            )
        };
        if fd < 0 {
            return LockState::Failed(None);
        }
        let lock = unsafe { OwnedFd::from_raw_fd(fd) };
        let owned = stat_fd(fd).is_some_and(|info| {
            is_type(&info, libc::S_IFREG) && info.st_uid == unsafe { libc::geteuid() }
        });
        if !owned {
            return LockState::Failed(Some(lock));
        }
        let waiting_until = std::time::Instant::now() + SHARED_LOCK_GRACE;
        loop {
            if unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                return LockState::Acquired(lock);
            }
            let busy = std::io::Error::last_os_error().raw_os_error() == Some(libc::EWOULDBLOCK);
            if !busy {
                return LockState::Failed(Some(lock));
            }
            if std::time::Instant::now() >= waiting_until {
                return LockState::Busy(Some(lock));
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    pub(super) fn read_pointer(root: &Root, name: &str) -> Option<String> {
        let name = c_name(name)?;
        let mut buffer = vec![0u8; libc::PATH_MAX as usize + 1];
        let count = unsafe {
            libc::readlinkat(
                root.as_raw_fd(),
                name.as_ptr(),
                buffer.as_mut_ptr().cast(),
                libc::PATH_MAX as usize,
            )
        };
        if count <= 0 {
            return None;
        }
        buffer.truncate(count as usize);
        String::from_utf8(buffer).ok()
    }

    pub(super) fn swap_pointer(root: &Root, name: &str, target: &Path) -> bool {
        let dir = root.as_raw_fd();
        if stat_at(dir, name).is_some_and(|info| !is_type(&info, libc::S_IFLNK)) {
            return false;
        }
        let temporary = format!(".{name}.{}-{}", std::process::id(), rand_tag());
        let (Some(temp), Some(final_name), Ok(target)) = (
            c_name(&temporary),
            c_name(name),
            CString::new(target.as_os_str().as_bytes()),
        ) else {
            return false;
        };
        if unsafe { libc::symlinkat(target.as_ptr(), dir, temp.as_ptr()) } != 0 {
            return false;
        }
        if unsafe { libc::renameat(dir, temp.as_ptr(), dir, final_name.as_ptr()) } != 0 {
            unsafe { libc::unlinkat(dir, temp.as_ptr(), 0) };
            return false;
        }
        true
    }

    pub(super) fn has_owned_launcher(root: &Root, version: &str, program: &str) -> bool {
        let Some(folder) = owned_folder_at(root.as_raw_fd(), version) else {
            return false;
        };
        let Some(bin) = owned_folder_at(folder.as_raw_fd(), "bin") else {
            return false;
        };
        stat_at(bin.as_raw_fd(), program).is_some_and(|info| is_type(&info, libc::S_IFREG))
    }

    fn entries_at(dir: RawFd) -> Vec<String> {
        let copy = unsafe { libc::dup(dir) };
        if copy < 0 {
            return Vec::new();
        }
        let stream = unsafe { libc::fdopendir(copy) };
        if stream.is_null() {
            unsafe { libc::close(copy) };
            return Vec::new();
        }
        unsafe { libc::rewinddir(stream) };
        let mut names = Vec::new();
        loop {
            let entry = unsafe { libc::readdir(stream) };
            if entry.is_null() {
                break;
            }
            let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
            if let Ok(name) = name.to_str()
                && name != "."
                && name != ".."
            {
                names.push(name.to_owned());
            }
        }
        unsafe { libc::closedir(stream) };
        names
    }

    pub(super) fn list_entries(root: &Root) -> Vec<String> {
        entries_at(root.as_raw_fd())
    }

    #[cfg(target_os = "macos")]
    fn lease_holds(pid: i32, written: u64) -> bool {
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
        let read = unsafe {
            libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size)
        };
        read == size && info.pbi_start_tvsec <= written
    }

    #[cfg(not(target_os = "macos"))]
    fn lease_holds(pid: i32, _written: u64) -> bool {
        if unsafe { libc::kill(pid, 0) } != 0
            && std::io::Error::last_os_error().raw_os_error() != Some(libc::EPERM)
        {
            return false;
        }
        std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .is_ok_and(|pid_stat| super::linux_stat_alive(&pid_stat))
    }

    pub(super) fn is_leased(root: &Root, version: &str) -> bool {
        let Some(folder) = owned_folder_at(root.as_raw_fd(), version) else {
            return false;
        };
        let Some(leases) = owned_folder_at(folder.as_raw_fd(), LEASES) else {
            return false;
        };
        let mut live = false;
        for name in entries_at(leases.as_raw_fd()) {
            let Some(pid) = name.parse::<i32>().ok().filter(|p| *p > 0) else {
                continue;
            };
            let Some(info) =
                stat_at(leases.as_raw_fd(), &name).filter(|i| is_type(i, libc::S_IFREG))
            else {
                continue;
            };
            let written = u64::try_from(info.st_mtime).unwrap_or(0);
            if lease_holds(pid, written) {
                live = true;
            } else if let Some(name) = c_name(&name) {
                unsafe { libc::unlinkat(leases.as_raw_fd(), name.as_ptr(), 0) };
            }
        }
        live
    }

    fn remove_tree_at(parent: RawFd, name: &str) {
        if let Some(folder) = owned_folder_at(parent, name) {
            for entry in entries_at(folder.as_raw_fd()) {
                match stat_at(folder.as_raw_fd(), &entry) {
                    Some(info) if is_type(&info, libc::S_IFDIR) => {
                        remove_tree_at(folder.as_raw_fd(), &entry)
                    }
                    Some(_) => {
                        if let Some(entry) = c_name(&entry) {
                            unsafe { libc::unlinkat(folder.as_raw_fd(), entry.as_ptr(), 0) };
                        }
                    }
                    None => {}
                }
            }
        }
        if let Some(name) = c_name(name) {
            unsafe { libc::unlinkat(parent, name.as_ptr(), libc::AT_REMOVEDIR) };
        }
    }

    pub(super) fn trash_version(root: &Root, name: &str) {
        if owned_folder_at(root.as_raw_fd(), name).is_none() {
            return;
        }
        let trash = format!(".trash-{}-{}", std::process::id(), rand_tag());
        let (Some(from), Some(to)) = (c_name(name), c_name(&trash)) else {
            return;
        };
        if unsafe {
            libc::renameat(
                root.as_raw_fd(),
                from.as_ptr(),
                root.as_raw_fd(),
                to.as_ptr(),
            )
        } != 0
        {
            return;
        }
        remove_tree_at(root.as_raw_fd(), &trash);
    }
}

#[cfg(windows)]
mod os {
    use std::fs::File;
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;
    use std::time::SystemTime;

    use windows_sys::Win32::Foundation as win;
    use windows_sys::Win32::Storage::FileSystem as fs;
    use windows_sys::Win32::System::IO::OVERLAPPED;
    use windows_sys::Win32::System::Threading as proc;

    use super::{LEASES, LOCK, LegacyInstall, LockState, is_component, rand_tag};
    use crate::plugins::beneath::Folder;

    const MAX_POINTER_BYTES: usize = 4096;
    const WINDOWS_EPOCH_DIFF_SECS: u64 = 11_644_473_600;

    pub(super) type Root = Folder;

    pub(super) struct Lock {
        file: File,
        locked: bool,
    }

    impl Drop for Lock {
        fn drop(&mut self) {
            if self.locked {
                let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
                unsafe {
                    fs::UnlockFileEx(self.file.as_raw_handle(), 0, 1, 0, &mut ov);
                }
            }
        }
    }

    pub(super) fn open_root(entry: &LegacyInstall) -> Option<Root> {
        if !entry.base.is_absolute() {
            return None;
        }
        if entry.relative.is_empty() {
            return Folder::open(&entry.base).ok();
        }
        let mut folder = Folder::open_chosen(&entry.base).ok()?;
        for part in entry.relative.split('/') {
            if !is_component(part) {
                return None;
            }
            folder = folder.owned_folder_at(part).ok()?;
        }
        Some(folder)
    }

    pub(super) fn lock_exclusive(root: &Root) -> LockState {
        let Ok(file) = root.open_owned_lock(LOCK) else {
            return LockState::Failed(None);
        };
        let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
        let ok = unsafe {
            fs::LockFileEx(
                file.as_raw_handle(),
                fs::LOCKFILE_EXCLUSIVE_LOCK | fs::LOCKFILE_FAIL_IMMEDIATELY,
                0,
                1,
                0,
                &mut ov,
            )
        };
        if ok == 0 {
            let err = unsafe { win::GetLastError() };
            let lock = Some(Lock {
                file,
                locked: false,
            });
            return if err == win::ERROR_LOCK_VIOLATION {
                LockState::Busy(lock)
            } else {
                LockState::Failed(lock)
            };
        }
        LockState::Acquired(Lock { file, locked: true })
    }

    pub(super) fn read_pointer(root: &Root, name: &str) -> Option<String> {
        if let Ok(Some(bytes)) = root.read_bounded(name, MAX_POINTER_BYTES) {
            let text = String::from_utf8(bytes).ok()?;
            let trimmed = text.trim();
            return (!trimmed.is_empty()).then(|| trimmed.to_owned());
        }
        let root_path = root.path().ok()?;
        let target = std::fs::read_link(root_path.join(name)).ok()?;
        let root_text = long_path_text(&root_path);
        let version = beside_its_root(&target)
            .and_then(|long| version_beneath(&long, &root_text))
            .or_else(|| {
                version_beneath(
                    &crate::plugins::process::strip_verbatim_str(&target.to_string_lossy()),
                    &root_text,
                )
            });
        Some(version.unwrap_or_else(|| {
            crate::plugins::process::strip_verbatim_str(&target.to_string_lossy())
        }))
    }

    fn long_path_text(path: &Path) -> String {
        let long = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        crate::plugins::process::strip_verbatim_str(&long.to_string_lossy())
    }

    fn beside_its_root(target: &Path) -> Option<String> {
        let parent = std::fs::canonicalize(target.parent()?).ok()?;
        let long = parent.join(target.file_name()?);
        Some(crate::plugins::process::strip_verbatim_str(
            &long.to_string_lossy(),
        ))
    }

    pub(super) fn version_beneath(target: &str, root: &str) -> Option<String> {
        let target = Path::new(target);
        if !target.is_absolute() {
            return None;
        }
        let parent = crate::plugins::process::normalize_path(&target.parent()?.to_string_lossy());
        if parent != crate::plugins::process::normalize_path(root) {
            return None;
        }
        let version = target.file_name()?.to_str()?;
        super::is_legacy_version(version).then(|| version.to_owned())
    }

    #[cfg(test)]
    thread_local! {
        pub(super) static REFUSE_FINAL_RENAME: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    fn final_rename_refused() -> bool {
        #[cfg(test)]
        return REFUSE_FINAL_RENAME.with(std::cell::Cell::get);
        #[cfg(not(test))]
        return false;
    }

    pub(super) fn swap_pointer(root: &Root, name: &str, target: &Path) -> bool {
        let target_text = crate::plugins::process::strip_verbatim_str(&target.to_string_lossy());
        let staged = format!(".pointer-{}", rand_tag());
        if root.replace(&staged, target_text.as_bytes()).is_err() {
            root.remove(&staged);
            return false;
        }
        let backup = format!(".pointer-previous-{}", rand_tag());
        let moved_aside = match root.rename_link(name, &backup) {
            Ok(()) => true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(_) => {
                root.remove(&staged);
                return false;
            }
        };
        if !final_rename_refused() && root.rename(&staged, name).is_ok() {
            if moved_aside && !matches!(root.remove_reparse_point(&backup), Ok(true)) {
                root.remove(&backup);
            }
            return true;
        }
        root.remove(&staged);
        if moved_aside {
            let _ = root.rename_link(&backup, name);
        }
        false
    }

    pub(super) fn has_owned_launcher(root: &Root, version: &str, program: &str) -> bool {
        let Ok(folder) = root.owned_folder_at(version) else {
            return false;
        };
        let Ok(bin) = folder.owned_folder_at("bin") else {
            return false;
        };
        bin.regular_size(program).ok().flatten().is_some()
            || bin
                .regular_size(&format!("{program}.exe"))
                .ok()
                .flatten()
                .is_some()
    }

    pub(super) fn list_entries(root: &Root) -> Vec<String> {
        root.names().unwrap_or_default()
    }

    pub(super) fn process_started(pid: u32) -> Option<u64> {
        let handle = unsafe {
            proc::OpenProcess(
                proc::PROCESS_QUERY_LIMITED_INFORMATION | proc::PROCESS_SYNCHRONIZE,
                0,
                pid,
            )
        };
        if handle.is_null() {
            return None;
        }
        if unsafe { proc::WaitForSingleObject(handle, 0) } != win::WAIT_TIMEOUT {
            unsafe { win::CloseHandle(handle) };
            return None;
        }
        let mut creation = win::FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let mut exit = creation;
        let mut kernel = creation;
        let mut user = creation;
        let ok = unsafe {
            proc::GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user)
        };
        unsafe { win::CloseHandle(handle) };
        if ok == 0 {
            return None;
        }
        let ticks = ((creation.dwHighDateTime as u64) << 32) | (creation.dwLowDateTime as u64);
        let secs = ticks / 10_000_000;
        secs.checked_sub(WINDOWS_EPOCH_DIFF_SECS)
    }

    pub(super) fn is_leased(root: &Root, version: &str) -> bool {
        let Ok(folder) = root.owned_folder_at(version) else {
            return false;
        };
        let Ok(leases) = folder.owned_folder_at(LEASES) else {
            return false;
        };
        let mut live = false;
        for name in leases.names().unwrap_or_default() {
            let Some(pid) = name.parse::<u32>().ok().filter(|p| *p > 0) else {
                continue;
            };
            let Ok(Some(modified)) = leases.regular_modified(&name) else {
                continue;
            };
            let written = modified
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            if process_started(pid).is_some_and(|started| started <= written) {
                live = true;
            } else {
                leases.remove(&name);
            }
        }
        live
    }

    fn remove_tree_in(parent: &Folder, name: &str) {
        if let Ok(folder) = parent.owned_folder_at(name) {
            for entry in folder.names().unwrap_or_default() {
                match folder.metadata_at(&entry) {
                    Ok(Some(meta)) if meta.is_dir() => remove_tree_in(&folder, &entry),
                    Ok(Some(_)) => folder.remove(&entry),
                    _ => {}
                }
            }
        }
        let _ = parent.remove_folder(name);
    }

    pub(super) fn trash_version(root: &Root, name: &str) {
        if root.owned_folder_at(name).is_err() {
            return;
        }
        let trash = format!(".trash-{}-{}", std::process::id(), rand_tag());
        if root.rename(name, &trash).is_err() {
            return;
        }
        remove_tree_in(root, &trash);
    }
}

#[cfg(not(any(unix, windows)))]
mod os {
    use std::path::Path;

    use super::{LegacyInstall, LockState};

    pub(super) struct Root;
    pub(super) struct Lock;

    pub(super) fn open_root(_entry: &LegacyInstall) -> Option<Root> {
        None
    }
    pub(super) fn lock_exclusive(_root: &Root) -> LockState {
        LockState::Failed(None)
    }
    pub(super) fn read_pointer(_root: &Root, _name: &str) -> Option<String> {
        None
    }
    pub(super) fn swap_pointer(_root: &Root, _name: &str, _target: &Path) -> bool {
        false
    }
    pub(super) fn has_owned_launcher(_root: &Root, _version: &str, _program: &str) -> bool {
        false
    }
    pub(super) fn list_entries(_root: &Root) -> Vec<String> {
        Vec::new()
    }
    pub(super) fn is_leased(_root: &Root, _version: &str) -> bool {
        false
    }
    pub(super) fn trash_version(_root: &Root, _name: &str) {}
}

#[cfg(all(test, unix))]
mod tests;

#[cfg(all(test, windows))]
mod windows_tests {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};

    use super::*;

    fn junction_home(root: &Path) -> (PathBuf, LegacyInstall) {
        let home = root.join("cli-home");
        let bin = home.join("0.6.0").join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("ardia.exe"), b"old").unwrap();
        let linked = std::process::Command::new("cmd")
            .arg("/c")
            .arg("mklink")
            .arg("/J")
            .arg(home.join("current"))
            .arg(home.join("0.6.0"))
            .status()
            .unwrap();
        assert!(linked.success());
        let entry = resolve(
            "cli",
            &LegacySpec {
                program: "ardia".into(),
                root: KNOWN_ROOTS[1].into(),
                current: "current".into(),
            },
            None,
            true,
            home.to_str(),
        )
        .unwrap();
        (home, entry)
    }

    #[test]
    fn a_junction_written_with_a_short_name_reads_as_its_version() {
        let tmp = tempfile::tempdir().unwrap();
        let (home, _) = junction_home(tmp.path());
        let long = std::fs::canonicalize(&home).unwrap();
        let mut short = vec![0u16; 1024];
        let wide: Vec<u16> = long.as_os_str().encode_wide().chain([0]).collect();
        let written = unsafe {
            windows_sys::Win32::Storage::FileSystem::GetShortPathNameW(
                wide.as_ptr(),
                short.as_mut_ptr(),
                short.len() as u32,
            )
        } as usize;
        assert!(written > 0 && written < short.len());
        let short_home = PathBuf::from(std::ffi::OsString::from_wide(&short[..written]));
        std::fs::remove_dir(home.join("current")).unwrap();
        let linked = std::process::Command::new("cmd")
            .arg("/c")
            .arg("mklink")
            .arg("/J")
            .arg(home.join("current"))
            .arg(short_home.join("0.6.0"))
            .status()
            .unwrap();
        assert!(linked.success());
        let root = crate::plugins::beneath::Folder::open(&home).unwrap();
        assert_eq!(os::read_pointer(&root, "current").as_deref(), Some("0.6.0"));
    }

    #[test]
    fn a_junction_to_a_version_beside_it_reads_as_that_version() {
        assert_eq!(
            os::version_beneath(r"C:\cli\0.6.0", r"C:\cli"),
            Some("0.6.0".to_owned())
        );
        assert_eq!(os::version_beneath(r"C:\elsewhere\0.6.0", r"C:\cli"), None);
        assert_eq!(os::version_beneath(r"C:\cli\nested\0.6.0", r"C:\cli"), None);
        assert_eq!(
            os::version_beneath(r"C:\cli\not-a-version", r"C:\cli"),
            None
        );
        assert_eq!(os::version_beneath("0.6.0", r"C:\cli"), None);
    }

    #[test]
    fn an_install_whose_current_is_a_junction_is_adopted() {
        let tmp = tempfile::tempdir().unwrap();
        let (home, entry) = junction_home(tmp.path());
        let managed = tmp.path().join("Programs").join("cli").join("current");
        assert!(installed(&entry));
        let held = lock(&entry, &managed);
        assert_eq!(held.outcome, Adoption::Adopted);
        assert_eq!(adopt_locked(&held, &entry, &managed), Adoption::Adopted);
        drop(held);
        let root = crate::plugins::beneath::Folder::open(&home).unwrap();
        let pointer = os::read_pointer(&root, "current").unwrap();
        assert_eq!(
            crate::plugins::process::normalize_path(&pointer),
            crate::plugins::process::normalize_path(&managed.to_string_lossy())
        );
        assert!(
            root.names()
                .unwrap_or_default()
                .iter()
                .all(|name| !name.starts_with(".pointer-"))
        );
    }

    #[test]
    fn a_swap_that_fails_after_staging_puts_the_old_junction_back() {
        let tmp = tempfile::tempdir().unwrap();
        let (home, _) = junction_home(tmp.path());
        let root = crate::plugins::beneath::Folder::open(&home).unwrap();
        assert_eq!(os::read_pointer(&root, "current").as_deref(), Some("0.6.0"));
        os::REFUSE_FINAL_RENAME.with(|refuse| refuse.set(true));
        let swapped = os::swap_pointer(&root, "current", &tmp.path().join("Programs").join("cli"));
        os::REFUSE_FINAL_RENAME.with(|refuse| refuse.set(false));
        assert!(!swapped);
        assert_eq!(os::read_pointer(&root, "current").as_deref(), Some("0.6.0"));
        assert!(std::fs::read_link(home.join("current")).is_ok());
        assert!(home.join("0.6.0").join("bin").join("ardia.exe").is_file());
        assert!(
            root.names()
                .unwrap_or_default()
                .iter()
                .all(|name| !name.starts_with(".pointer-"))
        );
    }

    #[test]
    fn a_running_process_counts_as_started_and_an_exited_one_does_not() {
        assert!(os::process_started(std::process::id()).is_some());
        let mut child = std::process::Command::new("cmd")
            .args(["/c", "exit", "0"])
            .spawn()
            .unwrap();
        let pid = child.id();
        child.wait().unwrap();
        assert_eq!(os::process_started(pid), None);
        drop(child);
    }

    #[test]
    fn a_pointer_swap_that_cannot_write_leaves_the_old_current_in_place() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("cli-home");
        std::fs::create_dir_all(home.join("0.6.0").join("bin")).unwrap();
        let linked = std::process::Command::new("cmd")
            .arg("/c")
            .arg("mklink")
            .arg("/J")
            .arg(home.join("current"))
            .arg(home.join("0.6.0"))
            .status()
            .unwrap();
        assert!(linked.success());
        let root = crate::plugins::beneath::Folder::open(&home).unwrap();
        let before = os::read_pointer(&root, "current").unwrap();
        let denied = std::process::Command::new("icacls")
            .arg(&home)
            .args(["/deny", "*S-1-1-0:(WD)"])
            .status()
            .unwrap();
        assert!(denied.success());
        let swapped = os::swap_pointer(&root, "current", &tmp.path().join("Programs").join("cli"));
        let after = os::read_pointer(&root, "current");
        let leftovers: Vec<String> = root
            .names()
            .unwrap_or_default()
            .into_iter()
            .filter(|name| name.starts_with(".pointer-"))
            .collect();
        let _ = std::process::Command::new("icacls")
            .arg(&home)
            .args(["/remove:d", "*S-1-1-0"])
            .status();
        assert!(!swapped);
        assert_eq!(after.as_deref(), Some(before.as_str()));
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    fn old_win_home(root: &Path, versions: &[&str], current: Option<&str>) -> LegacyInstall {
        let home = root.join("cli-home");
        for version in versions {
            let bin = home.join(version).join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::write(bin.join("ardia.exe"), b"old").unwrap();
        }
        std::fs::create_dir_all(&home).unwrap();
        if let Some(current) = current {
            std::fs::write(home.join("current"), current).unwrap();
        }
        resolve(
            "cli",
            &LegacySpec {
                program: "ardia".into(),
                root: KNOWN_ROOTS[1].into(),
                current: "current".into(),
            },
            None,
            true,
            home.to_str(),
        )
        .unwrap()
    }

    #[test]
    fn windows_legacy_install_adopts_respects_locks_and_keeps_leased_versions() {
        let tmp = tempfile::tempdir().unwrap();
        let entry = old_win_home(tmp.path(), &["0.5.0", "0.6.0"], Some("0.6.0"));
        let leases = entry.folder().join("0.5.0").join(LEASES);
        std::fs::create_dir_all(&leases).unwrap();
        std::fs::write(leases.join(std::process::id().to_string()), b"").unwrap();
        let managed = tmp.path().join("Programs").join("cli").join("current");
        assert!(installed(&entry));
        let first = lock(&entry, &managed);
        assert_eq!(first.outcome, Adoption::Adopted);
        assert!(first.held());
        let busy = lock(&entry, &managed);
        assert_eq!(busy.outcome, Adoption::Busy);
        assert!(!busy.held());
        assert_eq!(adopt_locked(&first, &entry, &managed), Adoption::Adopted);
        drop(first);
        assert!(entry.folder().join("0.5.0").exists());
        assert!(!entry.folder().join("0.6.0").exists());
        assert!(!installed(&entry));
        let again = lock(&entry, &managed);
        assert_eq!(again.outcome, Adoption::Already);
    }

    #[test]
    fn windows_legacy_install_adopts_relative_root_and_symlink_pointer() {
        let tmp = tempfile::tempdir().unwrap();
        let cli_root = tmp.path().join("AppData/Local/Ardia/CLI");
        let bin = cli_root.join("0.6.0/bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("ardia.exe"), b"old").unwrap();
        if std::os::windows::fs::symlink_dir("0.6.0", cli_root.join("current")).is_err() {
            std::fs::write(cli_root.join("current"), "0.6.0").unwrap();
        }
        let entry = LegacyInstall {
            owner: "cli".into(),
            base: tmp.path().to_path_buf(),
            relative: "AppData/Local/Ardia/CLI".into(),
            current: "current".into(),
            program: "ardia".into(),
        };
        let managed = tmp.path().join("Programs/cli/current");
        let held = lock(&entry, &managed);
        assert_eq!(held.outcome, Adoption::Adopted);
        assert_eq!(adopt_locked(&held, &entry, &managed), Adoption::Adopted);
        drop(held);
        let verbatim_managed = PathBuf::from(format!(r"\\?\{}", managed.display()));
        let again = lock(&entry, &verbatim_managed);
        assert_eq!(again.outcome, Adoption::Already);
    }
}

#[cfg(test)]
mod portable_tests {
    use super::*;

    #[test]
    fn a_linux_lease_holds_for_any_live_process_whatever_the_clock_did() {
        let live = "42 (my (app) 1) S 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 25000 0";
        assert!(linux_stat_alive(live));
        let zombie = "42 (my (app) 1) Z 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 25000 0";
        assert!(!linux_stat_alive(zombie));
        let dead = "42 (app) X 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 25000 0";
        assert!(!linux_stat_alive(dead));
        assert!(!linux_stat_alive("42 (app"));
    }
}
