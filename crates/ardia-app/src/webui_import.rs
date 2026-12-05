use std::path::{Path, PathBuf};

pub const MARKER_FILE: &str = "linux-webui-imported.json";
pub const JOURNAL_FILE: &str = "linux-webui-import.journal";
pub const DOCUMENTS_DIR: &str = "Ardia";
pub const HOST_PROFILE: &str = "Default";
pub const WEBUI_SESSION: &str = "linux-session.json";
pub const SESSION: &str = "session.json";
pub const UNSTAMPED_SESSION_VERSION: u64 = 9;
pub const STAGING_PREFIX: &str = ".linux-webui-import-";
pub const KEPT_ASIDE_PREFIX: &str = "before-linux-webui-import-";
pub const DOCUMENTS: &[&str] = &[
    WEBUI_SESSION,
    "onboarding.json",
    "release-notes.json",
    "air-traffic.json",
    "link-sources.json",
    "omnibox-redirects.json",
    "bookmarks-cache.json",
    "shared-folders.json",
    "pins-backup.json",
    "bangs.txt",
    "sync.json",
    "sync-state.nns",
    "sync-journal.nns",
    "sync-extensions.json",
    "plugins.json",
    "live.canonical.json",
    "live.json",
    "imported-bookmarks.json",
    "download-moves.json",
    "downloads.json",
    "extensions-load-health.json",
    "report-draft.json",
    "telemetry.json",
    "telemetry-queue.json",
    "telemetry-daily.json",
    "automation-approvals.json",
];
pub const MAX_FILES: usize = 512;
pub const TELEMETRY_CONSENT: &str = "telemetry.json";
pub const TELEMETRY_DOCUMENTS: &[&str] = &[
    TELEMETRY_CONSENT,
    "telemetry-queue.json",
    "telemetry-daily.json",
];
pub const MAX_FILE: u64 = 64 * 1024 * 1024;
pub const MAX_TOTAL: u64 = 512 * 1024 * 1024;
pub const IMPORTS: &str = "linux_webui_imports";
pub const IMPORT_FAILURES: &str = "linux_webui_import_failures";
pub const RECOVERIES: &str = "linux_webui_import_recoveries";

#[derive(Debug, PartialEq, Eq)]
pub enum Imported {
    AlreadyImported,
    NothingToImport,
    Done {
        files: usize,
        kept_aside: Option<PathBuf>,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum Recovered {
    Nothing,
    RolledBack,
    Committed,
}

#[derive(Debug)]
pub enum Failure {
    Untouched(std::io::Error),
    Stranded {
        problem: std::io::Error,
        undo: String,
    },
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::Untouched(problem) => write!(f, "{problem}"),
            Failure::Stranded { problem, undo } => {
                write!(f, "{problem}, and putting the folder back failed: {undo}")
            }
        }
    }
}

pub fn documents_of(engine_dir: &Path) -> PathBuf {
    engine_dir.join(HOST_PROFILE).join(DOCUMENTS_DIR)
}

fn digits(text: &str) -> bool {
    !text.is_empty() && text.len() <= 20 && text.bytes().all(|b| b.is_ascii_digit())
}

pub fn importable(name: &str) -> bool {
    DOCUMENTS.contains(&name)
        || name
            .strip_prefix("pins-backup-")
            .and_then(|rest| rest.strip_suffix(".json"))
            .is_some_and(|rest| match rest.split_once('-') {
                Some((stamp, sequence)) => digits(stamp) && digits(sequence),
                None => digits(rest),
            })
}

pub fn target_name(name: &str) -> &str {
    if name == WEBUI_SESSION { SESSION } else { name }
}

pub fn overlapping(engine_dir: &Path, data_dir: &Path) -> bool {
    let engine = crate::cli::resolved_folder(engine_dir);
    let data = crate::cli::resolved_folder(data_dir);
    engine.starts_with(&data) || data.starts_with(&engine)
}

#[cfg(unix)]
fn invalid(message: String) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, message)
}

#[cfg(unix)]
mod at {
    use std::ffi::CString;
    use std::fs::File;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::path::Path;

    #[derive(Debug)]
    pub struct Dir {
        fd: OwnedFd,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Kind {
        File,
        Dir,
        Other,
    }

    fn name_of(name: &str) -> std::io::Result<CString> {
        if name.is_empty() || name.contains('/') || name == "." || name == ".." {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("{name:?} isn't a plain name"),
            ));
        }
        CString::new(name).map_err(|_| std::io::Error::other("a name holds a NUL"))
    }

    fn checked(result: libc::c_int) -> std::io::Result<libc::c_int> {
        if result < 0 {
            Err(std::io::Error::last_os_error())
        } else {
            Ok(result)
        }
    }

    #[cfg(target_os = "linux")]
    fn clear_errno() {
        unsafe { *libc::__errno_location() = 0 };
    }

    #[cfg(target_os = "macos")]
    fn clear_errno() {
        unsafe { *libc::__error() = 0 };
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    fn clear_errno() {}

    #[cfg(test)]
    thread_local! {
        static NO_EXCLUSIVE_RENAME: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    #[cfg(test)]
    fn exclusive_rename_off() -> bool {
        NO_EXCLUSIVE_RENAME.with(std::cell::Cell::get)
    }

    #[cfg(not(test))]
    fn exclusive_rename_off() -> bool {
        false
    }

    #[cfg(test)]
    pub fn without_exclusive_rename<T>(run: impl FnOnce() -> T) -> T {
        NO_EXCLUSIVE_RENAME.with(|off| off.set(true));
        let ran = run();
        NO_EXCLUSIVE_RENAME.with(|off| off.set(false));
        ran
    }

    impl Dir {
        fn open_with(path: &Path, extra: libc::c_int) -> std::io::Result<Dir> {
            let path = CString::new(path.as_os_str().as_encoded_bytes())
                .map_err(|_| std::io::Error::other("a path holds a NUL"))?;
            let fd = checked(unsafe {
                libc::open(
                    path.as_ptr(),
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | extra,
                )
            })?;
            Ok(Dir {
                fd: unsafe { OwnedFd::from_raw_fd(fd) },
            })
        }

        pub fn open_unfollowed(path: &Path) -> std::io::Result<Dir> {
            match Dir::open_with(path, libc::O_NOFOLLOW) {
                Err(problem)
                    if matches!(problem.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR))
                        && std::fs::symlink_metadata(path)
                            .is_ok_and(|meta| meta.file_type().is_symlink()) =>
                {
                    Dir::open_with(&std::fs::canonicalize(path)?, libc::O_NOFOLLOW)
                }
                other => other,
            }
        }

        pub fn identity(&self) -> std::io::Result<(u64, u64)> {
            let mut stat: libc::stat = unsafe { std::mem::zeroed() };
            checked(unsafe { libc::fstat(self.raw(), &mut stat) })?;
            Ok((stat.st_dev as u64, stat.st_ino as u64))
        }

        pub fn owned_by_us(&self) -> std::io::Result<bool> {
            let mut stat: libc::stat = unsafe { std::mem::zeroed() };
            checked(unsafe { libc::fstat(self.raw(), &mut stat) })?;
            Ok(stat.st_uid == unsafe { libc::geteuid() })
        }

        #[cfg(target_os = "macos")]
        pub fn real_path(&self) -> std::io::Result<std::path::PathBuf> {
            let mut buffer = vec![0u8; libc::PATH_MAX as usize];
            checked(unsafe { libc::fcntl(self.raw(), libc::F_GETPATH, buffer.as_mut_ptr()) })?;
            let end = buffer.iter().position(|b| *b == 0).unwrap_or(buffer.len());
            buffer.truncate(end);
            let path: std::ffi::OsString = std::os::unix::ffi::OsStringExt::from_vec(buffer);
            Ok(std::path::PathBuf::from(path))
        }

        #[cfg(not(target_os = "macos"))]
        pub fn real_path(&self) -> std::io::Result<std::path::PathBuf> {
            std::fs::read_link(format!("/proc/self/fd/{}", self.raw()))
        }

        fn raw(&self) -> libc::c_int {
            self.fd.as_raw_fd()
        }

        #[cfg(target_os = "linux")]
        pub fn raw_fd(&self) -> libc::c_int {
            self.raw()
        }

        pub fn child(&self, name: &str) -> std::io::Result<Dir> {
            let name = name_of(name)?;
            let fd = checked(unsafe {
                libc::openat(
                    self.raw(),
                    name.as_ptr(),
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                )
            })?;
            Ok(Dir {
                fd: unsafe { OwnedFd::from_raw_fd(fd) },
            })
        }

        pub fn kind(&self, name: &str) -> std::io::Result<Option<Kind>> {
            let name = name_of(name)?;
            let mut stat: libc::stat = unsafe { std::mem::zeroed() };
            let result = unsafe {
                libc::fstatat(
                    self.raw(),
                    name.as_ptr(),
                    &mut stat,
                    libc::AT_SYMLINK_NOFOLLOW,
                )
            };
            if result < 0 {
                let problem = std::io::Error::last_os_error();
                return if problem.kind() == std::io::ErrorKind::NotFound {
                    Ok(None)
                } else {
                    Err(problem)
                };
            }
            Ok(Some(match stat.st_mode & libc::S_IFMT {
                libc::S_IFREG => Kind::File,
                libc::S_IFDIR => Kind::Dir,
                _ => Kind::Other,
            }))
        }

        pub fn names(&self) -> std::io::Result<Vec<String>> {
            Ok(self
                .entries()?
                .into_iter()
                .filter_map(|name| String::from_utf8(name).ok())
                .collect())
        }

        pub fn is_empty(&self) -> std::io::Result<bool> {
            Ok(self.entries()?.is_empty())
        }

        pub fn entries(&self) -> std::io::Result<Vec<Vec<u8>>> {
            let copy = checked(unsafe { libc::dup(self.raw()) })?;
            let stream = unsafe { libc::fdopendir(copy) };
            if stream.is_null() {
                let problem = std::io::Error::last_os_error();
                unsafe { libc::close(copy) };
                return Err(problem);
            }
            unsafe { libc::rewinddir(stream) };
            let mut names = Vec::new();
            loop {
                clear_errno();
                let entry = unsafe { libc::readdir(stream) };
                if entry.is_null() {
                    let code = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
                    unsafe { libc::closedir(stream) };
                    if code != 0 {
                        return Err(std::io::Error::from_raw_os_error(code));
                    }
                    return Ok(names);
                }
                let name = unsafe { std::ffi::CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
                if name != b"." && name != b".." {
                    names.push(name.to_vec());
                }
            }
        }

        pub fn mkdir(&self, name: &str) -> std::io::Result<()> {
            let name = name_of(name)?;
            checked(unsafe { libc::mkdirat(self.raw(), name.as_ptr(), 0o700) }).map(drop)
        }

        pub fn create(&self, name: &str) -> std::io::Result<File> {
            let name = name_of(name)?;
            let fd = checked(unsafe {
                libc::openat(
                    self.raw(),
                    name.as_ptr(),
                    libc::O_WRONLY
                        | libc::O_CREAT
                        | libc::O_EXCL
                        | libc::O_NOFOLLOW
                        | libc::O_CLOEXEC,
                    0o600 as libc::c_uint,
                )
            })?;
            Ok(unsafe { File::from_raw_fd(fd) })
        }

        pub fn read_file(&self, name: &str) -> std::io::Result<File> {
            let cname = name_of(name)?;
            let fd = checked(unsafe {
                libc::openat(
                    self.raw(),
                    cname.as_ptr(),
                    libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
                )
            })?;
            let file = unsafe { File::from_raw_fd(fd) };
            if !file.metadata()?.is_file() {
                return Err(super::invalid(format!("{name} isn't a regular file")));
            }
            Ok(file)
        }

        pub fn identity_of(&self, name: &str) -> std::io::Result<Option<(u64, u64)>> {
            let name = name_of(name)?;
            let mut stat: libc::stat = unsafe { std::mem::zeroed() };
            let result = unsafe {
                libc::fstatat(
                    self.raw(),
                    name.as_ptr(),
                    &mut stat,
                    libc::AT_SYMLINK_NOFOLLOW,
                )
            };
            if result < 0 {
                let problem = std::io::Error::last_os_error();
                return if problem.kind() == std::io::ErrorKind::NotFound {
                    Ok(None)
                } else {
                    Err(problem)
                };
            }
            Ok(Some((stat.st_dev as u64, stat.st_ino as u64)))
        }

        #[cfg(target_os = "linux")]
        fn exclusive_rename(&self, from: &str, to_dir: &Dir, to: &str) -> std::io::Result<()> {
            let (cfrom, cto) = (name_of(from)?, name_of(to)?);
            checked(unsafe {
                libc::renameat2(
                    self.raw(),
                    cfrom.as_ptr(),
                    to_dir.raw(),
                    cto.as_ptr(),
                    libc::RENAME_NOREPLACE,
                )
            })
            .map(drop)
        }

        #[cfg(target_os = "macos")]
        fn exclusive_rename(&self, from: &str, to_dir: &Dir, to: &str) -> std::io::Result<()> {
            let (cfrom, cto) = (name_of(from)?, name_of(to)?);
            checked(unsafe {
                libc::renameatx_np(
                    self.raw(),
                    cfrom.as_ptr(),
                    to_dir.raw(),
                    cto.as_ptr(),
                    libc::RENAME_EXCL,
                )
            })
            .map(drop)
        }

        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        fn exclusive_rename(&self, _: &str, _: &Dir, _: &str) -> std::io::Result<()> {
            Err(std::io::Error::from_raw_os_error(libc::ENOSYS))
        }

        pub fn unsupported_move(problem: &std::io::Error) -> bool {
            problem.raw_os_error().is_some_and(|code| {
                [libc::EINVAL, libc::ENOSYS, libc::ENOTSUP, libc::EOPNOTSUPP].contains(&code)
            })
        }

        pub fn rename_new(&self, from: &str, to_dir: &Dir, to: &str) -> std::io::Result<()> {
            if exclusive_rename_off() {
                return Err(std::io::Error::from_raw_os_error(libc::ENOSYS));
            }
            self.exclusive_rename(from, to_dir, to)
        }

        pub fn rename(&self, from: &str, to_dir: &Dir, to: &str) -> std::io::Result<()> {
            let (from, to) = (name_of(from)?, name_of(to)?);
            checked(unsafe { libc::renameat(self.raw(), from.as_ptr(), to_dir.raw(), to.as_ptr()) })
                .map(drop)
        }

        pub fn remove_file(&self, name: &str) -> std::io::Result<()> {
            let name = name_of(name)?;
            checked(unsafe { libc::unlinkat(self.raw(), name.as_ptr(), 0) }).map(drop)
        }

        pub fn remove_dir(&self, name: &str) -> std::io::Result<()> {
            let name = name_of(name)?;
            checked(unsafe { libc::unlinkat(self.raw(), name.as_ptr(), libc::AT_REMOVEDIR) })
                .map(drop)
        }

        pub fn sync(&self) -> std::io::Result<()> {
            checked(unsafe { libc::fsync(self.raw()) }).map(drop)
        }

        pub fn open_lock(&self, name: &str) -> std::io::Result<File> {
            let cname = name_of(name)?;
            let fd = unsafe {
                libc::openat(
                    self.raw(),
                    cname.as_ptr(),
                    libc::O_RDWR | libc::O_CREAT | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                    0o666 as libc::c_uint,
                )
            };
            if fd < 0 {
                let problem = std::io::Error::last_os_error();
                if problem.raw_os_error() == Some(libc::ELOOP) {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        format!("{name} is a link, so it can't be the lock"),
                    ));
                }
                return Err(problem);
            }
            Ok(unsafe { File::from_raw_fd(fd) })
        }
    }
}

#[cfg(unix)]
mod imp {
    use super::at::{Dir, Kind};
    use super::*;
    use std::io::{Read, Write};

    pub type Hook<'a> = &'a dyn Fn(usize) -> std::io::Result<()>;
    pub const JOURNAL_WRITTEN: usize = 0;
    pub const JOURNAL_CLEARED: usize = usize::MAX;
    pub const ROLLBACK_TAKING: usize = usize::MAX - 1;
    pub const ASIDE_MADE: usize = usize::MAX - 2;
    pub const ASIDE_RETIRED: usize = usize::MAX - 3;
    pub const STAGING_REMADE: usize = usize::MAX - 4;
    pub const ROLLBACK_RESTORING: usize = usize::MAX - 5;
    pub const HOLDING_PREFIX: &str = ".holding-";
    pub const CHECKING_PREFIX: &str = ".checking-";
    const RETIRING_PREFIX: &str = ".retiring-";
    const PROBING_PREFIX: &str = ".linux-webui-import-probe-";
    pub const STAMPED_SESSION: &str = "session.json.stamped";

    #[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub enum Within {
        Data,
        Backups,
        Staging,
    }

    #[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Retiring {
        pub within: Within,
        pub holder: String,
        pub name: String,
        pub identity: (u64, u64),
    }

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub enum Phase {
        Staging,
        #[default]
        Installing,
    }

    #[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Journal {
        pub version: u64,
        pub stamp: u64,
        pub staging: String,
        pub aside: Option<String>,
        pub backups_made: bool,
        pub targets: Vec<String>,
        pub in_the_way: Vec<String>,
        pub digests: std::collections::BTreeMap<String, String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub kept: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub backups_identity: Option<(u64, u64)>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub aside_identity: Option<(u64, u64)>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub staging_identity: Option<(u64, u64)>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        pub staging_pending: bool,
        #[serde(default)]
        pub identities: std::collections::BTreeMap<String, (u64, u64)>,
        #[serde(default)]
        pub phase: Phase,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub retiring: Option<Retiring>,
    }

    fn digest_of(dir: &Dir, name: &str) -> std::io::Result<Option<String>> {
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        let mut reader = dir.read_file(name)?.take(MAX_FILE + 1);
        let mut buffer = vec![0u8; 64 * 1024];
        let mut total = 0u64;
        loop {
            let read = reader.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            total += read as u64;
            if total > MAX_FILE {
                return Ok(None);
            }
            hasher.update(&buffer[..read]);
        }
        Ok(Some(hex(&hasher.finalize())))
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    type Made = std::collections::BTreeMap<String, ((u64, u64), String)>;

    fn not_found(problem: &std::io::Error) -> bool {
        problem.kind() == std::io::ErrorKind::NotFound
    }

    fn quietly(done: std::io::Result<()>) -> std::io::Result<()> {
        match done {
            Err(problem) if not_found(&problem) => Ok(()),
            other => other,
        }
    }

    fn write_atomically(
        dir: &Dir,
        temp: &str,
        name: &str,
        bytes: &[u8],
    ) -> std::io::Result<(u64, u64)> {
        quietly(dir.remove_file(temp))?;
        let identity = {
            let mut file = dir.create(temp)?;
            file.write_all(bytes)?;
            file.sync_all()?;
            file_identity(&file)?
        };
        dir.rename(temp, dir, name)?;
        dir.sync()?;
        Ok(identity)
    }

    fn file_identity(file: &std::fs::File) -> std::io::Result<(u64, u64)> {
        use std::os::unix::fs::MetadataExt;
        let metadata = file.metadata()?;
        Ok((metadata.dev(), metadata.ino()))
    }

    fn read_small(dir: &Dir, name: &str) -> std::io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        dir.read_file(name)?
            .take(crate::adopt::MAX_SMALL_DOC + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > crate::adopt::MAX_SMALL_DOC {
            return Err(invalid(format!("{name} is larger than it can be")));
        }
        Ok(bytes)
    }

    fn marker_stamp(data: &Dir) -> std::io::Result<Option<u64>> {
        match data.kind(MARKER_FILE)? {
            None => return Ok(None),
            Some(Kind::File) => {}
            Some(_) => return Err(invalid(format!("{MARKER_FILE} isn't a regular file"))),
        }
        let bytes = read_small(data, MARKER_FILE)?;
        let marker: serde_json::Value = serde_json::from_slice(&bytes)
            .map_err(|problem| invalid(format!("{MARKER_FILE} can't be read: {problem}")))?;
        marker
            .get("importedAt")
            .and_then(serde_json::Value::as_u64)
            .map(Some)
            .ok_or_else(|| invalid(format!("{MARKER_FILE} doesn't say when it was written")))
    }

    pub fn journal(data: &Dir) -> std::io::Result<Option<Journal>> {
        match data.kind(JOURNAL_FILE)? {
            None => Ok(None),
            Some(Kind::File) => {
                let bytes = read_small(data, JOURNAL_FILE)?;
                let journal: Journal = serde_json::from_slice(&bytes).map_err(|problem| {
                    invalid(format!("{JOURNAL_FILE} can't be read: {problem}"))
                })?;
                if let Some(problem) = journal_problem(&journal) {
                    return Err(invalid(format!(
                        "{JOURNAL_FILE} can't have been written by this app: {problem}"
                    )));
                }
                Ok(Some(journal))
            }
            Some(_) => Err(invalid(format!("{JOURNAL_FILE} isn't a regular file"))),
        }
    }

    pub fn journal_problem(journal: &Journal) -> Option<&'static str> {
        let unique = |names: &[String]| {
            let mut sorted: Vec<&String> = names.iter().collect();
            sorted.sort();
            sorted.windows(2).all(|pair| pair[0] != pair[1])
        };
        let carried =
            |name: &String| name == SESSION || (importable(name) && name != WEBUI_SESSION);
        if journal.version != 1 {
            return Some("an unknown version");
        }
        if journal.staging != format!("{STAGING_PREFIX}{}", journal.stamp) {
            return Some("a staging folder that isn't its own");
        }
        if journal.targets.len() > MAX_FILES || !journal.targets.iter().any(|name| name == SESSION)
        {
            return Some("no session, or more files than an import carries");
        }
        if journal.targets.is_empty()
            || !unique(&journal.targets)
            || !journal.targets.iter().all(carried)
        {
            return Some("files it doesn't carry, or the same file twice");
        }
        let hex = |value: &String| {
            value.len() == 64
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        };
        if journal.digests.len() != journal.targets.len()
            || !journal
                .targets
                .iter()
                .all(|name| journal.digests.get(name).is_some_and(hex))
        {
            return Some("digests that don't match its files");
        }
        if !unique(&journal.in_the_way)
            || !journal
                .in_the_way
                .iter()
                .all(|name| journal.targets.contains(name))
        {
            return Some("files set aside that it didn't carry");
        }
        if journal.backups_made != journal.backups_identity.is_some() {
            return Some("a backup folder it made without knowing which");
        }
        if journal.aside_identity.is_some() && journal.aside.is_none() {
            return Some("a set-aside folder it never named");
        }
        if let Some(retiring) = &journal.retiring {
            let plain =
                |name: &str| !name.is_empty() && !name.contains('/') && name != "." && name != "..";
            let named = match retiring.within {
                Within::Data => {
                    retiring.name == journal.staging || retiring.name == crate::adopt::BACKUPS_DIR
                }
                Within::Backups => journal.aside.as_deref() == Some(retiring.name.as_str()),
                Within::Staging => {
                    retiring.name.starts_with(HOLDING_PREFIX)
                        || retiring.name.starts_with(CHECKING_PREFIX)
                }
            };
            if !retiring.holder.starts_with(RETIRING_PREFIX)
                || !plain(&retiring.holder)
                || !plain(&retiring.name)
                || !named
            {
                return Some("a folder being removed that it can't have named");
            }
        }
        if journal.identities.len() != journal.targets.len()
            || !journal
                .targets
                .iter()
                .all(|name| journal.identities.contains_key(name))
        {
            return Some("staged files it can't tell apart from others");
        }
        if !unique(&journal.kept)
            || !journal
                .kept
                .iter()
                .all(|name| journal.targets.contains(name))
        {
            return Some("files kept as they are that it didn't carry");
        }
        let aside = format!("{KEPT_ASIDE_PREFIX}{}", journal.stamp);
        match (&journal.aside, journal.in_the_way.is_empty()) {
            (None, true) if !journal.backups_made => None,
            (Some(named), false) if *named == aside => None,
            _ => Some("a backup that doesn't match what it set aside"),
        }
    }

    fn present(dir: &Dir, name: &str) -> Result<Option<Dir>, String> {
        match dir.child(name) {
            Ok(child) => Ok(Some(child)),
            Err(problem) if not_found(&problem) => Ok(None),
            Err(problem) => Err(format!("opening {name}: {problem}")),
        }
    }

    fn made_here(dir: &Dir, name: &str, made: &Made) -> std::io::Result<bool> {
        let Some((identity, digest)) = made.get(name) else {
            return Ok(false);
        };
        if dir.kind(name)? != Some(Kind::File) || dir.identity_of(name)? != Some(*identity) {
            return Ok(false);
        }
        Ok(digest_of(dir, name)?.as_ref() == Some(digest))
    }

    fn fresh_name(prefix: &str) -> String {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|since| since.as_nanos())
            .unwrap_or(0);
        format!(
            "{prefix}{}-{nanos}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        )
    }

    fn private_dir(parent: &Dir, prefix: &str) -> std::io::Result<(String, Dir)> {
        let name = fresh_name(prefix);
        parent.mkdir(&name)?;
        let private = parent.child(&name)?;
        Ok((name, private))
    }

    fn exclusive_moves_work(data: &Dir) -> std::io::Result<bool> {
        let (probe_name, probe) = private_dir(data, PROBING_PREFIX)?;
        let worked = probe
            .create("before")
            .and_then(|_| probe.rename_new("before", &probe, "after"));
        let cleared = quietly(probe.remove_file("before"))
            .and_then(|()| quietly(probe.remove_file("after")))
            .and_then(|()| retire_dir(data, &probe_name, &probe));
        let outcome = match worked {
            Ok(()) => Ok(true),
            Err(problem) if Dir::unsupported_move(&problem) => Ok(false),
            Err(problem) => Err(problem),
        };
        cleared.and(outcome)
    }

    fn move_into_fresh(parent: &Dir, name: &str, into: &Dir) -> std::io::Result<()> {
        match parent.rename_new(name, into, name) {
            Err(problem) if Dir::unsupported_move(&problem) => parent.rename(name, into, name),
            other => other,
        }
    }

    pub enum Noted {
        Started(String, (u64, u64)),
        Removed,
        Restored,
    }

    type Note<'a> = &'a mut dyn FnMut(Noted) -> std::io::Result<()>;
    type Notes<'a> = &'a mut dyn FnMut(Within, &str, Noted) -> std::io::Result<()>;

    fn unnoted(_: Within, _: &str, _: Noted) -> std::io::Result<()> {
        Ok(())
    }

    pub fn retire_dir(parent: &Dir, name: &str, opened: &Dir) -> std::io::Result<()> {
        retire_dir_noted(parent, name, opened, &mut |_| Ok(()))
    }

    fn retire_dir_noted(
        parent: &Dir,
        name: &str,
        opened: &Dir,
        note: Note<'_>,
    ) -> std::io::Result<()> {
        if !opened.is_empty()? {
            return Ok(());
        }
        let identity = opened.identity()?;
        let holder_name = fresh_name(RETIRING_PREFIX);
        note(Noted::Started(holder_name.clone(), identity))?;
        parent.mkdir(&holder_name)?;
        let holder = parent.child(&holder_name)?;
        let removed = match move_into_fresh(parent, name, &holder) {
            Err(problem) if not_found(&problem) => true,
            Err(problem) => {
                quietly(parent.remove_dir(&holder_name))?;
                note(Noted::Restored)?;
                return Err(problem);
            }
            Ok(()) => {
                let ours = holder.identity_of(name).ok().flatten() == Some(identity)
                    && holder
                        .child(name)
                        .and_then(|moved| moved.is_empty())
                        .unwrap_or(false);
                if ours && holder.remove_dir(name).is_ok() {
                    true
                } else {
                    holder.rename_new(name, parent, name)?;
                    false
                }
            }
        };
        if holder.is_empty()? {
            quietly(parent.remove_dir(&holder_name))?;
        }
        parent.sync()?;
        note(if removed {
            Noted::Removed
        } else {
            Noted::Restored
        })
    }

    fn record_retiring(
        data: &Dir,
        journal: &mut Journal,
        within: Within,
        name: &str,
        noted: Noted,
    ) -> std::io::Result<()> {
        match noted {
            Noted::Started(holder, identity) => {
                if journal.retiring.is_some() {
                    return Err(std::io::Error::other(
                        "a folder removal is already recorded and unfinished, so no other one starts",
                    ));
                }
                journal.retiring = Some(Retiring {
                    within,
                    holder,
                    name: name.to_owned(),
                    identity,
                });
            }
            Noted::Removed => {
                journal.retiring = None;
                forget_removed(journal, within, name);
            }
            Noted::Restored => journal.retiring = None,
        }
        rewrite_journal(data, journal)
    }

    fn forget_removed(journal: &mut Journal, within: Within, name: &str) {
        if within == Within::Data && name == journal.staging {
            journal.staging_identity = None;
        }
        if within == Within::Backups && journal.aside.as_deref() == Some(name) {
            journal.aside_identity = None;
        }
        if within == Within::Data && name == crate::adopt::BACKUPS_DIR {
            journal.backups_made = false;
            journal.backups_identity = None;
        }
    }

    fn finish_recorded_retirement(
        data: &Dir,
        journal: &mut Journal,
        staging: Option<&Dir>,
        committed: bool,
    ) -> Result<(), String> {
        let Some(recorded) = journal.retiring.clone() else {
            return Ok(());
        };
        let name = recorded.name.as_str();
        let failed = |problem: std::io::Error| {
            format!(
                "{name} was being removed and can't be settled from {} ({problem}), so the journal stays",
                recorded.holder
            )
        };
        let removed = match recorded.within {
            Within::Backups if committed => false,
            Within::Backups => {
                let backups = present(data, crate::adopt::BACKUPS_DIR)?.ok_or_else(|| {
                    format!(
                        "{} is gone while {name} was being removed from it, so the journal stays",
                        crate::adopt::BACKUPS_DIR
                    )
                })?;
                settle_removal(&backups, &recorded).map_err(failed)?
            }
            Within::Data => settle_removal(data, &recorded).map_err(failed)?,
            Within::Staging => match staging {
                Some(staging) => settle_removal(staging, &recorded).map_err(failed)?,
                None => true,
            },
        };
        record_retiring(
            data,
            journal,
            recorded.within,
            name,
            if removed {
                Noted::Removed
            } else {
                Noted::Restored
            },
        )
        .map_err(|problem| format!("rewriting {JOURNAL_FILE}: {problem}"))
    }

    fn settle_removal(parent: &Dir, recorded: &Retiring) -> std::io::Result<bool> {
        let name = recorded.name.as_str();
        let removed = match parent.child(&recorded.holder) {
            Err(problem) if not_found(&problem) => parent.kind(name)?.is_none(),
            Err(problem) => return Err(problem),
            Ok(holder) => {
                let removed = match holder.kind(name)? {
                    None => parent.kind(name)?.is_none(),
                    Some(Kind::Dir) => {
                        let moved = holder.child(name)?;
                        let ours =
                            moved.identity().ok() == Some(recorded.identity) && moved.is_empty()?;
                        drop(moved);
                        if ours && holder.remove_dir(name).is_ok() {
                            true
                        } else {
                            holder.rename_new(name, parent, name)?;
                            false
                        }
                    }
                    Some(_) => {
                        holder.rename_new(name, parent, name)?;
                        false
                    }
                };
                if holder.is_empty()? {
                    quietly(parent.remove_dir(&recorded.holder))?;
                }
                removed
            }
        };
        parent.sync()?;
        Ok(removed)
    }

    fn imported(dir: &Dir, name: &str, journal: &Journal) -> std::io::Result<bool> {
        if dir.kind(name)? != Some(Kind::File) {
            return Ok(false);
        }
        let (Some(digest), Some(identity)) =
            (journal.digests.get(name), journal.identities.get(name))
        else {
            return Ok(false);
        };
        if dir.identity_of(name)? != Some(*identity) {
            return Ok(false);
        }
        Ok(digest_of(dir, name)?.as_ref() == Some(digest))
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Checked {
        Removed,
        Returned,
        Kept,
    }

    fn check_out(
        staging: &Dir,
        checking: &Dir,
        name: &str,
        verified: &impl Fn(&Dir, &str) -> std::io::Result<bool>,
    ) -> std::io::Result<Checked> {
        if verified(checking, name)? {
            checking.remove_file(name)?;
            return Ok(Checked::Removed);
        }
        Ok(match checking.rename_new(name, staging, name) {
            Ok(()) => Checked::Returned,
            Err(_) => Checked::Kept,
        })
    }

    fn clear_staging(
        data: &Dir,
        staging_name: &str,
        staging: &Dir,
        candidate: impl Fn(&str) -> bool,
        verified: impl Fn(&Dir, &str) -> std::io::Result<bool>,
        notes: Notes<'_>,
    ) -> Result<(), String> {
        let failed =
            |what: &str, problem: std::io::Error| format!("{what} in {staging_name}: {problem}");
        let mut left = false;
        for entry in staging
            .names()
            .map_err(|problem| failed("listing", problem))?
        {
            if !entry.starts_with(CHECKING_PREFIX)
                || staging.kind(&entry).ok().flatten() != Some(Kind::Dir)
            {
                continue;
            }
            let checking = staging
                .child(&entry)
                .map_err(|problem| failed(&format!("opening {entry}"), problem))?;
            let mut kept = false;
            for name in checking
                .names()
                .map_err(|problem| failed(&format!("listing {entry}"), problem))?
            {
                kept |= !candidate(&name)
                    || check_out(staging, &checking, &name, &verified)
                        .map_err(|problem| failed(&format!("checking {entry}/{name}"), problem))?
                        == Checked::Kept;
            }
            if !kept {
                retire_dir_noted(staging, &entry, &checking, &mut |held| {
                    notes(Within::Staging, &entry, held)
                })
                .map_err(|problem| failed(&format!("removing {entry}"), problem))?;
            }
        }
        let mut checking: Option<(String, Dir)> = None;
        let mut checking_kept = false;
        let names = staging
            .names()
            .map_err(|problem| failed("listing", problem))?;
        if staging
            .entries()
            .map_err(|problem| failed("listing", problem))?
            .len()
            != names.len()
        {
            left = true;
        }
        for name in names {
            if !candidate(&name) || staging.kind(&name).ok().flatten() != Some(Kind::File) {
                left = true;
                continue;
            }
            if checking.is_none() {
                checking = Some(
                    private_dir(staging, CHECKING_PREFIX)
                        .map_err(|problem| failed("making a checking folder", problem))?,
                );
            }
            let Some((_, private)) = &checking else {
                continue;
            };
            match staging.rename_new(&name, private, &name) {
                Err(problem) if not_found(&problem) => continue,
                Err(problem) if Dir::unsupported_move(&problem) => {
                    left = true;
                    continue;
                }
                Err(problem) => {
                    return Err(failed(&format!("moving {name} aside to check it"), problem));
                }
                Ok(()) => {}
            }
            match check_out(staging, private, &name, &verified)
                .map_err(|problem| failed(&format!("checking {name}"), problem))?
            {
                Checked::Removed => {}
                Checked::Returned => left = true,
                Checked::Kept => {
                    left = true;
                    checking_kept = true;
                }
            }
        }
        if let Some((private_name, private)) = &checking {
            if checking_kept {
                left = true;
            } else {
                retire_dir_noted(staging, private_name, private, &mut |held| {
                    notes(Within::Staging, private_name, held)
                })
                .map_err(|problem| failed("removing the checking folder", problem))?;
            }
        }
        staging
            .sync()
            .map_err(|problem| failed("syncing", problem))?;
        if !left && staging.is_empty().unwrap_or(false) {
            retire_dir_noted(data, staging_name, staging, &mut |held| {
                notes(Within::Data, staging_name, held)
            })
            .map_err(|problem| format!("removing {staging_name}: {problem}"))?;
        }
        Ok(())
    }

    fn clear_transaction_staging(
        data: &Dir,
        journal: &mut Journal,
        staging: Option<&Dir>,
    ) -> Result<(), String> {
        let Some(staging) = staging else {
            return Ok(());
        };
        let fixed = journal.clone();
        clear_staging(
            data,
            &fixed.staging,
            staging,
            |name| fixed.targets.iter().any(|target| target == name),
            |dir, name| imported(dir, name, &fixed),
            &mut |within, name, held| record_retiring(data, journal, within, name, held),
        )
    }

    fn rewrite_journal(data: &Dir, journal: &Journal) -> std::io::Result<()> {
        let bytes = serde_json::to_vec_pretty(journal)?;
        write_atomically(
            data,
            &format!("{STAGING_PREFIX}journal"),
            JOURNAL_FILE,
            &bytes,
        )
        .map(drop)
    }

    fn remember_kept(data: &Dir, journal: &mut Journal, name: &str) -> Result<(), String> {
        if journal.kept.iter().any(|kept| kept == name) {
            return Ok(());
        }
        journal.kept.push(name.to_owned());
        rewrite_journal(data, journal)
            .map_err(|problem| format!("recording that {name} stays as it is: {problem}"))
    }

    fn settle_interrupted(
        data: &Dir,
        journal: &mut Journal,
        aside: Option<&Dir>,
        staging: Option<&Dir>,
    ) -> Result<Vec<String>, String> {
        let looked = |what: &str, problem: std::io::Error| format!("{what}: {problem}");
        let mut settled = journal.kept.clone();
        if let Some(aside) = aside {
            for name in &journal.in_the_way {
                let kept = aside
                    .identity_of(name)
                    .map_err(|problem| looked(&format!("looking for {name} set aside"), problem))?;
                let here = data
                    .identity_of(name)
                    .map_err(|problem| looked(&format!("looking for {name}"), problem))?;
                if kept.is_some() && kept == here {
                    settled.push(name.clone());
                }
            }
        }
        let Some(staging) = staging else {
            return Ok(settled);
        };
        for entry in staging
            .names()
            .map_err(|problem| looked(&format!("listing {}", journal.staging), problem))?
        {
            if !entry.starts_with(HOLDING_PREFIX)
                || staging.kind(&entry).ok().flatten() != Some(Kind::Dir)
            {
                continue;
            }
            let held = staging
                .child(&entry)
                .map_err(|problem| looked(&format!("opening {entry}"), problem))?;
            let mut kept = false;
            for name in held
                .names()
                .map_err(|problem| looked(&format!("listing {entry}"), problem))?
            {
                if !journal.targets.contains(&name) {
                    kept = true;
                    continue;
                }
                let held_identity = held
                    .identity_of(&name)
                    .map_err(|problem| looked(&format!("looking for {entry}/{name}"), problem))?;
                let here = data
                    .identity_of(&name)
                    .map_err(|problem| looked(&format!("looking for {name}"), problem))?;
                let held_imported = imported(&held, &name, journal).map_err(|problem| {
                    format!(
                        "{entry}/{name} can't be read to tell whether the import put it there ({problem}), so the journal stays for a later start"
                    )
                })?;
                if here.is_some() && here == held_identity {
                    if held_imported {
                        held.remove_file(&name).map_err(|problem| {
                            looked(&format!("dropping {entry}/{name}"), problem)
                        })?;
                    } else {
                        kept = true;
                        settled.push(name);
                    }
                } else if held_imported {
                    held.remove_file(&name)
                        .map_err(|problem| looked(&format!("dropping {entry}/{name}"), problem))?;
                } else {
                    remember_kept(data, journal, &name)?;
                    held.rename_new(&name, data, &name).map_err(|problem| {
                        format!(
                            "{name} changed while an earlier rollback took it out and can't go back ({problem}); it is kept in {}/{entry}/{name}",
                            journal.staging
                        )
                    })?;
                    settled.push(name);
                }
            }
            if !kept {
                retire_dir_noted(staging, &entry, &held, &mut |noted| {
                    record_retiring(data, journal, Within::Staging, &entry, noted)
                })
                .map_err(|problem| looked(&format!("removing {entry}"), problem))?;
            }
        }
        Ok(settled)
    }

    pub fn roll_back(
        data: &Dir,
        journal: &Journal,
        staging: Option<Dir>,
        installed: Option<&[String]>,
        hook: Hook<'_>,
    ) -> Result<(), String> {
        let mut journal = journal.clone();
        let marker_ours = marker_stamp(data).map_err(|problem| {
            format!("{problem}, so whether the import finished can't be told and the journal stays")
        })? == Some(journal.stamp);
        finish_recorded_retirement(data, &mut journal, staging.as_ref(), false)?;
        let needs_backups = journal.aside_identity.is_some()
            || journal.backups_identity.is_some()
            || journal.backups_made;
        let backups = if needs_backups {
            present(data, crate::adopt::BACKUPS_DIR)?
        } else {
            None
        };
        let aside = match journal.aside_identity {
            None => None,
            Some(identity) => {
                let lost = || {
                    format!(
                        "the folder the import set files aside into is gone or isn't the one it made, so the journal stays and {} is left as it is",
                        crate::adopt::BACKUPS_DIR
                    )
                };
                let name = journal.aside.as_deref().ok_or_else(lost)?;
                let opened = present(backups.as_ref().ok_or_else(lost)?, name)?.ok_or_else(lost)?;
                if opened.identity().ok() != Some(identity) {
                    return Err(lost());
                }
                Some(opened)
            }
        };
        let mut staging = staging;
        let settled = settle_interrupted(data, &mut journal, aside.as_ref(), staging.as_ref())?;
        let mut kept_names = Vec::new();
        if let Some(aside) = &aside {
            for name in &journal.in_the_way {
                if !settled.contains(name)
                    && aside
                        .kind(name)
                        .map_err(|problem| format!("looking for {name} set aside: {problem}"))?
                        .is_some()
                {
                    kept_names.push(name.clone());
                }
            }
        }
        let mut ours = Vec::new();
        for name in &journal.targets {
            if settled.contains(name) {
                continue;
            }
            let existed = journal.in_the_way.contains(name);
            if existed && !kept_names.contains(name) {
                continue;
            }
            let here = data
                .kind(name)
                .map_err(|problem| format!("looking for {name}: {problem}"))?;
            if here.is_none() {
                continue;
            }
            let never_installed = journal.phase == Phase::Staging
                || installed.is_some_and(|done| !done.contains(name))
                || staging.as_ref().is_some_and(|staged| {
                    staged
                        .identity_of(name)
                        .ok()
                        .flatten()
                        .is_some_and(|found| journal.identities.get(name) == Some(&found))
                });
            let ours_here = !never_installed
                && imported(data, name, &journal).map_err(|problem| {
                    format!("{name} can't be read to tell whether the import put it there ({problem}), so the journal stays for a later start")
                })?;
            if ours_here {
                ours.push(name.clone());
            } else if existed {
                return Err(format!(
                    "{name} here isn't the copy the import put in, so the one it set aside can't go back over it"
                ));
            }
        }
        if !ours.is_empty() && staging.is_none() {
            journal.staging_identity = None;
            journal.staging_pending = true;
            rewrite_journal(data, &journal)
                .and_then(|()| data.mkdir(&journal.staging))
                .and_then(|()| data.child(&journal.staging))
                .and_then(|made| {
                    if !made.is_empty()? || !made.owned_by_us()? {
                        return Err(invalid(format!(
                            "{} isn't the empty folder rollback just made",
                            journal.staging
                        )));
                    }
                    made.sync()?;
                    data.sync()?;
                    hook(STAGING_REMADE)?;
                    journal.staging_identity = Some(made.identity()?);
                    journal.staging_pending = false;
                    rewrite_journal(data, &journal)?;
                    staging = Some(made);
                    Ok(())
                })
                .map_err(|problem| {
                    format!(
                        "making {} to hold what rollback takes out: {problem}",
                        journal.staging
                    )
                })?;
        }
        let mut holding: Option<(String, Dir)> = None;
        if !ours.is_empty()
            && let Some(staging) = &staging
        {
            holding = Some(private_dir(staging, HOLDING_PREFIX).map_err(|problem| {
                format!("making a holding folder in {}: {problem}", journal.staging)
            })?);
        }
        let mut problems = Vec::new();
        if marker_ours {
            step(
                &mut problems,
                format!("removing {MARKER_FILE}"),
                data.remove_file(MARKER_FILE),
            );
        }
        step(
            &mut problems,
            "removing the marker's staging file".into(),
            data.remove_file(&format!("{STAGING_PREFIX}marker")),
        );
        let mut held_back = Vec::new();
        let mut restore_failed = false;
        let targets = journal.targets.clone();
        for name in &targets {
            if let Some((holding_name, private)) = &holding
                && ours.contains(name)
            {
                step(
                    &mut problems,
                    format!("checking before taking {name} out"),
                    hook(ROLLBACK_TAKING),
                );
                match data.rename_new(name, private, name) {
                    Err(problem) if not_found(&problem) => {}
                    Err(problem) => step(
                        &mut problems,
                        format!("taking {name} back out"),
                        Err(problem),
                    ),
                    Ok(()) => match imported(private, name, &journal) {
                        Ok(true) => {
                            step(
                                &mut problems,
                                format!("dropping {name}"),
                                private.remove_file(name),
                            );
                        }
                        Err(unreadable) => {
                            let put_back = private.rename_new(name, data, name);
                            held_back.push(match put_back {
                                Ok(()) => format!(
                                    "{name} couldn't be read once taken out ({unreadable}), so it went back and the journal stays for a later start"
                                ),
                                Err(problem) => format!(
                                    "{name} couldn't be read once taken out ({unreadable}) and can't go back ({problem}); it is kept in {}/{holding_name}/{name}",
                                    journal.staging
                                ),
                            });
                        }
                        Ok(false) => {
                            let put_back = remember_kept(data, &mut journal, name).and_then(|()| {
                                private
                                    .rename_new(name, data, name)
                                    .map_err(|problem| problem.to_string())
                            });
                            if let Err(problem) = put_back {
                                held_back.push(format!(
                                    "{name} changed while rollback took it out and can't go back ({problem}); it is kept in {}/{holding_name}/{name}",
                                    journal.staging
                                ));
                            }
                        }
                    },
                }
            }
            if let Some(aside) = &aside
                && kept_names.contains(name)
                && !journal.kept.contains(name)
            {
                step(
                    &mut problems,
                    format!("checking before putting {name} back"),
                    hook(ROLLBACK_RESTORING),
                );
                let put_back = match aside.rename_new(name, data, name) {
                    Err(problem) if not_found(&problem) => match data.kind(name) {
                        Ok(Some(_)) => Ok(()),
                        Ok(None) => Err(invalid(format!(
                            "{name} is neither set aside nor back at its name"
                        ))),
                        Err(looking) => Err(looking),
                    },
                    other => other,
                };
                restore_failed |= put_back.is_err();
                if let Err(problem) = put_back {
                    problems.push(format!("putting {name} back: {problem}"));
                }
            }
        }
        if aside.is_some()
            && let Err(problem) = data.sync()
        {
            problems.push(format!(
                "syncing the data folder after putting files back: {problem}"
            ));
        }
        if let (Some((holding_name, private)), Some(staging)) = (&holding, &staging)
            && held_back.is_empty()
        {
            let retired = retire_dir_noted(staging, holding_name, private, &mut |noted| {
                record_retiring(data, &mut journal, Within::Staging, holding_name, noted)
            });
            step(&mut problems, format!("removing {holding_name}"), retired);
        }
        if let Some(aside) = &aside {
            step(
                &mut problems,
                "syncing the folder set aside".into(),
                aside.sync(),
            );
        }
        let aside_kept = settled
            .iter()
            .chain(&journal.kept)
            .any(|name| journal.in_the_way.contains(name));
        if !aside_kept && !restore_failed && problems.is_empty() && held_back.is_empty() {
            if let (Some(backups), Some(aside_name), Some(aside)) =
                (&backups, journal.aside.clone(), &aside)
            {
                let retired = retire_dir_noted(backups, &aside_name, aside, &mut |noted| {
                    let removed = matches!(noted, Noted::Removed);
                    record_retiring(data, &mut journal, Within::Backups, &aside_name, noted)?;
                    if removed {
                        hook(ASIDE_RETIRED)?;
                    }
                    Ok(())
                });
                step(&mut problems, format!("removing {aside_name}"), retired);
                step(
                    &mut problems,
                    format!("syncing {}", crate::adopt::BACKUPS_DIR),
                    backups.sync(),
                );
            }
            if problems.is_empty()
                && journal.backups_made
                && let Some(backups) = &backups
                && backups.identity().ok() == journal.backups_identity
            {
                let retired =
                    retire_dir_noted(data, crate::adopt::BACKUPS_DIR, backups, &mut |noted| {
                        record_retiring(
                            data,
                            &mut journal,
                            Within::Data,
                            crate::adopt::BACKUPS_DIR,
                            noted,
                        )
                    });
                step(
                    &mut problems,
                    format!("removing {}", crate::adopt::BACKUPS_DIR),
                    retired,
                );
            }
        }
        problems.extend(held_back);
        if problems.is_empty()
            && let Err(problem) = clear_transaction_staging(data, &mut journal, staging.as_ref())
        {
            problems.push(problem);
        }
        if let Err(problem) = data.sync() {
            problems.push(format!("syncing the data folder: {problem}"));
        }
        if !problems.is_empty() {
            return Err(problems.join("; "));
        }
        data.remove_file(JOURNAL_FILE)
            .and_then(|()| data.sync())
            .map_err(|problem| format!("removing {JOURNAL_FILE}: {problem}"))
    }

    fn step(problems: &mut Vec<String>, what: String, done: std::io::Result<()>) {
        if let Err(problem) = quietly(done) {
            problems.push(format!("{what}: {problem}"));
        }
    }

    fn commit(data: &Dir, journal: &Journal, staging: Option<&Dir>) -> std::io::Result<()> {
        let mut journal = journal.clone();
        finish_recorded_retirement(data, &mut journal, staging, true)
            .map_err(std::io::Error::other)?;
        clear_transaction_staging(data, &mut journal, staging).map_err(std::io::Error::other)?;
        data.sync()?;
        data.remove_file(JOURNAL_FILE)?;
        data.sync()
    }

    pub fn recover(data: &Dir) -> Result<Recovered, Failure> {
        recover_with(data, &|_| Ok(()))
    }

    fn journaled_staging(
        data: &Dir,
        journal: &mut Journal,
        committed: bool,
    ) -> Result<Option<Dir>, String> {
        let name = journal.staging.clone();
        let looked = |problem: std::io::Error| format!("looking at {name}: {problem}");
        let Some(found) = data.identity_of(&name).map_err(looked)? else {
            return Ok(None);
        };
        let is_dir = data.kind(&name).map_err(looked)? == Some(Kind::Dir);
        if is_dir && journal.staging_identity == Some(found) {
            if let Ok(opened) = data.child(&name)
                && opened.identity().ok() == Some(found)
            {
                return Ok(Some(opened));
            }
        } else if is_dir
            && journal.staging_pending
            && !committed
            && let Ok(opened) = data.child(&name)
            && opened.identity().ok() == Some(found)
            && opened.is_empty().unwrap_or(false)
            && opened.owned_by_us().unwrap_or(false)
        {
            journal.staging_identity = Some(found);
            journal.staging_pending = false;
            rewrite_journal(data, journal)
                .map_err(|problem| format!("rewriting {JOURNAL_FILE}: {problem}"))?;
            return Ok(Some(opened));
        }
        if committed {
            return Ok(None);
        }
        Err(format!(
            "{name} isn't the staging folder the import made, so it is left alone and the journal stays"
        ))
    }

    pub fn recover_with(data: &Dir, hook: Hook<'_>) -> Result<Recovered, Failure> {
        let mut journal = match journal(data) {
            Ok(Some(journal)) => journal,
            Ok(None) => return Ok(Recovered::Nothing),
            Err(problem) => {
                return Err(Failure::Stranded {
                    problem,
                    undo: format!("{JOURNAL_FILE} is left for a later start"),
                });
            }
        };
        let committed = match marker_stamp(data) {
            Ok(stamp) => stamp == Some(journal.stamp),
            Err(problem) => {
                return Err(Failure::Stranded {
                    problem,
                    undo: "whether the import finished can't be told, so the journal and the folder stay as they are".into(),
                });
            }
        };
        let staging = match journaled_staging(data, &mut journal, committed) {
            Ok(staging) => staging,
            Err(undo) => {
                return Err(Failure::Stranded {
                    problem: std::io::Error::other("an interrupted import was found"),
                    undo,
                });
            }
        };
        if committed {
            return commit(data, &journal, staging.as_ref())
                .map(|()| Recovered::Committed)
                .map_err(|problem| Failure::Stranded {
                    problem,
                    undo: "finishing a committed import".into(),
                });
        }
        roll_back(data, &journal, staging, None, hook)
            .map(|()| Recovered::RolledBack)
            .map_err(|undo| Failure::Stranded {
                problem: std::io::Error::other("an interrupted import was found"),
                undo,
            })
    }

    fn listing(source: &Dir) -> std::io::Result<Vec<String>> {
        let mut names = Vec::new();
        for name in source.names()? {
            if importable(&name) && source.kind(&name)? == Some(Kind::File) {
                names.push(name);
            }
        }
        if names.len() > MAX_FILES {
            return Err(invalid(format!(
                "more than {MAX_FILES} documents to carry over"
            )));
        }
        names.sort();
        Ok(names)
    }

    fn copy_bounded(
        source: &Dir,
        name: &str,
        staging: &Dir,
        to: &str,
        budget: &mut u64,
        made: &mut Made,
    ) -> std::io::Result<()> {
        use sha2::{Digest, Sha256};
        let cap = MAX_FILE.min(*budget);
        let mut limited = source.read_file(name)?.take(cap + 1);
        let mut copy = staging.create(to)?;
        let identity = file_identity(&copy)?;
        let mut hasher = Sha256::new();
        let copied = (|| {
            let mut buffer = vec![0u8; 64 * 1024];
            let mut copied = 0u64;
            loop {
                let read = limited.read(&mut buffer)?;
                if read == 0 {
                    return Ok::<Option<u64>, std::io::Error>(Some(copied));
                }
                let room = usize::try_from(cap - copied).unwrap_or(usize::MAX);
                let kept = read.min(room);
                let mut left = &buffer[..kept];
                while !left.is_empty() {
                    match copy.write(left) {
                        Ok(0) => return Err(std::io::ErrorKind::WriteZero.into()),
                        Ok(written) => {
                            hasher.update(&left[..written]);
                            copied += written as u64;
                            left = &left[written..];
                        }
                        Err(problem) if problem.kind() == std::io::ErrorKind::Interrupted => {}
                        Err(problem) => return Err(problem),
                    }
                }
                if kept < read {
                    return Ok(None);
                }
            }
        })();
        made.insert(to.to_owned(), (identity, hex(&hasher.finalize())));
        let Some(copied) = copied? else {
            return Err(invalid(format!("{name} is larger than an import carries")));
        };
        *budget -= copied;
        copy.flush()?;
        copy.sync_all()
    }

    fn stamped_session(staging: &Dir, made: &mut Made) -> std::io::Result<()> {
        let mut bytes = Vec::new();
        staging
            .read_file(SESSION)?
            .take(MAX_FILE + 1)
            .read_to_end(&mut bytes)?;
        let mut session: serde_json::Value = serde_json::from_slice(&bytes)
            .map_err(|problem| invalid(format!("{WEBUI_SESSION} isn't JSON: {problem}")))?;
        let Some(fields) = session.as_object_mut() else {
            return Err(invalid(format!("{WEBUI_SESSION} isn't an object")));
        };
        if fields.contains_key("version") {
            return Ok(());
        }
        fields.insert("version".into(), UNSTAMPED_SESSION_VERSION.into());
        let stamped = serde_json::to_vec(&session)?;
        use sha2::{Digest, Sha256};
        if stamped.len() as u64 > MAX_FILE {
            return Err(invalid(format!(
                "{WEBUI_SESSION} is larger than an import carries once it is given a version"
            )));
        }
        quietly(staging.remove_file(STAMPED_SESSION))?;
        let mut file = staging.create(STAMPED_SESSION)?;
        let identity = file_identity(&file)?;
        let mut hasher = Sha256::new();
        let mut left = stamped.as_slice();
        let written = loop {
            if left.is_empty() {
                break Ok(());
            }
            match file.write(left) {
                Ok(0) => break Err(std::io::ErrorKind::WriteZero.into()),
                Ok(count) => {
                    hasher.update(&left[..count]);
                    left = &left[count..];
                }
                Err(problem) if problem.kind() == std::io::ErrorKind::Interrupted => {}
                Err(problem) => break Err(problem),
            }
        };
        made.insert(
            STAMPED_SESSION.to_owned(),
            (identity, hex(&hasher.finalize())),
        );
        written?;
        file.sync_all()?;
        drop(file);
        staging.rename(STAMPED_SESSION, staging, SESSION)?;
        if let Some(stamped_entry) = made.remove(STAMPED_SESSION) {
            made.insert(SESSION.to_owned(), stamped_entry);
        }
        staging.sync()
    }

    fn session_loads(staging: &Dir) -> std::io::Result<()> {
        let mut bytes = Vec::new();
        staging
            .read_file(SESSION)?
            .take(MAX_FILE + 1)
            .read_to_end(&mut bytes)?;
        ardia_state::persistence::session::usable_session(&bytes)
            .map(drop)
            .map_err(|problem| {
                invalid(format!(
                    "this app wouldn't open the earlier session ({problem})"
                ))
            })
    }

    fn apply(
        data: &Dir,
        staging: &Dir,
        journal: &mut Journal,
        source: &Path,
        installed: &mut Vec<String>,
        hook: Hook<'_>,
    ) -> std::io::Result<()> {
        let mut moves = 0;
        let next = |moves: &mut usize| {
            *moves += 1;
            hook(*moves)
        };
        if let Some(aside_name) = journal.aside.clone() {
            match data.mkdir(crate::adopt::BACKUPS_DIR) {
                Ok(()) => {
                    let made = data.child(crate::adopt::BACKUPS_DIR)?;
                    if made.is_empty()? && made.owned_by_us()? {
                        made.sync()?;
                        data.sync()?;
                        journal.backups_made = true;
                        journal.backups_identity = Some(made.identity()?);
                        rewrite_journal(data, journal)?;
                    }
                }
                Err(problem) if problem.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(problem) => return Err(problem),
            }
            let backups = data.child(crate::adopt::BACKUPS_DIR)?;
            let aside_name = aside_name.as_str();
            backups.mkdir(aside_name)?;
            hook(ASIDE_MADE)?;
            let aside = backups.child(aside_name)?;
            if !aside.is_empty()? || !aside.owned_by_us()? {
                return Err(invalid(format!(
                    "{aside_name} isn't the empty folder the import just made, so nothing is set aside into it"
                )));
            }
            aside.sync()?;
            backups.sync()?;
            data.sync()?;
            journal.aside_identity = Some(aside.identity()?);
            rewrite_journal(data, journal)?;
            for name in &journal.in_the_way {
                next(&mut moves)?;
                data.rename_new(name, &aside, name)?;
            }
            aside.sync()?;
            backups.sync()?;
        }
        journal.phase = Phase::Installing;
        rewrite_journal(data, journal)?;
        for name in journal.targets.clone() {
            next(&mut moves)?;
            staging.rename_new(&name, data, &name)?;
            installed.push(name);
        }
        data.sync()?;
        let marker = serde_json::json!({
            "version": 1,
            "importedAt": journal.stamp,
            "from": source.to_string_lossy(),
            "files": journal.targets,
            "keptAside": journal.aside.as_ref().map(|aside| format!("{}/{aside}", crate::adopt::BACKUPS_DIR)),
            "app": crate::cli::current_app_version(),
        });
        let staged_marker = format!("{STAGING_PREFIX}marker");
        quietly(data.remove_file(&staged_marker))?;
        {
            let mut file = data.create(&staged_marker)?;
            file.write_all(&serde_json::to_vec_pretty(&marker)?)?;
            file.sync_all()?;
        }
        next(&mut moves)?;
        data.rename(&staged_marker, data, MARKER_FILE)?;
        next(&mut moves)?;
        data.sync()?;
        next(&mut moves)
    }

    pub fn open_folder(data_dir: &Path) -> std::io::Result<(Dir, PathBuf)> {
        std::fs::create_dir_all(data_dir)?;
        let data = Dir::open_unfollowed(data_dir)?;
        let real = data.real_path()?;
        Ok((data, real))
    }

    pub fn open_engine(engine_dir: &Path) -> std::io::Result<Option<(Dir, PathBuf)>> {
        match Dir::open_unfollowed(engine_dir) {
            Ok(engine) => {
                let real = engine.real_path()?;
                Ok(Some((engine, real)))
            }
            Err(problem) if not_found(&problem) => Ok(None),
            Err(problem) => Err(problem),
        }
    }

    fn ancestor_identities(path: &Path) -> Vec<(u64, u64)> {
        use std::os::unix::fs::MetadataExt;
        path.ancestors()
            .filter_map(|folder| std::fs::metadata(folder).ok())
            .map(|metadata| (metadata.dev(), metadata.ino()))
            .collect()
    }

    pub fn same_folder_chain(one: &Path, other: &Path) -> bool {
        use std::os::unix::fs::MetadataExt;
        let identity = |path: &Path| {
            std::fs::metadata(path)
                .ok()
                .map(|metadata| (metadata.dev(), metadata.ino()))
        };
        let inside = |path: &Path, folder: &Path| {
            identity(folder).is_some_and(|folder| ancestor_identities(path).contains(&folder))
        };
        inside(one, other) || inside(other, one)
    }

    pub fn overlap(engine: &Path, data: &Path) -> Option<std::io::Error> {
        let documents = documents_of(engine);
        let profile = engine.join(HOST_PROFILE);
        let aliased = same_folder_chain(engine, data)
            || same_folder_chain(&profile, data)
            || same_folder_chain(&documents, data);
        (aliased || engine.starts_with(data) || data.starts_with(engine)).then(|| {
            invalid(format!(
                "{} and {} overlap, so neither can be carried into the other",
                engine.display(),
                data.display()
            ))
        })
    }

    pub fn import_with(
        engine_dir: &Path,
        data_dir: &Path,
        stamp: u128,
        hook: Hook<'_>,
    ) -> Result<Imported, Failure> {
        let (data, data_path) = open_folder(data_dir).map_err(Failure::Untouched)?;
        let engine = open_engine(engine_dir).map_err(Failure::Untouched)?;
        import_in(
            engine.as_ref().map(|(dir, real)| (dir, real.as_path())),
            &data,
            &data_path,
            stamp,
            hook,
        )
    }

    pub fn import_in(
        engine: Option<(&Dir, &Path)>,
        data: &Dir,
        data_path: &Path,
        stamp: u128,
        hook: Hook<'_>,
    ) -> Result<Imported, Failure> {
        let untouched = Failure::Untouched;
        if let Some((_, engine_path)) = engine
            && let Some(problem) = overlap(engine_path, data_path)
        {
            return Err(Failure::Untouched(problem));
        }
        recover(data)?;
        if marker_stamp(data).map_err(untouched)?.is_some() {
            return Ok(Imported::AlreadyImported);
        }
        let Some((engine, engine_path)) = engine else {
            return Ok(Imported::NothingToImport);
        };
        let Some(source) = engine
            .child(HOST_PROFILE)
            .and_then(|profile| profile.child(DOCUMENTS_DIR))
            .ok()
        else {
            return Ok(Imported::NothingToImport);
        };
        if source.kind(WEBUI_SESSION).map_err(untouched)? != Some(Kind::File) {
            return Ok(Imported::NothingToImport);
        }
        let mut names = listing(&source).map_err(untouched)?;
        if data.kind(TELEMETRY_CONSENT).map_err(untouched)?.is_some() {
            names.retain(|name| !TELEMETRY_DOCUMENTS.contains(&name.as_str()));
        }
        if !exclusive_moves_work(data).map_err(untouched)? {
            return Err(Failure::Untouched(invalid(
                "this filesystem can't move a file without risking replacing one already at its name, so nothing is carried over"
                    .to_owned(),
            )));
        }
        let staging_name = format!("{STAGING_PREFIX}{stamp}");
        let staging = data
            .mkdir(&staging_name)
            .and_then(|()| data.child(&staging_name))
            .and_then(|staging| data.sync().map(|()| staging))
            .map_err(untouched)?;
        let mut made = Made::new();
        let staged = (|| {
            let mut budget = MAX_TOTAL;
            for name in &names {
                copy_bounded(
                    &source,
                    name,
                    &staging,
                    target_name(name),
                    &mut budget,
                    &mut made,
                )?;
            }
            stamped_session(&staging, &mut made)?;
            session_loads(&staging)?;
            staging.sync()?;
            let mut digests = std::collections::BTreeMap::new();
            for name in &names {
                let target = target_name(name);
                let digest = digest_of(&staging, target)?
                    .ok_or_else(|| invalid(format!("{target} is larger than an import carries")))?;
                digests.insert(target.to_owned(), digest);
            }
            Ok::<std::collections::BTreeMap<String, String>, std::io::Error>(digests)
        })();
        let digests = match staged {
            Ok(digests) => digests,
            Err(problem) => {
                let _ = clear_staging(
                    data,
                    &staging_name,
                    &staging,
                    |name| made.contains_key(name),
                    |dir, name| made_here(dir, name, &made),
                    &mut unnoted,
                );
                return Err(Failure::Untouched(problem));
            }
        };
        let targets: Vec<String> = names
            .iter()
            .map(|name| target_name(name).to_owned())
            .collect();
        let mut in_the_way = Vec::new();
        for name in &targets {
            if data.kind(name).map_err(untouched)?.is_some() {
                in_the_way.push(name.clone());
            }
        }
        let mut journal = Journal {
            kept: Vec::new(),
            backups_identity: None,
            aside_identity: None,
            staging_identity: Some(staging.identity().map_err(untouched)?),
            staging_pending: false,
            phase: Phase::Staging,
            retiring: None,
            identities: made
                .iter()
                .filter(|(name, _)| targets.contains(*name))
                .map(|(name, (identity, _))| (name.clone(), *identity))
                .collect(),
            version: 1,
            stamp: stamp as u64,
            staging: staging_name.clone(),
            aside: (!in_the_way.is_empty()).then(|| format!("{KEPT_ASIDE_PREFIX}{stamp}")),
            backups_made: false,
            targets: targets.clone(),
            in_the_way,
            digests,
        };
        let journaled = (|| {
            let bytes = serde_json::to_vec_pretty(&journal)?;
            let temp = format!("{STAGING_PREFIX}journal");
            quietly(data.remove_file(&temp))?;
            {
                let mut file = data.create(&temp)?;
                file.write_all(&bytes)?;
                file.sync_all()?;
            }
            data.rename(&temp, data, JOURNAL_FILE)?;
            hook(JOURNAL_WRITTEN)?;
            data.sync()
        })();
        if let Err(problem) = journaled {
            let swept = clear_staging(
                data,
                &staging_name,
                &staging,
                |name| made.contains_key(name),
                |dir, name| made_here(dir, name, &made),
                &mut unnoted,
            );
            if let Err(undo) = swept
                && data.kind(JOURNAL_FILE).ok().flatten().is_some()
            {
                return Err(Failure::Stranded {
                    problem,
                    undo: format!(
                        "the staged files couldn't be cleared ({undo}), so the journal stays and the next start clears them"
                    ),
                });
            }
            let cleared = hook(JOURNAL_CLEARED)
                .and_then(|()| quietly(data.remove_file(JOURNAL_FILE)))
                .and_then(|()| data.sync());
            return Err(match cleared {
                Ok(()) => Failure::Untouched(problem),
                Err(undo) => Failure::Stranded {
                    problem,
                    undo: format!(
                        "the journal couldn't be cleared, so the next start replays it: {undo}"
                    ),
                },
            });
        }
        let source_path = engine_path.join(HOST_PROFILE).join(DOCUMENTS_DIR);
        let mut installed = Vec::new();
        if let Err(problem) = apply(
            data,
            &staging,
            &mut journal,
            &source_path,
            &mut installed,
            hook,
        ) {
            match marker_stamp(data) {
                Ok(stamp) if stamp == Some(journal.stamp) => {
                    return Err(Failure::Stranded {
                        problem,
                        undo: "the marker is in place but not known to be on disk, so the journal stays and the next start finishes the import".into(),
                    });
                }
                Ok(_) => {}
                Err(unreadable) => {
                    return Err(Failure::Stranded {
                        problem,
                        undo: format!(
                            "{unreadable}, so whether the import finished can't be told and the journal stays"
                        ),
                    });
                }
            }
            return match roll_back(data, &journal, Some(staging), Some(&installed), hook) {
                Ok(()) => Err(Failure::Untouched(problem)),
                Err(undo) => Err(Failure::Stranded { problem, undo }),
            };
        }
        if let Err(problem) = commit(data, &journal, Some(&staging)) {
            return Err(Failure::Stranded {
                problem,
                undo: "the import is in place but its journal couldn't be cleared, so the next start finishes it".into(),
            });
        }
        Ok(Imported::Done {
            files: targets.len(),
            kept_aside: journal
                .aside
                .map(|aside| data_path.join(crate::adopt::BACKUPS_DIR).join(aside)),
        })
    }

    pub fn recover_in(data_dir: &Path) -> Result<Recovered, Failure> {
        if std::fs::symlink_metadata(data_dir).is_err() {
            return Ok(Recovered::Nothing);
        }
        let (data, _) = open_folder(data_dir).map_err(Failure::Untouched)?;
        recover(&data)
    }
}

#[cfg(unix)]
pub fn import(engine_dir: &Path, data_dir: &Path, stamp: u128) -> Result<Imported, Failure> {
    imp::import_with(engine_dir, data_dir, stamp, &|_| Ok(()))
}

#[cfg(not(unix))]
pub fn import(_: &Path, _: &Path, _: u128) -> Result<Imported, Failure> {
    Ok(Imported::NothingToImport)
}

#[cfg(unix)]
pub fn recover_in(data_dir: &Path) -> Result<Recovered, Failure> {
    imp::recover_in(data_dir)
}

#[cfg(not(unix))]
pub fn recover_in(_: &Path) -> Result<Recovered, Failure> {
    Ok(Recovered::Nothing)
}

pub fn imported(data_dir: &Path) -> bool {
    std::fs::symlink_metadata(data_dir.join(MARKER_FILE))
        .is_ok_and(|meta| meta.file_type().is_file())
}

#[cfg(unix)]
#[derive(Debug)]
pub struct DataFolder {
    dir: at::Dir,
    real: PathBuf,
    identity: (u64, u64),
    engine: Option<(at::Dir, PathBuf)>,
}

#[cfg(not(unix))]
#[derive(Debug)]
pub struct DataFolder {
    path: PathBuf,
}

impl DataFolder {
    #[cfg(unix)]
    pub fn open_at(data_dir: &Path, engine_dir: Option<&Path>) -> Result<DataFolder, String> {
        let refused = |problem: std::io::Error| {
            format!(
                "Ardia didn't start because it couldn't open its data folder {}: {problem}",
                data_dir.display()
            )
        };
        let (dir, real) = imp::open_folder(data_dir).map_err(refused)?;
        let identity = dir.identity().map_err(refused)?;
        let engine = match engine_dir {
            Some(engine_dir) => imp::open_engine(engine_dir).map_err(|problem| {
                format!(
                    "Ardia didn't start because it couldn't open the earlier Linux app's profile {}: {problem}",
                    engine_dir.display()
                )
            })?,
            None => None,
        };
        if let Some((_, engine_real)) = &engine
            && imp::overlap(engine_real, &real).is_some()
        {
            return Err(format!(
                "Ardia didn't start because its data folder {} ({}) and the earlier Linux app's profile {} overlap; point one of them elsewhere",
                data_dir.display(),
                real.display(),
                engine_real.display()
            ));
        }
        Ok(DataFolder {
            dir,
            real,
            identity,
            engine,
        })
    }

    #[cfg(unix)]
    pub fn open(config: &crate::cli::LaunchConfig) -> Result<DataFolder, String> {
        DataFolder::open_at(&config.data_dir, config.kept_engine_dir.as_deref())
    }

    #[cfg(not(unix))]
    pub fn open(config: &crate::cli::LaunchConfig) -> Result<DataFolder, String> {
        Ok(DataFolder {
            path: config.data_dir.clone(),
        })
    }

    #[cfg(unix)]
    pub fn claim(&self) -> std::io::Result<crate::instance::Claim> {
        let file = self.dir.open_lock(crate::instance::LOCK_FILE)?;
        Ok(
            match crate::instance::claim_file(file, self.real.join(crate::instance::LOCK_FILE))? {
                crate::instance::Claim::Ours(lock) => {
                    crate::instance::Claim::Ours(lock.bound_to(self.identity))
                }
                taken => taken,
            },
        )
    }

    #[cfg(not(unix))]
    pub fn claim(&self) -> std::io::Result<crate::instance::Claim> {
        crate::instance::claim(&self.path)
    }

    #[cfg(target_os = "linux")]
    pub fn pinned_path(&self) -> Option<PathBuf> {
        Some(PathBuf::from(format!(
            "/proc/self/fd/{}",
            self.dir.raw_fd()
        )))
    }

    #[cfg(not(target_os = "linux"))]
    pub fn pinned_path(&self) -> Option<PathBuf> {
        None
    }

    #[cfg(unix)]
    pub fn is(&self, path: &Path) -> bool {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(path).is_ok_and(|meta| (meta.dev(), meta.ino()) == self.identity)
    }

    #[cfg(not(unix))]
    pub fn is(&self, _: &Path) -> bool {
        true
    }
}

#[cfg(unix)]
fn recover_folder(folder: &DataFolder) -> Result<Recovered, Failure> {
    imp::recover(&folder.dir)
}

#[cfg(not(unix))]
fn recover_folder(_: &DataFolder) -> Result<Recovered, Failure> {
    Ok(Recovered::Nothing)
}

#[cfg(unix)]
fn import_folder(folder: &DataFolder, stamp: u128) -> Result<Imported, Failure> {
    imp::import_in(
        folder
            .engine
            .as_ref()
            .map(|(dir, real)| (dir, real.as_path())),
        &folder.dir,
        &folder.real,
        stamp,
        &|_| Ok(()),
    )
}

#[cfg(not(unix))]
fn import_folder(_: &DataFolder, _: u128) -> Result<Imported, Failure> {
    Ok(Imported::NothingToImport)
}

pub fn has_valid_marker(data_dir: &Path) -> bool {
    let marker = data_dir.join(MARKER_FILE);
    let Ok(meta) = std::fs::symlink_metadata(&marker) else {
        return false;
    };
    if !meta.file_type().is_file() || meta.len() > crate::adopt::MAX_SMALL_DOC {
        return false;
    }
    std::fs::read(&marker)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .is_some_and(|marker| {
            marker
                .get("importedAt")
                .and_then(serde_json::Value::as_u64)
                .is_some()
        })
}

fn count_for_start(config: &crate::cli::LaunchConfig, field: &'static str) {
    if let Some(pending) = crate::adopt::PendingCounts::for_start(&config.data_dir)
        && let Err(problem) = pending.record(field)
    {
        log::warn!("couldn't keep the {field} count: {problem}");
    }
}

fn stranded_start(config: &crate::cli::LaunchConfig, problem: &Failure) -> String {
    format!(
        "Ardia didn't start because an import of the earlier Linux app's documents into {} stopped halfway: {problem}",
        config.data_dir.display()
    )
}

pub fn recover_for_start(
    config: &crate::cli::LaunchConfig,
    folder: &DataFolder,
) -> Result<(), String> {
    match recover_folder(folder) {
        Ok(Recovered::Nothing) => Ok(()),
        Ok(recovered) => {
            log::warn!(
                "finished an interrupted import of the earlier Linux app's documents: {recovered:?}"
            );
            count_for_start(config, RECOVERIES);
            Ok(())
        }
        Err(Failure::Untouched(problem)) => {
            log::warn!("couldn't look for an interrupted import: {problem}");
            Ok(())
        }
        Err(problem) => {
            count_for_start(config, IMPORT_FAILURES);
            Err(stranded_start(config, &problem))
        }
    }
}

pub fn import_for_start(
    config: &crate::cli::LaunchConfig,
    folder: &DataFolder,
) -> Result<(), String> {
    let counted = |field: &'static str| count_for_start(config, field);
    let stranded = |problem: &Failure| stranded_start(config, problem);
    let Some(engine_dir) = config.kept_engine_dir.as_deref() else {
        return Ok(());
    };
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or_default();
    let source = documents_of(engine_dir);
    match import_folder(folder, stamp) {
        Ok(Imported::Done { files, kept_aside }) => {
            log::info!(
                "carried {files} documents of the earlier Linux app over from {}{}",
                source.display(),
                kept_aside
                    .map(|aside| format!(", keeping what was here in {}", aside.display()))
                    .unwrap_or_default()
            );
            counted(IMPORTS);
            Ok(())
        }
        Ok(Imported::AlreadyImported | Imported::NothingToImport) => Ok(()),
        Err(Failure::Untouched(problem)) => {
            log::error!(
                "couldn't carry the earlier Linux app's documents over from {}; nothing changed and the next start tries again: {problem}",
                source.display()
            );
            counted(IMPORT_FAILURES);
            Ok(())
        }
        Err(problem) => {
            counted(IMPORT_FAILURES);
            Err(stranded(&problem))
        }
    }
}

#[cfg(all(test, unix))]
mod tests;
