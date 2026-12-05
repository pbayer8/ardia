use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use ardia_engine::{BrowserEngine, EngineProfileId, Services};
use ardia_state::BrowserState;
use parking_lot::{Condvar, Mutex};
use serde_json::{Map, Value, json};

use crate::coordinator::AppCoordinator;
use crate::folder_watch::FolderWatcher;

pub const SCRIPTS_DIR: &str = "Scripts";
const EXTENSION_DIR: &str = "extension";
const GENERATION_FILE: &str = "generation";
const STATUS_FILE: &str = "status.json";
const LOCK_FILE: &str = ".lock";
const MANIFEST_FILE: &str = "manifest.json";
const STATUS_VERSION: i64 = 1;
const MANIFEST_LIMIT: u64 = 1 << 20;
const GENERATION_LIMIT: u64 = 64;
const STATUS_LIMIT: u64 = 1 << 20;
const FIRST_RETRY: Duration = Duration::from_millis(150);
const MAX_RETRY: Duration = Duration::from_secs(2);
const BUSY_RETRIES: u32 = 40;
const PENDING_RETRIES: u32 = 8;
const TROUBLE_RETRIES: u32 = 4;
const WATCH_ATTEMPTS: u32 = 5;
const ENGINE_RETRIES: u32 = 6;
const STATUS_WRITE_RETRIES: u32 = 4;
const BLOCKED_MESSAGE: &str =
    "Ardia Scripts can only hold content scripts, and the engine blocked this copy.";
const UNFINISHED_MESSAGE: &str = "The Scripts install didn't finish: Scripts/extension/generation is missing or older than Scripts/generation.";

const TOP_KEYS: &[&str] = &[
    "manifest_version",
    "name",
    "version",
    "description",
    "content_scripts",
];
const ENTRY_KEYS: &[&str] = &[
    "matches",
    "exclude_matches",
    "include_globs",
    "exclude_globs",
    "js",
    "css",
    "run_at",
    "all_frames",
    "world",
    "match_about_blank",
    "match_origin_as_fallback",
];
const STRING_LIST_KEYS: &[&str] = &[
    "matches",
    "exclude_matches",
    "include_globs",
    "exclude_globs",
    "js",
    "css",
];
const FLAG_KEYS: &[&str] = &[
    "all_frames",
    "match_about_blank",
    "match_origin_as_fallback",
];
const RUN_ATS: &[&str] = &["document_start", "document_end", "document_idle"];
const WORLDS: &[&str] = &["ISOLATED", "MAIN"];

pub fn plain_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', ':', '\0'])
}

fn refused_input(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, what.to_owned())
}

pub(crate) struct Held {
    file: std::fs::File,
}

impl Drop for Held {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

fn try_shared(file: std::fs::File) -> io::Result<Option<Held>> {
    match file.try_lock_shared() {
        Ok(()) => Ok(Some(Held { file })),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(problem)) => Err(problem),
    }
}

pub fn chromium_version(version: &str) -> bool {
    let parts: Vec<&str> = version.split('.').collect();
    (1..=4).contains(&parts.len())
        && parts.iter().enumerate().all(|(index, part)| {
            !part.is_empty()
                && part.bytes().all(|b| b.is_ascii_digit())
                && part
                    .parse::<u32>()
                    .is_ok_and(|value| index > 0 || value.to_string() == *part)
        })
}

#[cfg(unix)]
mod fd_tree {
    use std::ffi::CString;
    use std::fs::File;
    use std::io::{self, Write};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;
    use std::path::Path;

    use super::{Held, refused_input};

    pub struct Dir(OwnedFd);

    fn c_name(name: &str) -> io::Result<CString> {
        if !super::plain_name(name) {
            return Err(refused_input("not a plain name"));
        }
        CString::new(name).map_err(|_| refused_input("not a plain name"))
    }

    fn owned(fd: libc::c_int) -> io::Result<OwnedFd> {
        if fd < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(unsafe { OwnedFd::from_raw_fd(fd) })
        }
    }

    fn names_a_link(problem: &io::Error) -> bool {
        matches!(problem.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR))
    }

    pub fn stamp_of(meta: &std::fs::Metadata) -> String {
        format!(
            "{}:{}:{:o}:{}:{}.{}:{}.{}",
            meta.dev(),
            meta.ino(),
            meta.mode(),
            meta.len(),
            meta.mtime(),
            meta.mtime_nsec(),
            meta.ctime(),
            meta.ctime_nsec()
        )
    }

    impl Dir {
        pub fn open(path: &Path) -> io::Result<Dir> {
            let name = CString::new(path.as_os_str().as_bytes())
                .map_err(|_| refused_input("not a folder path"))?;
            owned(unsafe {
                libc::open(
                    name.as_ptr(),
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
                )
            })
            .map(Dir)
        }

        pub fn sub(&self, name: &str) -> io::Result<Option<Dir>> {
            let c = c_name(name)?;
            match owned(unsafe {
                libc::openat(
                    self.0.as_raw_fd(),
                    c.as_ptr(),
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                )
            }) {
                Ok(fd) => Ok(Some(Dir(fd))),
                Err(problem) if problem.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(problem) if names_a_link(&problem) => Err(refused_input("not a plain folder")),
                Err(problem) => Err(problem),
            }
        }

        pub fn make_sub(&self, name: &str) -> io::Result<()> {
            let c = c_name(name)?;
            if unsafe { libc::mkdirat(self.0.as_raw_fd(), c.as_ptr(), 0o755) } == 0 {
                return Ok(());
            }
            let problem = io::Error::last_os_error();
            if problem.kind() == io::ErrorKind::AlreadyExists {
                Ok(())
            } else {
                Err(problem)
            }
        }

        pub fn file(&self, name: &str) -> io::Result<Option<File>> {
            let c = c_name(name)?;
            let fd = match owned(unsafe {
                libc::openat(
                    self.0.as_raw_fd(),
                    c.as_ptr(),
                    libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
                )
            }) {
                Ok(fd) => fd,
                Err(problem) if problem.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(problem) if names_a_link(&problem) => {
                    return Err(refused_input("not a plain file"));
                }
                Err(problem) => return Err(problem),
            };
            let file = File::from(fd);
            if !file.metadata()?.is_file() {
                return Err(refused_input("not a plain file"));
            }
            Ok(Some(file))
        }

        pub fn stamp(&self) -> io::Result<String> {
            File::from(self.0.try_clone()?)
                .metadata()
                .map(|meta| stamp_of(&meta))
        }

        pub fn identity(&self) -> io::Result<(u64, u64)> {
            File::from(self.0.try_clone()?)
                .metadata()
                .map(|meta| (meta.dev(), meta.ino()))
        }

        pub fn lock_shared(&self, name: &str) -> io::Result<Option<Held>> {
            let c = c_name(name)?;
            let fd = owned(unsafe {
                libc::openat(
                    self.0.as_raw_fd(),
                    c.as_ptr(),
                    libc::O_RDWR
                        | libc::O_CREAT
                        | libc::O_NOFOLLOW
                        | libc::O_CLOEXEC
                        | libc::O_NONBLOCK,
                    0o644 as libc::c_uint,
                )
            })
            .map_err(|problem| {
                if names_a_link(&problem) {
                    refused_input("not a plain file")
                } else {
                    problem
                }
            })?;
            let file = File::from(fd);
            if !file.metadata()?.is_file() {
                return Err(refused_input("not a plain file"));
            }
            super::try_shared(file)
        }

        pub fn write_atomic(&self, name: &str, temp: &str, bytes: &[u8]) -> io::Result<()> {
            let target = c_name(name)?;
            let staged = c_name(temp)?;
            let dir = self.0.as_raw_fd();
            let fd = owned(unsafe {
                libc::openat(
                    dir,
                    staged.as_ptr(),
                    libc::O_WRONLY
                        | libc::O_CREAT
                        | libc::O_EXCL
                        | libc::O_NOFOLLOW
                        | libc::O_CLOEXEC,
                    0o644 as libc::c_uint,
                )
            })?;
            let mut file = File::from(fd);
            let wrote = file.write_all(bytes).and_then(|()| file.sync_all());
            drop(file);
            let placed = wrote.and_then(|()| {
                if unsafe { libc::renameat(dir, staged.as_ptr(), dir, target.as_ptr()) } == 0 {
                    Ok(())
                } else {
                    Err(io::Error::last_os_error())
                }
            });
            if placed.is_err() {
                unsafe { libc::unlinkat(dir, staged.as_ptr(), 0) };
            }
            placed
        }
    }
}

#[cfg(any(not(unix), test))]
#[cfg_attr(all(unix, test), allow(dead_code))]
mod path_tree {
    use std::fs::{File, Metadata};
    use std::io::{self, Write};
    use std::path::{Path, PathBuf};

    use super::refused_input;

    use super::Held;

    pub struct Dir(PathBuf);

    #[cfg(windows)]
    fn is_reparse(meta: &Metadata) -> bool {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }

    #[cfg(not(windows))]
    fn is_reparse(meta: &Metadata) -> bool {
        meta.file_type().is_symlink()
    }

    fn child(dir: &Path, name: &str) -> io::Result<PathBuf> {
        if !super::plain_name(name) {
            return Err(refused_input("not a plain name"));
        }
        let path = dir.join(name);
        let only_normal = path
            .strip_prefix(dir)
            .ok()
            .map(|rest| rest.components().collect::<Vec<_>>())
            .is_some_and(|parts| {
                parts.len() == 1 && matches!(parts[0], std::path::Component::Normal(_))
            });
        if !only_normal {
            return Err(refused_input("not a plain name"));
        }
        Ok(path)
    }

    fn open_without_following(path: &Path) -> io::Result<File> {
        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
            const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
            options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS);
        }
        options.open(path)
    }

    pub fn stamp_of(meta: &Metadata) -> String {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            format!(
                "{:x}:{}:{}:{}",
                meta.file_attributes(),
                meta.file_size(),
                meta.last_write_time(),
                meta.creation_time()
            )
        }
        #[cfg(not(windows))]
        {
            let modified = meta
                .modified()
                .ok()
                .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |since| since.as_nanos());
            format!("{}:{modified}", meta.len())
        }
    }

    impl Dir {
        pub fn open(path: &Path) -> io::Result<Dir> {
            if std::fs::metadata(path)?.is_dir() {
                Ok(Dir(path.to_path_buf()))
            } else {
                Err(refused_input("not a folder"))
            }
        }

        pub fn sub(&self, name: &str) -> io::Result<Option<Dir>> {
            let path = child(&self.0, name)?;
            let meta = match std::fs::symlink_metadata(&path) {
                Ok(meta) => meta,
                Err(problem) if problem.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(problem) => return Err(problem),
            };
            if is_reparse(&meta) || !meta.is_dir() {
                return Err(refused_input("not a plain folder"));
            }
            let opened = open_without_following(&path)?.metadata()?;
            if is_reparse(&opened) || !opened.is_dir() {
                return Err(refused_input("not a plain folder"));
            }
            Ok(Some(Dir(path)))
        }

        pub fn make_sub(&self, name: &str) -> io::Result<()> {
            match std::fs::create_dir(child(&self.0, name)?) {
                Ok(()) => Ok(()),
                Err(problem) if problem.kind() == io::ErrorKind::AlreadyExists => Ok(()),
                Err(problem) => Err(problem),
            }
        }

        pub fn file(&self, name: &str) -> io::Result<Option<File>> {
            let path = child(&self.0, name)?;
            match std::fs::symlink_metadata(&path) {
                Ok(meta) if is_reparse(&meta) || !meta.is_file() => {
                    return Err(refused_input("not a plain file"));
                }
                Ok(_) => {}
                Err(problem) if problem.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(problem) => return Err(problem),
            }
            let file = match open_without_following(&path) {
                Ok(file) => file,
                Err(problem) if problem.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(problem) => return Err(problem),
            };
            let meta = file.metadata()?;
            if is_reparse(&meta) || !meta.is_file() {
                return Err(refused_input("not a plain file"));
            }
            Ok(Some(file))
        }

        pub fn stamp(&self) -> io::Result<String> {
            open_without_following(&self.0)?
                .metadata()
                .map(|meta| stamp_of(&meta))
        }

        pub fn identity(&self) -> io::Result<PathBuf> {
            open_without_following(&self.0)?;
            Ok(self.0.clone())
        }

        pub fn lock_shared(&self, name: &str) -> io::Result<Option<Held>> {
            let path = child(&self.0, name)?;
            if let Ok(meta) = std::fs::symlink_metadata(&path)
                && (is_reparse(&meta) || !meta.is_file())
            {
                return Err(refused_input("not a plain file"));
            }
            let mut options = std::fs::OpenOptions::new();
            options.read(true).write(true).create(true).truncate(false);
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
                options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
            }
            let file = options.open(&path)?;
            let meta = file.metadata()?;
            if is_reparse(&meta) || !meta.is_file() {
                return Err(refused_input("not a plain file"));
            }
            super::try_shared(file)
        }

        pub fn write_atomic(&self, name: &str, temp: &str, bytes: &[u8]) -> io::Result<()> {
            let target = child(&self.0, name)?;
            let staged = child(&self.0, temp)?;
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&staged)?;
            let wrote = file.write_all(bytes).and_then(|()| file.sync_all());
            drop(file);
            let placed = wrote.and_then(|()| std::fs::rename(&staged, &target));
            if placed.is_err() {
                let _ = std::fs::remove_file(&staged);
            }
            placed
        }
    }
}

#[cfg(unix)]
use fd_tree as tree;
#[cfg(not(unix))]
use path_tree as tree;

use tree::Dir;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FolderState {
    Empty,
    Busy,
    Pending {
        generation: Option<i64>,
    },
    Absent {
        generation: i64,
        path: String,
    },
    Invalid {
        generation: i64,
        path: String,
        error: String,
    },
    Ready {
        generation: i64,
        path: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserScriptsFolder {
    pub state: FolderState,
    pub token: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScriptsOutcome {
    Ok,
    Disabled,
    Removed,
    Error(String),
}

impl ScriptsOutcome {
    fn to_json(&self) -> Value {
        match self {
            Self::Ok => json!({ "ok": true }),
            Self::Disabled => json!({ "disabled": true }),
            Self::Removed => json!({ "removed": true }),
            Self::Error(error) => json!({ "error": error }),
        }
    }

    fn from_json(value: &Value) -> Option<Self> {
        let obj = value.as_object()?;
        if obj.get("ok") == Some(&Value::Bool(true)) {
            return Some(Self::Ok);
        }
        if obj.get("disabled") == Some(&Value::Bool(true)) {
            return Some(Self::Disabled);
        }
        if obj.get("removed") == Some(&Value::Bool(true)) {
            return Some(Self::Removed);
        }
        obj.get("error")
            .and_then(Value::as_str)
            .map(|error| Self::Error(error.to_owned()))
    }

    fn is_error(&self) -> bool {
        matches!(self, Self::Error(_))
    }

    fn wanted(&self) -> Wanted {
        match self {
            Self::Removed => Wanted::Absent,
            Self::Ok | Self::Disabled | Self::Error(_) => Wanted::Present,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wanted {
    Present,
    Absent,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Applied {
    generation: i64,
    wanted: Wanted,
    token: Option<String>,
    engine: Option<EngineProfileId>,
    outcome: ScriptsOutcome,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Target {
    names: Vec<String>,
    engine: EngineProfileId,
}

pub fn scripts_dir(data_dir: &Path) -> PathBuf {
    data_dir.join(SCRIPTS_DIR)
}

fn extension_path_string(data_dir: &Path) -> String {
    let base = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    base.join(SCRIPTS_DIR)
        .join(EXTENSION_DIR)
        .to_string_lossy()
        .into_owned()
}

fn watch_roots(data_dir: &Path) -> Vec<String> {
    let dir = scripts_dir(data_dir);
    [dir.join(GENERATION_FILE), dir.join(EXTENSION_DIR)]
        .into_iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect()
}

pub fn parse_generation(text: &str) -> Option<i64> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    trimmed.parse::<i64>().ok()
}

fn read_limited(file: std::fs::File, limit: u64) -> io::Result<String> {
    if file.metadata()?.len() > limit {
        return Err(io::Error::new(io::ErrorKind::FileTooLarge, "too large"));
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::Error::new(io::ErrorKind::FileTooLarge, "too large"));
    }
    String::from_utf8(bytes).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid utf8"))
}

fn read_text(dir: &Dir, name: &str, limit: u64) -> io::Result<Option<(String, String)>> {
    let Some(file) = dir.file(name)? else {
        return Ok(None);
    };
    let stamp = tree::stamp_of(&file.metadata()?);
    read_limited(file, limit).map(|text| Some((text, stamp)))
}

enum Generation {
    Missing,
    Bad(String),
    Value(i64),
}

fn read_generation(dir: &Dir, shown: &str, token: &mut String) -> Generation {
    match read_text(dir, GENERATION_FILE, GENERATION_LIMIT) {
        Ok(None) => {
            token.push_str("|-");
            Generation::Missing
        }
        Ok(Some((text, stamp))) => {
            token.push('|');
            token.push_str(text.trim());
            token.push('@');
            token.push_str(&stamp);
            if text.trim().is_empty() {
                return Generation::Missing;
            }
            match parse_generation(&text) {
                Some(value) => Generation::Value(value),
                None => Generation::Bad(format!("{shown} isn't a whole number")),
            }
        }
        Err(problem) => {
            token.push_str("|!");
            Generation::Bad(match problem.kind() {
                io::ErrorKind::FileTooLarge => format!("{shown} is too large"),
                io::ErrorKind::InvalidData => format!("{shown} isn't text"),
                _ => format!("{shown} isn't a plain file"),
            })
        }
    }
}

fn check_file(ext: &Dir, relative: &str, at: &str, token: &mut String) -> Result<(), String> {
    let quoted = format!("{at}: \"{relative}\"");
    let parts: Vec<&str> = relative.split('/').collect();
    let malformed = relative.is_empty() || parts.iter().any(|part| !plain_name(part));
    if malformed {
        return Err(format!(
            "{quoted} must be a plain relative path inside the extension"
        ));
    }
    let link = || format!("{quoted} must be a plain file, not a link");
    let missing = || format!("{quoted} is missing");
    let (last, folders) = parts.split_last().ok_or_else(missing)?;
    let mut owned: Option<Dir> = None;
    for part in folders {
        let current = owned.as_ref().unwrap_or(ext);
        owned = match current.sub(part) {
            Ok(Some(next)) => Some(next),
            Ok(None) => return Err(missing()),
            Err(_) => return Err(link()),
        };
    }
    let current = owned.as_ref().unwrap_or(ext);
    match current.file(last) {
        Ok(Some(file)) => {
            let stamp = file.metadata().map_err(|_| missing())?;
            token.push('|');
            token.push_str(relative);
            token.push('=');
            token.push_str(&tree::stamp_of(&stamp));
            Ok(())
        }
        Ok(None) => Err(missing()),
        Err(problem) if problem.kind() == io::ErrorKind::InvalidInput => Err(link()),
        Err(_) => Err(missing()),
    }
}

fn validate_in(ext: &Dir, token: &mut String) -> Result<(), String> {
    let text = match read_text(ext, MANIFEST_FILE, MANIFEST_LIMIT) {
        Ok(Some((text, stamp))) => {
            token.push_str("|manifest=");
            token.push_str(&stamp);
            text
        }
        Ok(None) => return Err("manifest.json is missing or isn't a plain file".into()),
        Err(problem) if problem.kind() == io::ErrorKind::FileTooLarge => {
            return Err("manifest.json is too large".into());
        }
        Err(_) => return Err("manifest.json is missing or isn't a plain file".into()),
    };
    let Value::Object(manifest) = serde_json::from_str::<Value>(&text)
        .map_err(|_| "manifest.json isn't a JSON object".to_owned())?
    else {
        return Err("manifest.json isn't a JSON object".into());
    };
    let mut extras: Vec<&str> = manifest
        .keys()
        .map(String::as_str)
        .filter(|key| !TOP_KEYS.contains(key))
        .collect();
    extras.sort_unstable();
    if let Some(extra) = extras.first() {
        return Err(format!("manifest.json may not contain \"{extra}\""));
    }
    let version_ok = manifest.get("manifest_version").and_then(Value::as_i64) == Some(3);
    if !version_ok {
        return Err("manifest_version must be 3".into());
    }
    if !manifest.get("name").is_some_and(Value::is_string) {
        return Err("name must be a string".into());
    }
    let Some(version) = manifest.get("version").and_then(Value::as_str) else {
        return Err("version must be a string".into());
    };
    if !chromium_version(version) {
        return Err(
            "version must be one to four dot-separated whole numbers, the first without leading zeros".into(),
        );
    }
    if let Some(description) = manifest.get("description")
        && !description.is_string()
    {
        return Err("description must be a string".into());
    }
    let Some(entries) = manifest.get("content_scripts").and_then(Value::as_array) else {
        return Err("content_scripts must be a list".into());
    };
    for (index, item) in entries.iter().enumerate() {
        let at = format!("content_scripts[{index}]");
        let Some(entry) = item.as_object() else {
            return Err(format!("{at} must be an object"));
        };
        let mut entry_extras: Vec<&str> = entry
            .keys()
            .map(String::as_str)
            .filter(|key| !ENTRY_KEYS.contains(key))
            .collect();
        entry_extras.sort_unstable();
        if let Some(extra) = entry_extras.first() {
            return Err(format!("{at} may not contain \"{extra}\""));
        }
        for key in STRING_LIST_KEYS {
            if let Some(value) = entry.get(*key) {
                let ok = value
                    .as_array()
                    .is_some_and(|list| list.iter().all(Value::is_string));
                if !ok {
                    return Err(format!("{at}.{key} must be a list of strings"));
                }
            }
        }
        for key in FLAG_KEYS {
            if let Some(value) = entry.get(*key)
                && !value.is_boolean()
            {
                return Err(format!("{at}.{key} must be true or false"));
            }
        }
        if let Some(run_at) = entry.get("run_at") {
            let ok = run_at
                .as_str()
                .is_some_and(|value| RUN_ATS.contains(&value));
            if !ok {
                return Err(format!(
                    "{at}.run_at must be document_start, document_end or document_idle"
                ));
            }
        }
        if let Some(world) = entry.get("world") {
            let ok = world.as_str().is_some_and(|value| WORLDS.contains(&value));
            if !ok {
                return Err(format!("{at}.world must be ISOLATED or MAIN"));
            }
        }
        for key in ["js", "css"] {
            if let Some(files) = entry.get(key).and_then(Value::as_array) {
                for file in files.iter().filter_map(Value::as_str) {
                    check_file(ext, file, &format!("{at}.{key}"), token)?;
                }
            }
        }
    }
    Ok(())
}

pub fn validate_extension(ext: &Path) -> Result<(), String> {
    let dir = Dir::open(ext).map_err(|_| "Scripts/extension isn't a plain folder".to_owned())?;
    validate_in(&dir, &mut String::new())
}

fn read_snapshot(scripts: &Dir, path: String) -> UserScriptsFolder {
    let mut token = String::new();
    let outer = read_generation(scripts, "Scripts/generation", &mut token);
    let ext = match scripts.sub(EXTENSION_DIR) {
        Ok(Some(ext)) => ext,
        Ok(None) => {
            token.push_str("|ext=-");
            let state = match outer {
                Generation::Value(generation) => FolderState::Absent { generation, path },
                Generation::Missing => FolderState::Empty,
                Generation::Bad(error) => FolderState::Invalid {
                    generation: 0,
                    path,
                    error,
                },
            };
            return UserScriptsFolder { state, token };
        }
        Err(_) => {
            token.push_str("|ext=!");
            return UserScriptsFolder {
                state: FolderState::Invalid {
                    generation: match outer {
                        Generation::Value(generation) => generation,
                        _ => 0,
                    },
                    path,
                    error: "Scripts/extension isn't a plain folder".into(),
                },
                token,
            };
        }
    };
    token.push_str("|ext=");
    token.push_str(&ext.stamp().unwrap_or_else(|_| "?".into()));
    let written = match outer {
        Generation::Value(generation) => Some(generation),
        Generation::Missing => None,
        Generation::Bad(error) => {
            return UserScriptsFolder {
                state: FolderState::Invalid {
                    generation: 0,
                    path,
                    error,
                },
                token,
            };
        }
    };
    let inner = match read_generation(&ext, "Scripts/extension/generation", &mut token) {
        Generation::Value(inner) => inner,
        Generation::Missing => {
            return UserScriptsFolder {
                state: FolderState::Pending {
                    generation: written,
                },
                token,
            };
        }
        Generation::Bad(error) => {
            return UserScriptsFolder {
                state: FolderState::Invalid {
                    generation: written.unwrap_or(0),
                    path,
                    error,
                },
                token,
            };
        }
    };
    if let Some(written) = written
        && inner < written
    {
        return UserScriptsFolder {
            state: FolderState::Pending {
                generation: Some(written),
            },
            token,
        };
    }
    let state = match validate_in(&ext, &mut token) {
        Ok(()) => FolderState::Ready {
            generation: inner,
            path,
        },
        Err(error) => FolderState::Invalid {
            generation: inner,
            path,
            error,
        },
    };
    UserScriptsFolder { state, token }
}

enum Opened {
    Scripts(Dir),
    Refused(UserScriptsFolder),
    Trouble(String),
}

fn open_scripts(data_dir: &Path) -> Opened {
    let root = match Dir::open(data_dir) {
        Ok(root) => root,
        Err(problem) => {
            return Opened::Trouble(format!("Couldn't open the data folder: {problem}"));
        }
    };
    match root.sub(SCRIPTS_DIR) {
        Ok(Some(dir)) => Opened::Scripts(dir),
        Ok(None) => match root
            .make_sub(SCRIPTS_DIR)
            .and_then(|()| root.sub(SCRIPTS_DIR))
        {
            Ok(Some(dir)) => Opened::Scripts(dir),
            Ok(None) => Opened::Trouble("Couldn't create Scripts".into()),
            Err(problem) => Opened::Trouble(format!("Couldn't create Scripts: {problem}")),
        },
        Err(_) => Opened::Refused(UserScriptsFolder {
            state: FolderState::Invalid {
                generation: 0,
                path: extension_path_string(data_dir),
                error: "Scripts isn't a plain folder".into(),
            },
            token: "|scripts=!".into(),
        }),
    }
}

pub fn read_folder(data_dir: &Path) -> UserScriptsFolder {
    let scripts = match open_scripts(data_dir) {
        Opened::Scripts(dir) => dir,
        Opened::Refused(folder) => return folder,
        Opened::Trouble(error) => {
            return UserScriptsFolder {
                state: FolderState::Invalid {
                    generation: 0,
                    path: extension_path_string(data_dir),
                    error,
                },
                token: String::new(),
            };
        }
    };
    let held = match scripts.lock_shared(LOCK_FILE) {
        Ok(Some(held)) => held,
        Ok(None) | Err(_) => {
            return UserScriptsFolder {
                state: FolderState::Busy,
                token: String::new(),
            };
        }
    };
    let folder = read_snapshot(&scripts, extension_path_string(data_dir));
    drop(held);
    folder
}

pub fn read_status(data_dir: &Path) -> Option<String> {
    let root = Dir::open(data_dir).ok()?;
    let scripts = root.sub(SCRIPTS_DIR).ok()??;
    read_text(&scripts, STATUS_FILE, STATUS_LIMIT)
        .ok()
        .flatten()
        .map(|(text, _)| text)
}

fn status_temp_name() -> String {
    format!(
        ".status.json.{}.{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    )
}

fn without_private(path: &str) -> &str {
    path.strip_prefix("/private")
        .filter(|rest| {
            rest.starts_with("/tmp/") || rest.starts_with("/var/") || rest.starts_with("/etc/")
        })
        .unwrap_or(path)
}

fn loaded_from(ext: &Value, path: &str) -> bool {
    ext.get("path")
        .and_then(Value::as_str)
        .is_some_and(|loaded| {
            !loaded.is_empty() && without_private(loaded) == without_private(path)
        })
}

fn display_names(bases: &[String]) -> Vec<String> {
    let reserved: HashSet<&str> = bases.iter().map(String::as_str).collect();
    let mut used: HashSet<String> = HashSet::new();
    let mut names = Vec::with_capacity(bases.len());
    for base in bases {
        if used.insert(base.clone()) {
            names.push(base.clone());
            continue;
        }
        let mut suffix = 2usize;
        loop {
            let candidate = format!("{base} ({suffix})");
            if !reserved.contains(candidate.as_str()) && used.insert(candidate.clone()) {
                names.push(candidate);
                break;
            }
            suffix += 1;
        }
    }
    names
}

fn scripts_targets(coordinator: &AppCoordinator, state: &BrowserState) -> BTreeMap<String, Target> {
    let profiles: Vec<_> = state
        .profile_order
        .iter()
        .filter(|id| !id.is_incognito())
        .filter_map(|id| state.profiles.get(id).map(|profile| (id, profile)))
        .collect();
    let bases: Vec<String> = profiles
        .iter()
        .map(|(id, profile)| {
            if profile.name.trim().is_empty() {
                id.as_str().to_owned()
            } else {
                profile.name.trim().to_owned()
            }
        })
        .collect();
    let mut targets: BTreeMap<String, Target> = BTreeMap::new();
    for ((id, _), name) in profiles.iter().zip(display_names(&bases)) {
        let Some(engine) = coordinator.engine_profile(id) else {
            continue;
        };
        let folder = crate::reconcile::canonical_profile_folder(state, id);
        targets
            .entry(folder)
            .or_insert_with(|| Target {
                names: Vec::new(),
                engine,
            })
            .names
            .push(name);
    }
    targets
}

async fn list_extensions(
    engine: &Arc<dyn BrowserEngine>,
    profile: &str,
) -> Result<Vec<Value>, String> {
    let reply = Services::new(engine.as_ref(), profile)
        .extensions()
        .list()
        .await
        .map_err(|e| e.to_string())?;
    Ok(reply
        .get("extensions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default())
}

#[derive(Clone, Debug)]
struct Finished {
    outcome: ScriptsOutcome,
    transient: bool,
    keep_disabled: bool,
    verify_failed: bool,
    cleared: bool,
}

impl Finished {
    fn settled(outcome: ScriptsOutcome) -> Self {
        let cleared = matches!(outcome, ScriptsOutcome::Disabled | ScriptsOutcome::Removed);
        Self {
            outcome,
            transient: false,
            keep_disabled: false,
            verify_failed: false,
            cleared,
        }
    }

    fn engine_failed(error: impl Into<String>) -> Self {
        Self {
            outcome: ScriptsOutcome::Error(error.into()),
            transient: true,
            keep_disabled: false,
            verify_failed: false,
            cleared: false,
        }
    }

    fn keeping_disabled(mut self, keep: bool) -> Self {
        self.keep_disabled = keep;
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Live {
    Enabled,
    Disabled,
    Blocked,
    Absent,
}

fn live_state(list: &[Value], path: &str) -> Live {
    match list.iter().find(|ext| loaded_from(ext, path)) {
        None => Live::Absent,
        Some(ext) if ext.get("blockedByPolicy") == Some(&Value::Bool(true)) => Live::Blocked,
        Some(ext) if ext.get("enabled") == Some(&Value::Bool(true)) => Live::Enabled,
        Some(_) => Live::Disabled,
    }
}

async fn load_in_profile(
    engine: &Arc<dyn BrowserEngine>,
    profile: &str,
    path: &str,
    halted: &dyn Fn() -> bool,
    disabled_intent: bool,
) -> Option<Finished> {
    let list = match list_extensions(engine, profile).await {
        Ok(list) => list,
        Err(error) => {
            return Some(Finished::engine_failed(error).keeping_disabled(disabled_intent));
        }
    };
    if halted() {
        return None;
    }
    let kept_disabled = disabled_intent || live_state(&list, path) == Live::Disabled;
    let installed = match Services::new(engine.as_ref(), profile)
        .extensions()
        .install(path)
        .await
    {
        Ok(reply) => reply,
        Err(error) => {
            return Some(
                Finished::settled(ScriptsOutcome::Error(error.to_string()))
                    .keeping_disabled(kept_disabled),
            );
        }
    };
    let Some(id) = installed.get("id").and_then(Value::as_str) else {
        return Some(
            Finished::settled(ScriptsOutcome::Error("The extension didn't load.".into()))
                .keeping_disabled(kept_disabled),
        );
    };
    if kept_disabled {
        return Some(keep_disabled(engine, profile, id).await);
    }
    if halted() {
        return None;
    }
    let after = match list_extensions(engine, profile).await {
        Ok(list) => list,
        Err(error) => return Some(Finished::engine_failed(error)),
    };
    let Some(loaded) = after
        .iter()
        .find(|ext| ext.get("id").and_then(Value::as_str) == Some(id))
    else {
        return Some(Finished::settled(ScriptsOutcome::Error(
            "The extension didn't load.".into(),
        )));
    };
    if loaded.get("blockedByPolicy") == Some(&Value::Bool(true)) {
        let message = loaded
            .get("errors")
            .and_then(Value::as_array)
            .and_then(|errors| errors.first())
            .and_then(Value::as_str)
            .unwrap_or(BLOCKED_MESSAGE);
        return Some(Finished::settled(ScriptsOutcome::Error(message.to_owned())));
    }
    if loaded.get("enabled") == Some(&Value::Bool(true)) {
        return Some(Finished::settled(ScriptsOutcome::Ok));
    }
    let state = loaded
        .get("state")
        .and_then(Value::as_str)
        .unwrap_or("UNKNOWN");
    Some(Finished::settled(if state == "DISABLED" {
        ScriptsOutcome::Disabled
    } else {
        ScriptsOutcome::Error(format!("The extension is {}.", state.to_lowercase()))
    }))
}

async fn keep_disabled(engine: &Arc<dyn BrowserEngine>, profile: &str, id: &str) -> Finished {
    if let Err(error) = Services::new(engine.as_ref(), profile)
        .extensions()
        .set_enabled(id, false)
        .await
    {
        return Finished::engine_failed(format!(
            "The new copy loaded but couldn't be kept disabled: {error}"
        ))
        .keeping_disabled(true);
    }
    let after = match list_extensions(engine, profile).await {
        Ok(list) => list,
        Err(error) => return Finished::engine_failed(error).keeping_disabled(true),
    };
    match after
        .iter()
        .find(|ext| ext.get("id").and_then(Value::as_str) == Some(id))
    {
        Some(loaded) if loaded.get("blockedByPolicy") == Some(&Value::Bool(true)) => {
            Finished::settled(ScriptsOutcome::Error(BLOCKED_MESSAGE.to_owned()))
        }
        Some(loaded) if loaded.get("enabled") != Some(&Value::Bool(true)) => {
            Finished::settled(ScriptsOutcome::Disabled)
        }
        Some(_) => Finished::engine_failed("The new copy couldn't be kept disabled.")
            .keeping_disabled(true),
        None => Finished::engine_failed("The new copy didn't show up after it was disabled.")
            .keeping_disabled(true),
    }
}

async fn unload_in_profile(
    engine: &Arc<dyn BrowserEngine>,
    profile: &str,
    path: &str,
    halted: &dyn Fn() -> bool,
) -> Option<Finished> {
    let list = match list_extensions(engine, profile).await {
        Ok(list) => list,
        Err(error) => return Some(Finished::engine_failed(error)),
    };
    for ext in list.iter().filter(|ext| loaded_from(ext, path)) {
        if halted() {
            return None;
        }
        if let Some(id) = ext.get("id").and_then(Value::as_str)
            && let Err(error) = Services::new(engine.as_ref(), profile)
                .extensions()
                .uninstall(id)
                .await
        {
            return Some(Finished::engine_failed(error.to_string()));
        }
    }
    Some(Finished::settled(ScriptsOutcome::Removed))
}

fn verified(list: &[Value], path: &str, verify: &Verify, work: &Work) -> Option<ScriptsOutcome> {
    let live = live_state(list, path);
    match (verify, work, live) {
        (Verify::Saved(ScriptsOutcome::Ok), _, Live::Enabled) => Some(ScriptsOutcome::Ok),
        (Verify::Saved(ScriptsOutcome::Disabled), _, Live::Disabled) => {
            Some(ScriptsOutcome::Disabled)
        }
        (Verify::Saved(ScriptsOutcome::Removed), _, Live::Absent) => Some(ScriptsOutcome::Removed),
        (Verify::Live, Work::Load(_), Live::Enabled) => Some(ScriptsOutcome::Ok),
        (Verify::Live, Work::Load(_), Live::Disabled) => Some(ScriptsOutcome::Disabled),
        (Verify::Live, Work::Unload(_), Live::Absent) => Some(ScriptsOutcome::Removed),
        _ => None,
    }
}

fn with_unload_error(unloaded: Finished, refused: &str) -> Finished {
    let outcome = match unloaded.outcome {
        ScriptsOutcome::Error(error) => ScriptsOutcome::Error(format!(
            "{refused} (and the loaded copy couldn't be removed: {error})"
        )),
        _ => ScriptsOutcome::Error(refused.to_owned()),
    };
    Finished {
        outcome,
        transient: unloaded.transient,
        keep_disabled: false,
        verify_failed: false,
        cleared: unloaded.cleared,
    }
}

fn format_status(generation: i64, profiles: &BTreeMap<String, ScriptsOutcome>) -> String {
    let mut map = Map::new();
    for (name, outcome) in profiles {
        map.insert(name.clone(), outcome.to_json());
    }
    serde_json::to_string_pretty(&json!({
        "version": STATUS_VERSION,
        "generation": generation,
        "profiles": map,
    }))
    .unwrap_or_default()
}

#[derive(Clone, Debug)]
enum Work {
    Load(String),
    Unload(String),
    Refuse { path: String, error: String },
}

#[derive(Clone, Debug)]
enum Verify {
    Saved(ScriptsOutcome),
    Live,
}

#[derive(Clone, Debug)]
struct Job {
    folder: String,
    work: Work,
    verify: Option<Verify>,
    disabled_intent: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RetryKind {
    Busy,
    Pending,
    Trouble,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Status,
    Engine,
}

impl RetryKind {
    fn limit(self) -> u32 {
        match self {
            Self::Busy => BUSY_RETRIES,
            Self::Pending => PENDING_RETRIES,
            Self::Trouble => TROUBLE_RETRIES,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Retry {
    kind: RetryKind,
    attempts: u32,
    at: Option<Instant>,
}

#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub first_retry: Duration,
    pub max_retry: Duration,
    pub watch_folder: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            first_retry: FIRST_RETRY,
            max_retry: MAX_RETRY,
            watch_folder: true,
        }
    }
}

type EngineReply = Option<Vec<(String, Finished)>>;

#[derive(Default)]
struct Inner {
    stopped: bool,
    watching: bool,
    watch_active: bool,
    rearm: bool,
    dirty: bool,
    retry: Option<Retry>,
    seeded: bool,
    last_status: Option<String>,
    last_targets: BTreeMap<String, Target>,
    applied: HashMap<String, Applied>,
    request: u64,
    reply: Option<(u64, EngineReply)>,
    passes: u64,
    lock_tries: u64,
    stream_live: bool,
    passes_before_stream: u64,
    in_pass: bool,
    watch_attempts: u32,
    watch_retry_at: Option<Instant>,
    watch_starts: u64,
    keep_disabled: HashSet<String>,
    refresh_live: bool,
    status_failures: u32,
    failed_status: Option<String>,
    engine_attempts: u32,
}

#[cfg(test)]
type Hook = Box<dyn FnMut() + Send>;

struct Shared {
    data_dir: PathBuf,
    options: Options,
    inner: Mutex<Inner>,
    changed: Condvar,
    #[cfg(test)]
    refuse_streams: std::sync::atomic::AtomicU32,
    #[cfg(test)]
    before_snapshot: Mutex<Option<Hook>>,
    #[cfg(test)]
    before_publish: Mutex<Option<Hook>>,
    #[cfg(test)]
    after_publish_lock: Mutex<Option<Hook>>,
    #[cfg(test)]
    after_publish: Mutex<Option<Hook>>,
}

struct ReplySlot {
    shared: Weak<Shared>,
    id: u64,
    sent: bool,
}

impl ReplySlot {
    fn send(mut self, reply: EngineReply) {
        self.sent = true;
        if let Some(shared) = self.shared.upgrade() {
            shared.inner.lock().reply = Some((self.id, reply));
            shared.changed.notify_all();
        }
    }
}

impl Drop for ReplySlot {
    fn drop(&mut self) {
        if self.sent {
            return;
        }
        if let Some(shared) = self.shared.upgrade() {
            shared.inner.lock().reply = Some((self.id, None));
            shared.changed.notify_all();
        }
    }
}

enum Step {
    Exit,
    Watch(bool),
    Rearm,
    Pass,
}

enum Published {
    Done,
    Stale,
    Busy,
    Failed,
}

impl Shared {
    fn halted(&self) -> bool {
        let inner = self.inner.lock();
        inner.stopped || !inner.watching
    }

    fn notice(&self) {
        {
            let mut inner = self.inner.lock();
            if inner.stopped || !inner.watching {
                return;
            }
            inner.dirty = true;
            inner.retry = None;
            inner.engine_attempts = 0;
        }
        self.changed.notify_all();
    }

    fn next_step(&self) -> Step {
        let mut inner = self.inner.lock();
        loop {
            if inner.stopped {
                return Step::Exit;
            }
            if !inner.watching && inner.watch_active {
                return Step::Watch(false);
            }
            let watch_due = match inner.watch_retry_at {
                Some(at) if Instant::now() < at => Some(at),
                _ => None,
            };
            if inner.watching && !inner.watch_active && watch_due.is_none() {
                return Step::Watch(true);
            }
            if inner.watching && inner.rearm {
                inner.rearm = false;
                return Step::Rearm;
            }
            let armed = inner.watch_active;
            if inner.watching && armed && inner.dirty {
                inner.dirty = false;
                inner.in_pass = true;
                return Step::Pass;
            }
            let due = inner
                .retry
                .as_ref()
                .and_then(|retry| retry.at)
                .filter(|_| inner.watching && armed);
            if let Some(at) = due
                && Instant::now() >= at
            {
                if let Some(retry) = inner.retry.as_mut() {
                    retry.at = None;
                }
                inner.in_pass = true;
                return Step::Pass;
            }
            match [due, watch_due].into_iter().flatten().min() {
                Some(at) => {
                    let _ = self.changed.wait_until(&mut inner, at);
                }
                None => self.changed.wait(&mut inner),
            }
        }
    }

    fn arm_retry(&self, kind: RetryKind) -> bool {
        let armed = {
            let mut inner = self.inner.lock();
            if inner.stopped || !inner.watching {
                return false;
            }
            let attempts = inner.retry.map_or(1, |retry| retry.attempts + 1);
            if attempts > kind.limit() {
                let previous = inner.retry.map(|retry| retry.kind);
                log::warn!(
                    "[scripts] stopped retrying after {attempts} tries ({kind:?}, before that {previous:?}) until the folder changes"
                );
                inner.retry = Some(Retry {
                    kind,
                    attempts,
                    at: None,
                });
                false
            } else {
                let shift = attempts.saturating_sub(1).min(16);
                let wait = self
                    .options
                    .first_retry
                    .saturating_mul(1u32 << shift)
                    .min(self.options.max_retry);
                inner.retry = Some(Retry {
                    kind,
                    attempts,
                    at: Some(Instant::now() + wait),
                });
                true
            }
        };
        self.changed.notify_all();
        armed
    }

    fn clear_retry(&self) {
        self.inner.lock().retry = None;
    }

    fn side_retry(&self, side: Side) {
        {
            let mut inner = self.inner.lock();
            if inner.stopped || !inner.watching {
                return;
            }
            let (used, limit) = match side {
                Side::Status => (&mut inner.status_failures, STATUS_WRITE_RETRIES),
                Side::Engine => (&mut inner.engine_attempts, ENGINE_RETRIES),
            };
            if *used >= limit {
                log::warn!(
                    "[scripts] stopped retrying {side:?} after {used} tries until the folder changes"
                );
                return;
            }
            *used += 1;
            let shift = used.saturating_sub(1).min(16);
            let wait = self
                .options
                .first_retry
                .saturating_mul(1u32 << shift)
                .min(self.options.max_retry);
            let at = Some(Instant::now() + wait);
            match inner.retry.as_mut() {
                Some(retry) => retry.at = at,
                None => {
                    inner.retry = Some(Retry {
                        kind: RetryKind::Trouble,
                        attempts: 0,
                        at,
                    });
                }
            }
        }
        self.changed.notify_all();
    }

    fn seed_if_needed(&self, scripts: &Dir, targets: &BTreeMap<String, Target>) {
        if std::mem::replace(&mut self.inner.lock().seeded, true) {
            return;
        }
        let raw = read_text(scripts, STATUS_FILE, STATUS_LIMIT)
            .ok()
            .flatten()
            .map(|(text, _)| text);
        let parsed = raw
            .as_deref()
            .and_then(|text| serde_json::from_str::<Value>(text).ok());
        let mut inner = self.inner.lock();
        inner.last_status = raw;
        let Some(doc) = parsed.as_ref().and_then(Value::as_object) else {
            return;
        };
        if doc.get("version").and_then(Value::as_i64) != Some(STATUS_VERSION) {
            return;
        }
        let Some(generation) = doc.get("generation").and_then(Value::as_i64) else {
            return;
        };
        let Some(profiles) = doc.get("profiles").and_then(Value::as_object) else {
            return;
        };
        for (folder, target) in targets {
            let outcomes: Vec<Option<ScriptsOutcome>> = target
                .names
                .iter()
                .map(|name| profiles.get(name).and_then(ScriptsOutcome::from_json))
                .collect();
            let Some(first) = outcomes.first().and_then(Option::as_ref) else {
                continue;
            };
            if first.is_error() || outcomes.iter().any(|item| item.as_ref() != Some(first)) {
                continue;
            }
            inner.applied.insert(
                folder.clone(),
                Applied {
                    generation,
                    wanted: first.wanted(),
                    token: None,
                    engine: None,
                    outcome: first.clone(),
                },
            );
        }
    }

    fn run_engine(
        self: &Arc<Self>,
        coordinator: &Weak<AppCoordinator>,
        jobs: Vec<Job>,
    ) -> EngineReply {
        let id = {
            let mut inner = self.inner.lock();
            inner.request += 1;
            inner.request
        };
        let slot = ReplySlot {
            shared: Arc::downgrade(self),
            id,
            sent: false,
        };
        {
            let coordinator = coordinator.upgrade()?;
            let shared = Arc::downgrade(self);
            coordinator.post(move |coordinator| {
                let weak = coordinator.weak();
                let engine = coordinator.engine();
                coordinator.spawn(async move {
                    let reply = match engine {
                        Some(engine) => run_jobs(&engine, &weak, &shared, jobs).await,
                        None => None,
                    };
                    slot.send(reply);
                });
            });
        }
        let mut inner = self.inner.lock();
        loop {
            if inner.stopped {
                return None;
            }
            if inner.reply.as_ref().is_some_and(|(got, _)| *got == id) {
                return inner.reply.take().and_then(|(_, reply)| reply);
            }
            self.changed.wait(&mut inner);
        }
    }

    fn publish(&self, used: &Dir, path: &str, token: &str, encoded: &str) -> Published {
        #[cfg(test)]
        if let Some(hook) = self.before_publish.lock().as_mut() {
            hook();
        }
        let scripts = match open_scripts(&self.data_dir) {
            Opened::Scripts(current) => current,
            Opened::Refused(_) | Opened::Trouble(_) => return Published::Stale,
        };
        if !matches!((scripts.identity(), used.identity()), (Ok(now), Ok(then)) if now == then) {
            return Published::Stale;
        }
        let scripts = &scripts;
        self.inner.lock().lock_tries += 1;
        let held = match scripts.lock_shared(LOCK_FILE) {
            Ok(Some(held)) => held,
            Ok(None) => return Published::Busy,
            Err(problem) => {
                log::warn!("[scripts] couldn't lock Scripts to write status.json: {problem}");
                return Published::Failed;
            }
        };
        #[cfg(test)]
        if let Some(hook) = self.after_publish_lock.lock().as_mut() {
            hook();
        }
        if !self.still_in_place(scripts) {
            return Published::Stale;
        }
        if read_snapshot(scripts, path.to_owned()).token != token {
            return Published::Stale;
        }
        if self.halted() {
            return Published::Failed;
        }
        let written = read_text(scripts, STATUS_FILE, STATUS_LIMIT)
            .ok()
            .flatten()
            .map(|(text, _)| text);
        if written.as_deref() == Some(encoded) {
            self.inner.lock().last_status = Some(encoded.to_owned());
            return Published::Done;
        }
        if encoded.len() as u64 > STATUS_LIMIT {
            log::warn!("[scripts] status.json would be too large");
            return Published::Failed;
        }
        if let Err(problem) =
            scripts.write_atomic(STATUS_FILE, &status_temp_name(), encoded.as_bytes())
        {
            log::warn!("[scripts] couldn't write status.json: {problem}");
            return Published::Failed;
        }
        drop(held);
        self.inner.lock().last_status = Some(encoded.to_owned());
        #[cfg(test)]
        if let Some(hook) = self.after_publish.lock().as_mut() {
            hook();
        }
        Published::Done
    }

    fn still_in_place(&self, scripts: &Dir) -> bool {
        let Opened::Scripts(at_path) = open_scripts(&self.data_dir) else {
            return false;
        };
        matches!(
            (at_path.identity(), scripts.identity()),
            (Ok(now), Ok(locked)) if now == locked
        )
    }

    fn settle_publish(&self, published: Published, transient: bool, encoded: &str) {
        match published {
            Published::Done => {
                {
                    let mut inner = self.inner.lock();
                    inner.status_failures = 0;
                    inner.failed_status = None;
                    if !transient {
                        inner.engine_attempts = 0;
                    }
                }
                if transient {
                    self.side_retry(Side::Engine);
                } else {
                    self.clear_retry();
                }
            }
            Published::Failed => {
                {
                    let mut inner = self.inner.lock();
                    if inner.failed_status.as_deref() != Some(encoded) {
                        inner.status_failures = 0;
                        inner.failed_status = Some(encoded.to_owned());
                    }
                }
                self.side_retry(Side::Status);
            }
            Published::Stale => {
                self.inner.lock().dirty = true;
                self.changed.notify_all();
            }
            Published::Busy => {
                self.arm_retry(RetryKind::Busy);
            }
        }
    }

    fn pass(self: &Arc<Self>, coordinator_weak: &Weak<AppCoordinator>) {
        {
            let mut inner = self.inner.lock();
            inner.passes += 1;
            if self.options.watch_folder && !inner.stream_live {
                inner.passes_before_stream += 1;
            }
        }
        let (targets, path) = {
            let Some(coordinator) = coordinator_weak.upgrade() else {
                return;
            };
            if !coordinator.program_control_on() {
                return;
            }
            let targets = scripts_targets(&coordinator, &coordinator.store().snapshot());
            (targets, extension_path_string(&self.data_dir))
        };
        if self.halted() {
            return;
        }
        let (scripts, folder) = match open_scripts(&self.data_dir) {
            Opened::Scripts(scripts) => {
                self.seed_if_needed(&scripts, &targets);
                #[cfg(test)]
                if let Some(hook) = self.before_snapshot.lock().as_mut() {
                    hook();
                }
                self.inner.lock().lock_tries += 1;
                let held = match scripts.lock_shared(LOCK_FILE) {
                    Ok(Some(held)) => held,
                    Ok(None) => {
                        self.arm_retry(RetryKind::Busy);
                        return;
                    }
                    Err(problem) => {
                        log::warn!("[scripts] couldn't open Scripts/.lock: {problem}");
                        self.arm_retry(RetryKind::Trouble);
                        return;
                    }
                };
                let folder = read_snapshot(&scripts, path.clone());
                drop(held);
                (Some(scripts), folder)
            }
            Opened::Refused(folder) => (None, folder),
            Opened::Trouble(error) => {
                log::warn!("[scripts] {error}");
                self.arm_retry(RetryKind::Trouble);
                return;
            }
        };
        let (generation, refused, load, unload) = match &folder.state {
            FolderState::Empty | FolderState::Busy => {
                self.clear_retry();
                return;
            }
            FolderState::Pending { generation } => {
                if self.arm_retry(RetryKind::Pending) {
                    return;
                }
                let Some(scripts) = scripts else {
                    return;
                };
                let statuses: BTreeMap<String, ScriptsOutcome> = targets
                    .values()
                    .flat_map(|target| target.names.iter().cloned())
                    .map(|name| (name, ScriptsOutcome::Error(UNFINISHED_MESSAGE.into())))
                    .collect();
                let encoded = format_status(generation.unwrap_or(0), &statuses);
                let published = self.publish(&scripts, &path, &folder.token, &encoded);
                self.settle_publish(published, false, &encoded);
                return;
            }
            FolderState::Absent { generation, path } => {
                (*generation, None, None, Some(path.clone()))
            }
            FolderState::Invalid {
                generation,
                path,
                error,
            } => (*generation, Some(error.clone()), None, Some(path.clone())),
            FolderState::Ready { generation, path } => {
                (*generation, None, Some(path.clone()), None)
            }
        };
        let wanted = if load.is_some() {
            Wanted::Present
        } else {
            Wanted::Absent
        };
        let mut outcomes: BTreeMap<String, ScriptsOutcome> = BTreeMap::new();
        let mut jobs = Vec::new();
        {
            let mut inner = self.inner.lock();
            let refresh_live = std::mem::take(&mut inner.refresh_live);
            for (folder_key, target) in &targets {
                let mut verify = None;
                let owed = inner.keep_disabled.contains(folder_key);
                if refused.is_none()
                    && !owed
                    && let Some(done) = inner.applied.get(folder_key)
                    && done.generation == generation
                    && done.wanted == wanted
                {
                    if done.token.as_deref() == Some(folder.token.as_str())
                        && done.engine == Some(target.engine)
                    {
                        if !refresh_live {
                            outcomes.insert(folder_key.clone(), done.outcome.clone());
                            continue;
                        }
                        verify = Some(Verify::Live);
                    } else if done.token.is_none() {
                        verify = Some(Verify::Saved(done.outcome.clone()));
                    }
                }
                let work = match (&refused, &load, &unload) {
                    (Some(error), _, Some(path)) => Work::Refuse {
                        path: path.clone(),
                        error: error.clone(),
                    },
                    (None, Some(path), _) => Work::Load(path.clone()),
                    (_, _, Some(path)) => Work::Unload(path.clone()),
                    _ => continue,
                };
                jobs.push(Job {
                    folder: folder_key.clone(),
                    work,
                    verify,
                    disabled_intent: inner.keep_disabled.contains(folder_key),
                });
            }
        }
        let mut transient = false;
        if !jobs.is_empty() {
            let Some(results) = self.run_engine(coordinator_weak, jobs) else {
                return;
            };
            let mut inner = self.inner.lock();
            for (folder_key, finished) in results {
                let engine = targets.get(&folder_key).map(|target| target.engine);
                transient |= finished.transient;
                if finished.keep_disabled {
                    inner.keep_disabled.insert(folder_key.clone());
                } else if finished.cleared {
                    inner.keep_disabled.remove(&folder_key);
                }
                let outcome = finished.outcome;
                if finished.verify_failed {
                    inner.refresh_live = true;
                } else if outcome.is_error() {
                    inner.applied.remove(&folder_key);
                } else {
                    inner.applied.insert(
                        folder_key.clone(),
                        Applied {
                            generation,
                            wanted,
                            token: Some(folder.token.clone()),
                            engine,
                            outcome: outcome.clone(),
                        },
                    );
                }
                outcomes.insert(folder_key, outcome);
            }
        }
        if self.halted() {
            return;
        }
        let Some(scripts) = scripts else {
            self.clear_retry();
            return;
        };
        let mut statuses: BTreeMap<String, ScriptsOutcome> = BTreeMap::new();
        for (folder_key, target) in &targets {
            if let Some(outcome) = outcomes.get(folder_key) {
                for name in &target.names {
                    statuses.insert(name.clone(), outcome.clone());
                }
            }
        }
        let encoded = format_status(generation, &statuses);
        let published = self.publish(&scripts, &path, &folder.token, &encoded);
        self.settle_publish(published, transient, &encoded);
    }
}

async fn run_jobs(
    engine: &Arc<dyn BrowserEngine>,
    coordinator: &Weak<AppCoordinator>,
    shared: &Weak<Shared>,
    jobs: Vec<Job>,
) -> EngineReply {
    let halted = || {
        shared.upgrade().is_none_or(|shared| shared.halted())
            || !coordinator
                .upgrade()
                .is_some_and(|coordinator| coordinator.program_control_on())
    };
    let mut results = Vec::with_capacity(jobs.len());
    for job in jobs {
        if halted() {
            return None;
        }
        let path = match &job.work {
            Work::Load(path) | Work::Unload(path) | Work::Refuse { path, .. } => path.clone(),
        };
        if let Some(verify) = job.verify.as_ref() {
            match list_extensions(engine, &job.folder).await {
                Ok(list) => {
                    if let Some(outcome) = verified(&list, &path, verify, &job.work) {
                        results.push((job.folder, Finished::settled(outcome)));
                        continue;
                    }
                }
                Err(error) => {
                    let mut failed =
                        Finished::engine_failed(error).keeping_disabled(job.disabled_intent);
                    failed.verify_failed = true;
                    results.push((job.folder, failed));
                    continue;
                }
            }
        }
        if halted() {
            return None;
        }
        let finished = match &job.work {
            Work::Load(path) => {
                load_in_profile(engine, &job.folder, path, &halted, job.disabled_intent).await?
            }
            Work::Unload(path) => unload_in_profile(engine, &job.folder, path, &halted).await?,
            Work::Refuse { path, error } => with_unload_error(
                unload_in_profile(engine, &job.folder, path, &halted).await?,
                error,
            ),
        };
        if finished.keep_disabled
            && let Some(shared) = shared.upgrade()
        {
            shared.inner.lock().keep_disabled.insert(job.folder.clone());
        }
        results.push((job.folder, finished));
    }
    Some(results)
}

fn start_stream(shared: &Shared, watcher: &FolderWatcher) -> bool {
    shared.inner.lock().watch_starts += 1;
    let _ = open_scripts(&shared.data_dir);
    watcher.watch(watch_roots(&shared.data_dir));
    watcher.flush();
    #[cfg(test)]
    if shared
        .refuse_streams
        .try_update(
            std::sync::atomic::Ordering::AcqRel,
            std::sync::atomic::Ordering::Acquire,
            |left| left.checked_sub(1),
        )
        .is_ok()
    {
        watcher.stop();
        log::warn!("[scripts] the Scripts folder watcher didn't start");
        return false;
    }
    let live = watcher.watching();
    if !live {
        log::warn!("[scripts] the Scripts folder watcher didn't start");
    }
    live
}

fn worker(shared: Arc<Shared>, watcher: Arc<FolderWatcher>, coordinator: Weak<AppCoordinator>) {
    loop {
        match shared.next_step() {
            Step::Exit => {
                watcher.stop();
                return;
            }
            Step::Watch(on) => {
                let live = if !shared.options.watch_folder {
                    false
                } else if on {
                    start_stream(&shared, &watcher)
                } else {
                    watcher.stop();
                    false
                };
                let mut inner = shared.inner.lock();
                inner.stream_live = live;
                if !on {
                    inner.watch_active = false;
                    inner.watch_attempts = 0;
                    inner.watch_retry_at = None;
                } else if live || !shared.options.watch_folder {
                    inner.watch_active = true;
                    inner.watch_attempts = 0;
                    inner.watch_retry_at = None;
                    inner.dirty = true;
                } else {
                    inner.watch_attempts += 1;
                    if inner.watch_attempts >= WATCH_ATTEMPTS {
                        log::warn!(
                            "[scripts] reconciling without a folder watcher until the next wake"
                        );
                        inner.watch_active = true;
                        inner.watch_retry_at = None;
                        inner.dirty = true;
                    } else {
                        let shift = inner.watch_attempts.saturating_sub(1).min(16);
                        let wait = shared
                            .options
                            .first_retry
                            .saturating_mul(1u32 << shift)
                            .min(shared.options.max_retry);
                        inner.watch_retry_at = Some(Instant::now() + wait);
                    }
                }
            }
            Step::Rearm if shared.options.watch_folder => {
                watcher.rearm();
                let live = start_stream(&shared, &watcher);
                let mut inner = shared.inner.lock();
                inner.stream_live = live;
                if !live {
                    inner.watch_active = false;
                }
                inner.dirty = true;
            }
            Step::Rearm => {}
            Step::Pass => {
                shared.pass(&coordinator);
                shared.inner.lock().in_pass = false;
            }
        }
    }
}

pub struct UserScripts {
    shared: Arc<Shared>,
    #[cfg(test)]
    watcher: Weak<FolderWatcher>,
    coordinator: Weak<AppCoordinator>,
}

impl UserScripts {
    pub fn start(coordinator: &Arc<AppCoordinator>, data_dir: PathBuf) -> Arc<Self> {
        Self::start_with_options(coordinator, data_dir, Options::default())
    }

    pub fn start_with_options(
        coordinator: &Arc<AppCoordinator>,
        data_dir: PathBuf,
        options: Options,
    ) -> Arc<Self> {
        let shared = Arc::new(Shared {
            data_dir,
            options,
            inner: Mutex::new(Inner::default()),
            changed: Condvar::new(),
            #[cfg(test)]
            refuse_streams: std::sync::atomic::AtomicU32::new(0),
            #[cfg(test)]
            before_snapshot: Mutex::new(None),
            #[cfg(test)]
            before_publish: Mutex::new(None),
            #[cfg(test)]
            after_publish_lock: Mutex::new(None),
            #[cfg(test)]
            after_publish: Mutex::new(None),
        });
        let noticed = Arc::downgrade(&shared);
        let watcher = Arc::new(FolderWatcher::new(Box::new(move |_| {
            if let Some(shared) = noticed.upgrade() {
                shared.notice();
            }
        })));
        let controller = Arc::new(Self {
            shared: Arc::clone(&shared),
            #[cfg(test)]
            watcher: Arc::downgrade(&watcher),
            coordinator: Arc::downgrade(coordinator),
        });
        let weak = Arc::downgrade(coordinator);
        let started = crate::counted::thread_under(
            "ardia-user-scripts",
            crate::counted::token(),
            move || worker(shared, watcher, weak),
        );
        if let Err(problem) = started {
            log::warn!("[scripts] the Scripts watcher couldn't start: {problem}");
        }
        controller.sync();
        controller
    }

    pub fn stop(&self) {
        {
            let mut inner = self.shared.inner.lock();
            inner.stopped = true;
            inner.watching = false;
            inner.retry = None;
        }
        self.shared.changed.notify_all();
    }

    pub fn sync(&self) {
        let Some(coordinator) = self.coordinator.upgrade() else {
            return;
        };
        let on = coordinator.program_control_on();
        let targets = if on {
            scripts_targets(&coordinator, &coordinator.store().snapshot())
        } else {
            BTreeMap::new()
        };
        drop(coordinator);
        {
            let mut inner = self.shared.inner.lock();
            if inner.stopped {
                return;
            }
            if inner.watching == on && inner.last_targets == targets {
                return;
            }
            let turning_on = on && !inner.watching;
            inner.watching = on;
            inner.last_targets = targets;
            if turning_on {
                inner.refresh_live = true;
            }
            if on {
                inner.dirty = true;
            } else {
                inner.retry = None;
            }
        }
        self.shared.changed.notify_all();
    }

    pub fn wake(&self) {
        {
            let mut inner = self.shared.inner.lock();
            if inner.stopped || !inner.watching {
                return;
            }
            inner.dirty = true;
            inner.refresh_live = true;
            inner.watch_attempts = 0;
            inner.watch_retry_at = None;
            if self.shared.options.watch_folder && !inner.stream_live {
                inner.watch_active = false;
            } else {
                inner.rearm = true;
            }
        }
        self.shared.changed.notify_all();
    }

    pub fn notice(&self) {
        self.shared.notice();
    }
}

impl Drop for UserScripts {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ardia_engine::{BrowserEngine, EngineProfileId, MockBrowserEngine};
    use ardia_state::BrowserState;
    use ardia_state::persistence::session::{LoadOptions, SessionData};
    use std::sync::atomic::{AtomicUsize, Ordering};

    const FAST: Options = Options {
        first_retry: Duration::from_millis(10),
        max_retry: Duration::from_millis(20),
        watch_folder: false,
    };

    fn write_generation(data_dir: &Path, generation: i64, script_body: &str) {
        let dir = scripts_dir(data_dir);
        let ext = dir.join(EXTENSION_DIR);
        std::fs::create_dir_all(&ext).unwrap();
        let writer = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join(LOCK_FILE))
            .unwrap();
        writer.lock().unwrap();
        std::fs::write(ext.join("script.js"), script_body).unwrap();
        let manifest = json!({
            "manifest_version": 3,
            "name": "Ardia Scripts",
            "version": format!("0.0.{generation}"),
            "content_scripts": [
                {
                    "matches": ["https://example.com/*"],
                    "js": ["script.js"],
                    "run_at": "document_idle",
                    "world": "ISOLATED"
                }
            ]
        });
        std::fs::write(ext.join(MANIFEST_FILE), manifest.to_string()).unwrap();
        std::fs::write(ext.join(GENERATION_FILE), format!("{generation}\n")).unwrap();
        std::fs::write(dir.join(GENERATION_FILE), format!("{generation}\n")).unwrap();
        writer.unlock().unwrap();
    }

    struct Rig {
        app: Arc<AppCoordinator>,
        engine: Arc<MockBrowserEngine>,
        installs: Arc<AtomicUsize>,
        uninstalls: Arc<AtomicUsize>,
        loaded: Arc<Mutex<Option<String>>>,
    }

    fn rig(data_dir: &Path, control: bool) -> Rig {
        let mut session = SessionData::fresh(LoadOptions::default());
        session.settings.cli_control = control;
        let store = Arc::new(ardia_state::BrowserStore::in_memory(
            BrowserState::from_session(session, 1_795_000_000_000),
            ardia_state::ids::IdGen::with_launch("user-scripts-test"),
        ));
        let engine = Arc::new(MockBrowserEngine::started());
        let loaded: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let installs = Arc::new(AtomicUsize::new(0));
        let uninstalls = Arc::new(AtomicUsize::new(0));
        {
            let loaded = Arc::clone(&loaded);
            engine.set_service_handler("ac_extensions_list", move |_, _| {
                let list = match loaded.lock().clone() {
                    Some(path) => json!([{
                        "id": "scripts-ext-id",
                        "name": "Ardia Scripts",
                        "path": path,
                        "enabled": true,
                        "state": "ENABLED",
                        "blockedByPolicy": false,
                        "errors": []
                    }]),
                    None => json!([]),
                };
                Ok(json!({ "extensions": list }))
            });
        }
        {
            let loaded = Arc::clone(&loaded);
            let installs = Arc::clone(&installs);
            engine.set_service_handler("ac_extensions_install", move |_, args| {
                *loaded.lock() = Some(args["path"].as_str().unwrap_or_default().to_owned());
                installs.fetch_add(1, Ordering::SeqCst);
                Ok(json!({ "id": "scripts-ext-id" }))
            });
        }
        {
            let loaded = Arc::clone(&loaded);
            let uninstalls = Arc::clone(&uninstalls);
            engine.set_service_handler("ac_extensions_uninstall", move |_, _| {
                *loaded.lock() = None;
                uninstalls.fetch_add(1, Ordering::SeqCst);
                Ok(json!({ "ok": true }))
            });
        }
        let shared_engine: Arc<dyn BrowserEngine> = engine.clone();
        let app = AppCoordinator::new(
            store.clone(),
            shared_engine,
            crate::CoordinatorConfig {
                data_dir: Some(data_dir.to_path_buf()),
                ..crate::CoordinatorConfig::default()
            },
        );
        let default_profile = store.snapshot().profile_order[0].clone();
        app.bridge
            .lock()
            .profiles
            .insert(default_profile, EngineProfileId::from_raw(1).unwrap());
        Rig {
            app,
            engine,
            installs,
            uninstalls,
            loaded,
        }
    }

    fn pump_until(app: &Arc<AppCoordinator>, what: &str, condition: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            app.pump();
            if condition() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("timed out waiting for {what}");
    }

    fn pump_for(app: &Arc<AppCoordinator>, span: Duration) {
        let deadline = Instant::now() + span;
        while Instant::now() < deadline {
            app.pump();
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn status_generation(data_dir: &Path) -> Option<i64> {
        read_status(data_dir)
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .and_then(|v| v["generation"].as_i64())
    }

    fn status(data_dir: &Path) -> Value {
        serde_json::from_str(&read_status(data_dir).unwrap_or_default()).unwrap_or(Value::Null)
    }

    fn profile_name(app: &Arc<AppCoordinator>) -> String {
        let state = app.store().snapshot();
        state.profiles[&state.profile_order[0]].name.clone()
    }

    fn passes(scripts: &UserScripts) -> u64 {
        scripts.shared.inner.lock().passes
    }

    fn settled(scripts: &UserScripts) -> bool {
        let inner = scripts.shared.inner.lock();
        !inner.dirty
            && !inner.in_pass
            && inner
                .retry
                .is_none_or(|retry| retry.at.is_none() && retry.attempts > retry.kind.limit())
    }

    #[cfg(unix)]
    fn hold_writer_lock(data_dir: &Path) -> std::fs::File {
        use std::os::fd::AsRawFd;
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(scripts_dir(data_dir).join(LOCK_FILE))
            .unwrap();
        assert_eq!(
            unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
            0
        );
        lock
    }

    #[test]
    fn manifest_validation_rejects_extra_keys_and_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        write_generation(dir.path(), 1, "console.log(1);");
        assert!(matches!(
            read_folder(dir.path()).state,
            FolderState::Ready { generation: 1, .. }
        ));
        let ext = scripts_dir(dir.path()).join(EXTENSION_DIR);
        let bad = json!({
            "manifest_version": 3,
            "name": "Ardia Scripts",
            "version": "1",
            "permissions": ["tabs"],
            "content_scripts": []
        });
        std::fs::write(ext.join(MANIFEST_FILE), bad.to_string()).unwrap();
        assert!(matches!(
            read_folder(dir.path()).state,
            FolderState::Invalid { ref error, .. } if error.contains("permissions")
        ));
        #[cfg(unix)]
        {
            write_generation(dir.path(), 2, "console.log(2);");
            let secret = dir.path().join("outside.js");
            std::fs::write(&secret, "secret").unwrap();
            std::fs::remove_file(ext.join("script.js")).unwrap();
            std::os::unix::fs::symlink(&secret, ext.join("script.js")).unwrap();
            assert!(matches!(
                read_folder(dir.path()).state,
                FolderState::Invalid { ref error, .. } if error.contains("plain file, not a link")
            ));
        }
    }

    #[test]
    fn names_with_drive_prefixes_streams_or_separators_are_refused() {
        for odd in [
            "",
            ".",
            "..",
            "a/b",
            "a\\b",
            "C:",
            "C:evil.js",
            "file.js:stream",
            "nul\0",
        ] {
            assert!(!plain_name(odd), "{odd:?}");
        }
        assert!(plain_name("script.js"));
        let dir = tempfile::tempdir().unwrap();
        write_generation(dir.path(), 1, "x");
        let ext = scripts_dir(dir.path()).join(EXTENSION_DIR);
        for odd in [
            "C:/Windows/win.ini",
            "C:script.js",
            "lib\\script.js",
            "a//b.js",
        ] {
            let manifest = json!({
                "manifest_version": 3,
                "name": "n",
                "version": "1",
                "content_scripts": [{ "matches": ["<all_urls>"], "js": [odd] }]
            });
            std::fs::write(ext.join(MANIFEST_FILE), manifest.to_string()).unwrap();
            assert!(
                matches!(
                    read_folder(dir.path()).state,
                    FolderState::Invalid { ref error, .. } if error.contains("plain relative path")
                ),
                "{odd:?}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn linked_scripts_extension_manifest_and_script_parents_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        write_generation(outside.path(), 1, "outside");
        let outside_scripts = scripts_dir(outside.path());

        std::os::unix::fs::symlink(&outside_scripts, scripts_dir(dir.path())).unwrap();
        assert!(matches!(
            read_folder(dir.path()).state,
            FolderState::Invalid { ref error, .. } if error.contains("Scripts isn't a plain folder")
        ));
        assert_eq!(read_status(dir.path()), None);
        std::fs::remove_file(scripts_dir(dir.path())).unwrap();

        std::fs::create_dir_all(scripts_dir(dir.path())).unwrap();
        std::fs::write(scripts_dir(dir.path()).join(GENERATION_FILE), "1\n").unwrap();
        std::os::unix::fs::symlink(
            outside_scripts.join(EXTENSION_DIR),
            scripts_dir(dir.path()).join(EXTENSION_DIR),
        )
        .unwrap();
        assert!(matches!(
            read_folder(dir.path()).state,
            FolderState::Invalid { ref error, .. } if error.contains("extension isn't a plain folder")
        ));
        std::fs::remove_file(scripts_dir(dir.path()).join(EXTENSION_DIR)).unwrap();

        write_generation(dir.path(), 1, "inside");
        let ext = scripts_dir(dir.path()).join(EXTENSION_DIR);
        std::fs::remove_file(ext.join(MANIFEST_FILE)).unwrap();
        std::os::unix::fs::symlink(
            outside_scripts.join(EXTENSION_DIR).join(MANIFEST_FILE),
            ext.join(MANIFEST_FILE),
        )
        .unwrap();
        assert!(matches!(
            read_folder(dir.path()).state,
            FolderState::Invalid { ref error, .. } if error.contains("manifest.json is missing or isn't a plain file")
        ));

        std::fs::remove_file(ext.join(MANIFEST_FILE)).unwrap();
        write_generation(dir.path(), 2, "inside");
        let lib = outside.path().join("lib");
        std::fs::create_dir_all(&lib).unwrap();
        std::fs::write(lib.join("a.js"), "secret").unwrap();
        std::os::unix::fs::symlink(&lib, ext.join("lib")).unwrap();
        let manifest = json!({
            "manifest_version": 3,
            "name": "n",
            "version": "1",
            "content_scripts": [{ "matches": ["<all_urls>"], "js": ["lib/a.js"] }]
        });
        std::fs::write(ext.join(MANIFEST_FILE), manifest.to_string()).unwrap();
        assert!(matches!(
            read_folder(dir.path()).state,
            FolderState::Invalid { ref error, .. } if error.contains("plain file, not a link")
        ));

        let tree = path_tree::Dir::open(&ext).unwrap();
        assert!(tree.sub("lib").is_err());
        assert!(tree.file(MANIFEST_FILE).is_ok());
        assert!(tree.file("C:x").is_err());
    }

    #[test]
    fn duplicate_profile_names_get_distinct_suffixes_that_skip_taken_names() {
        let names = |list: &[&str]| {
            display_names(&list.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>())
        };
        assert_eq!(
            names(&["Work", "Work (2)", "Work"]),
            ["Work", "Work (2)", "Work (3)"]
        );
        assert_eq!(
            names(&["Work", "Work", "Work (2)"]),
            ["Work", "Work (3)", "Work (2)"]
        );
        assert_eq!(names(&["A", "A", "A"]), ["A", "A (2)", "A (3)"]);
        let all = names(&["W", "W (2)", "W", "W (3)", "W"]);
        let unique: HashSet<_> = all.iter().collect();
        assert_eq!(unique.len(), all.len());
    }

    #[test]
    fn watched_roots_skip_status_and_lock_writes_but_cover_extension_edits() {
        let dir = tempfile::tempdir().unwrap();
        let roots = watch_roots(dir.path());
        let scripts = scripts_dir(dir.path());
        let hit = |changed: &Path| {
            let changed = changed.to_string_lossy();
            roots
                .iter()
                .any(|root| crate::folder_watch::touches(&changed, root))
        };
        assert!(!hit(&scripts.join(STATUS_FILE)));
        assert!(!hit(&scripts.join(".status.json.1.2")));
        assert!(!hit(&scripts.join(LOCK_FILE)));
        assert!(hit(&scripts.join(GENERATION_FILE)));
        assert!(hit(&scripts.join(EXTENSION_DIR).join("script.js")));
        assert!(hit(&scripts.join(EXTENSION_DIR).join(MANIFEST_FILE)));
        assert!(hit(&scripts));
    }

    #[test]
    fn generations_apply_and_the_worker_idles_with_no_timer() {
        let dir = tempfile::tempdir().unwrap();
        let rig = rig(dir.path(), true);
        let scripts = UserScripts::start_with_options(&rig.app, dir.path().to_path_buf(), FAST);
        write_generation(dir.path(), 1, "console.log('gen1');");
        scripts.notice();
        pump_until(&rig.app, "generation 1", || {
            status_generation(dir.path()) == Some(1)
        });
        assert_eq!(rig.installs.load(Ordering::SeqCst), 1);
        pump_until(&rig.app, "settled", || settled(&scripts));
        pump_for(&rig.app, Duration::from_millis(100));
        let before = passes(&scripts);
        pump_for(&rig.app, Duration::from_millis(400));
        assert_eq!(
            passes(&scripts),
            before,
            "an untouched folder is never re-read"
        );
        assert!(scripts.shared.inner.lock().retry.is_none());

        std::fs::remove_dir_all(scripts_dir(dir.path()).join(EXTENSION_DIR)).unwrap();
        std::fs::write(scripts_dir(dir.path()).join(GENERATION_FILE), "2\n").unwrap();
        scripts.notice();
        pump_until(&rig.app, "removal", || {
            status_generation(dir.path()) == Some(2)
        });
        assert_eq!(rig.uninstalls.load(Ordering::SeqCst), 1);
        assert_eq!(
            status(dir.path())["profiles"][&profile_name(&rig.app)]["removed"],
            json!(true)
        );
        scripts.stop();
    }

    #[cfg(unix)]
    #[test]
    fn a_held_writer_lock_never_blocks_the_main_thread_and_retries_once_per_pass() {
        let dir = tempfile::tempdir().unwrap();
        let rig = rig(dir.path(), true);
        write_generation(dir.path(), 1, "one");
        let lock = hold_writer_lock(dir.path());
        let scripts = UserScripts::start_with_options(
            &rig.app,
            dir.path().to_path_buf(),
            Options {
                first_retry: Duration::from_millis(40),
                max_retry: Duration::from_millis(40),
                watch_folder: false,
            },
        );
        let started = Instant::now();
        while started.elapsed() < Duration::from_millis(300) {
            let pumped = Instant::now();
            rig.app.pump();
            assert!(pumped.elapsed() < Duration::from_millis(200));
            std::thread::sleep(Duration::from_millis(5));
        }
        let (passes, tries) = {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                {
                    let inner = scripts.shared.inner.lock();
                    if !inner.in_pass {
                        break (inner.passes, inner.lock_tries);
                    }
                }
                assert!(Instant::now() < deadline, "a pass never finished");
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        assert_eq!(tries, passes, "one lock attempt per pass");
        assert!(passes <= 12, "retries are spaced, not spun: {passes}");
        assert_eq!(rig.installs.load(Ordering::SeqCst), 0);
        drop(lock);
        pump_until(&rig.app, "generation 1 after the lock clears", || {
            status_generation(dir.path()) == Some(1)
        });
        assert_eq!(rig.installs.load(Ordering::SeqCst), 1);
        scripts.stop();
    }

    #[cfg(unix)]
    #[test]
    fn busy_retries_stop_after_a_bound_until_the_next_change() {
        let dir = tempfile::tempdir().unwrap();
        let rig = rig(dir.path(), true);
        write_generation(dir.path(), 1, "one");
        let lock = hold_writer_lock(dir.path());
        let scripts = UserScripts::start_with_options(
            &rig.app,
            dir.path().to_path_buf(),
            Options {
                first_retry: Duration::from_millis(1),
                max_retry: Duration::from_millis(1),
                watch_folder: false,
            },
        );
        pump_until(&rig.app, "busy retries to run out", || {
            scripts
                .shared
                .inner
                .lock()
                .retry
                .is_some_and(|retry| retry.at.is_none() && retry.attempts > BUSY_RETRIES)
        });
        let spent = passes(&scripts);
        assert!(spent <= u64::from(BUSY_RETRIES) + 2, "{spent}");
        pump_for(&rig.app, Duration::from_millis(100));
        assert_eq!(passes(&scripts), spent);
        drop(lock);
        scripts.notice();
        pump_until(&rig.app, "generation 1", || {
            status_generation(dir.path()) == Some(1)
        });
        scripts.stop();
    }

    #[test]
    fn an_unfinished_install_retries_a_bounded_number_of_times_then_reports() {
        let dir = tempfile::tempdir().unwrap();
        let rig = rig(dir.path(), true);
        write_generation(dir.path(), 1, "one");
        std::fs::write(scripts_dir(dir.path()).join(GENERATION_FILE), "2\n").unwrap();
        let scripts = UserScripts::start_with_options(&rig.app, dir.path().to_path_buf(), FAST);
        pump_until(&rig.app, "unfinished install reported", || {
            status_generation(dir.path()) == Some(2)
        });
        let report = status(dir.path());
        assert!(
            report["profiles"][&profile_name(&rig.app)]["error"]
                .as_str()
                .is_some_and(|e| e.contains("didn't finish"))
        );
        pump_until(&rig.app, "settled", || settled(&scripts));
        let spent = passes(&scripts);
        assert!(spent <= u64::from(PENDING_RETRIES) + 2, "{spent}");
        pump_for(&rig.app, Duration::from_millis(150));
        assert_eq!(passes(&scripts), spent);
        assert_eq!(rig.installs.load(Ordering::SeqCst), 0);
        scripts.stop();
    }

    #[test]
    fn a_malformed_generation_is_a_persistent_error_without_retries() {
        let dir = tempfile::tempdir().unwrap();
        let rig = rig(dir.path(), true);
        write_generation(dir.path(), 1, "one");
        std::fs::write(
            scripts_dir(dir.path())
                .join(EXTENSION_DIR)
                .join(GENERATION_FILE),
            "one\n",
        )
        .unwrap();
        let scripts = UserScripts::start_with_options(&rig.app, dir.path().to_path_buf(), FAST);
        pump_until(&rig.app, "error status", || {
            status(dir.path())["profiles"][&profile_name(&rig.app)]["error"]
                .as_str()
                .is_some_and(|e| e.contains("whole number"))
        });
        pump_until(&rig.app, "settled", || settled(&scripts));
        assert!(scripts.shared.inner.lock().retry.is_none());
        let spent = passes(&scripts);
        assert!(spent <= 2, "{spent}");
        pump_for(&rig.app, Duration::from_millis(150));
        assert_eq!(passes(&scripts), spent);
        scripts.stop();
    }

    #[cfg(unix)]
    #[test]
    fn a_scripts_folder_that_cannot_be_created_does_not_loop() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        let rig = rig(&data, true);
        std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o555)).unwrap();
        let scripts = UserScripts::start_with_options(&rig.app, data.clone(), FAST);
        pump_until(&rig.app, "trouble retries to run out", || {
            scripts.shared.inner.lock().retry.is_some_and(|retry| {
                retry.at.is_none()
                    && retry.kind == RetryKind::Trouble
                    && retry.attempts > TROUBLE_RETRIES
            })
        });
        let spent = passes(&scripts);
        pump_for(&rig.app, Duration::from_millis(150));
        let after = passes(&scripts);
        std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(after, spent);
        assert!(spent <= u64::from(TROUBLE_RETRIES) + 2, "{spent}");
        scripts.stop();
    }

    #[test]
    fn a_generation_committed_before_the_status_write_is_published_instead_of_the_stale_one() {
        let dir = tempfile::tempdir().unwrap();
        let rig = rig(dir.path(), true);
        write_generation(dir.path(), 1, "one");
        let scripts = UserScripts::start_with_options(&rig.app, dir.path().to_path_buf(), FAST);
        let data = dir.path().to_path_buf();
        let fired = Arc::new(AtomicUsize::new(0));
        {
            let fired = Arc::clone(&fired);
            *scripts.shared.before_publish.lock() = Some(Box::new(move || {
                if fired.fetch_add(1, Ordering::SeqCst) == 0 {
                    write_generation(&data, 2, "two");
                }
            }));
        }
        pump_until(&rig.app, "generation 2", || {
            status_generation(dir.path()) == Some(2)
        });
        assert_eq!(rig.installs.load(Ordering::SeqCst), 2);
        scripts.stop();
    }

    #[test]
    fn a_generation_committed_right_after_the_status_write_is_still_applied() {
        let dir = tempfile::tempdir().unwrap();
        let rig = rig(dir.path(), true);
        write_generation(dir.path(), 1, "one");
        let scripts = UserScripts::start_with_options(&rig.app, dir.path().to_path_buf(), FAST);
        let data = dir.path().to_path_buf();
        let weak = Arc::downgrade(&scripts.shared);
        let fired = Arc::new(AtomicUsize::new(0));
        {
            let fired = Arc::clone(&fired);
            *scripts.shared.after_publish.lock() = Some(Box::new(move || {
                if fired.fetch_add(1, Ordering::SeqCst) == 0 {
                    write_generation(&data, 2, "two");
                    if let Some(shared) = weak.upgrade() {
                        shared.notice();
                    }
                }
            }));
        }
        pump_until(&rig.app, "generation 2", || {
            status_generation(dir.path()) == Some(2)
        });
        assert_eq!(rig.installs.load(Ordering::SeqCst), 2);
        scripts.stop();
    }

    #[test]
    fn in_place_script_and_manifest_edits_and_repairs_reload_the_extension() {
        let dir = tempfile::tempdir().unwrap();
        let rig = rig(dir.path(), true);
        write_generation(dir.path(), 1, "one");
        let scripts = UserScripts::start_with_options(&rig.app, dir.path().to_path_buf(), FAST);
        pump_until(&rig.app, "generation 1", || {
            rig.installs.load(Ordering::SeqCst) == 1 && status_generation(dir.path()) == Some(1)
        });
        let ext = scripts_dir(dir.path()).join(EXTENSION_DIR);
        std::fs::write(ext.join("script.js"), "edited in place, longer body").unwrap();
        scripts.notice();
        pump_until(&rig.app, "reload after a script edit", || {
            rig.installs.load(Ordering::SeqCst) == 2
        });
        std::fs::remove_file(ext.join("script.js")).unwrap();
        scripts.notice();
        pump_until(&rig.app, "missing script reported", || {
            status(dir.path())["profiles"][&profile_name(&rig.app)]["error"]
                .as_str()
                .is_some_and(|e| e.contains("missing"))
        });
        assert_eq!(rig.uninstalls.load(Ordering::SeqCst), 1);
        std::fs::write(ext.join("script.js"), "restored").unwrap();
        scripts.notice();
        pump_until(&rig.app, "reload after a repair", || {
            rig.installs.load(Ordering::SeqCst) == 3
                && status(dir.path())["profiles"][&profile_name(&rig.app)]["ok"] == json!(true)
        });
        scripts.stop();
    }

    #[test]
    fn saved_status_is_checked_against_the_live_engine_and_its_profile_identity() {
        let dir = tempfile::tempdir().unwrap();
        let rig = rig(dir.path(), true);
        write_generation(dir.path(), 1, "one");
        let name = profile_name(&rig.app);
        std::fs::write(
            scripts_dir(dir.path()).join(STATUS_FILE),
            serde_json::to_string(&json!({
                "version": 1,
                "generation": 1,
                "profiles": { name: { "ok": true } }
            }))
            .unwrap(),
        )
        .unwrap();
        let scripts = UserScripts::start_with_options(&rig.app, dir.path().to_path_buf(), FAST);
        pump_until(&rig.app, "install despite a saved ok", || {
            rig.installs.load(Ordering::SeqCst) == 1
        });
        pump_until(&rig.app, "settled", || {
            settled(&scripts) && status_generation(dir.path()) == Some(1)
        });

        let default_profile = rig.app.store().snapshot().profile_order[0].clone();
        rig.app
            .bridge
            .lock()
            .profiles
            .insert(default_profile, EngineProfileId::from_raw(2).unwrap());
        *rig.loaded.lock() = None;
        scripts.sync();
        pump_until(&rig.app, "install into the rebuilt engine profile", || {
            rig.installs.load(Ordering::SeqCst) == 2
        });
        scripts.stop();
    }

    #[test]
    fn a_saved_status_that_matches_the_live_engine_is_adopted_without_reinstalling() {
        let dir = tempfile::tempdir().unwrap();
        let rig = rig(dir.path(), true);
        write_generation(dir.path(), 1, "one");
        *rig.loaded.lock() = Some(extension_path_string(dir.path()));
        let name = profile_name(&rig.app);
        std::fs::write(
            scripts_dir(dir.path()).join(STATUS_FILE),
            serde_json::to_string(&json!({
                "version": 1,
                "generation": 1,
                "profiles": { name: { "ok": true } }
            }))
            .unwrap(),
        )
        .unwrap();
        let scripts = UserScripts::start_with_options(&rig.app, dir.path().to_path_buf(), FAST);
        pump_until(&rig.app, "verified", || {
            settled(&scripts)
                && scripts
                    .shared
                    .inner
                    .lock()
                    .applied
                    .values()
                    .any(|a| a.token.is_some())
        });
        assert_eq!(rig.installs.load(Ordering::SeqCst), 0);
        scripts.stop();
    }

    #[test]
    fn the_folder_watcher_notices_in_place_edits_without_polling() {
        let dir = tempfile::tempdir().unwrap();
        let rig = rig(dir.path(), true);
        write_generation(dir.path(), 1, "one");
        let scripts = UserScripts::start_with_options(
            &rig.app,
            dir.path().to_path_buf(),
            Options {
                watch_folder: true,
                ..FAST
            },
        );
        pump_until(&rig.app, "generation 1", || {
            rig.installs.load(Ordering::SeqCst) == 1 && status_generation(dir.path()) == Some(1)
        });
        {
            let inner = scripts.shared.inner.lock();
            assert!(
                inner.stream_live,
                "the folder stream started before the first pass"
            );
            assert_eq!(inner.passes_before_stream, 0);
        }
        let ext = scripts_dir(dir.path()).join(EXTENSION_DIR);
        crate::folder_watch::write_until_seen(
            |round| {
                std::fs::write(ext.join("script.js"), format!("edited {round}")).unwrap();
            },
            || {
                rig.app.pump();
                rig.installs.load(Ordering::SeqCst) >= 2
            },
            "the watcher to reload an in-place edit",
        );
        scripts.stop();
    }

    #[test]
    fn manifest_versions_follow_chromium_rules() {
        for good in [
            "1",
            "0.1",
            "1.2.3.4",
            "65535.0.0.1",
            "10.0",
            "0",
            "0.0.0",
            "1.002.3",
            "65536",
            "4294967295.1",
            "1.00",
        ] {
            assert!(chromium_version(good), "{good}");
        }
        for bad in [
            "",
            "invalid",
            "1.2.3.4.5",
            "01",
            "00.1",
            "4294967296",
            "1..2",
            "-1",
            "+1",
            "1.+2",
            "1.2a",
            " 1",
            "1.",
        ] {
            assert!(!chromium_version(bad), "{bad}");
        }
        let float_dir = tempfile::tempdir().unwrap();
        write_generation(float_dir.path(), 1, "x");
        let float_manifest = json!({
            "manifest_version": 3.0,
            "name": "n",
            "version": "1",
            "content_scripts": []
        });
        std::fs::write(
            scripts_dir(float_dir.path())
                .join(EXTENSION_DIR)
                .join(MANIFEST_FILE),
            float_manifest.to_string(),
        )
        .unwrap();
        assert!(matches!(
            read_folder(float_dir.path()).state,
            FolderState::Invalid { ref error, .. } if error == "manifest_version must be 3"
        ));
        let dir = tempfile::tempdir().unwrap();
        write_generation(dir.path(), 1, "x");
        let ext = scripts_dir(dir.path()).join(EXTENSION_DIR);
        let manifest = json!({
            "manifest_version": 3,
            "name": "n",
            "version": "invalid",
            "content_scripts": []
        });
        std::fs::write(ext.join(MANIFEST_FILE), manifest.to_string()).unwrap();
        assert!(matches!(
            read_folder(dir.path()).state,
            FolderState::Invalid { ref error, .. } if error.starts_with("version must be")
        ));
    }

    fn disabled_engine(
        rig: &Rig,
        path: String,
        loads: bool,
    ) -> (
        Arc<AtomicUsize>,
        Arc<AtomicUsize>,
        Arc<AtomicUsize>,
        Arc<parking_lot::Mutex<bool>>,
    ) {
        let enabled = Arc::new(parking_lot::Mutex::new(false));
        let installs = Arc::new(AtomicUsize::new(0));
        let reloads = Arc::new(AtomicUsize::new(0));
        let disables = Arc::new(AtomicUsize::new(0));
        {
            let enabled = Arc::clone(&enabled);
            rig.engine
                .set_service_handler("ac_extensions_list", move |_, _| {
                    let on = *enabled.lock();
                    Ok(json!({ "extensions": [{
                        "id": "scripts-ext-id",
                        "path": path,
                        "enabled": on,
                        "state": if on { "ENABLED" } else { "DISABLED" },
                        "blockedByPolicy": false,
                        "errors": []
                    }] }))
                });
        }
        {
            let enabled = Arc::clone(&enabled);
            let installs = Arc::clone(&installs);
            rig.engine
                .set_service_handler("ac_extensions_install", move |_, _| {
                    installs.fetch_add(1, Ordering::SeqCst);
                    if !loads {
                        return Err(ardia_engine::EngineError::failed(
                            "Invalid value for 'content_scripts[0].matches[0]'.",
                        ));
                    }
                    *enabled.lock() = true;
                    Ok(json!({ "id": "scripts-ext-id" }))
                });
        }
        {
            let reloads = Arc::clone(&reloads);
            rig.engine
                .set_service_handler("ac_extensions_reload", move |_, _| {
                    reloads.fetch_add(1, Ordering::SeqCst);
                    Ok(json!({}))
                });
        }
        {
            let enabled = Arc::clone(&enabled);
            let disables = Arc::clone(&disables);
            rig.engine
                .set_service_handler("ac_extensions_set_enabled", move |_, args| {
                    if args["enabled"] == json!(false) {
                        disables.fetch_add(1, Ordering::SeqCst);
                        *enabled.lock() = false;
                    }
                    Ok(json!({}))
                });
        }
        (installs, reloads, disables, enabled)
    }

    #[test]
    fn a_disabled_copy_whose_new_load_fails_reports_the_error_even_while_the_list_is_stale() {
        let dir = tempfile::tempdir().unwrap();
        let rig = rig(dir.path(), true);
        write_generation(dir.path(), 1, "one");
        let (installs, reloads, disables, _enabled) =
            disabled_engine(&rig, extension_path_string(dir.path()), false);
        let scripts = UserScripts::start_with_options(&rig.app, dir.path().to_path_buf(), FAST);
        pump_until(&rig.app, "the load error", || {
            status(dir.path())["profiles"][&profile_name(&rig.app)]["error"]
                .as_str()
                .is_some_and(|e| e.contains("matches"))
        });
        assert_eq!(installs.load(Ordering::SeqCst), 1);
        assert_eq!(reloads.load(Ordering::SeqCst), 0);
        assert_eq!(disables.load(Ordering::SeqCst), 0);
        assert!(scripts.shared.inner.lock().applied.is_empty());
        scripts.stop();
    }

    #[test]
    fn a_disabled_copy_is_confirmed_by_a_finished_load_and_stays_disabled() {
        let dir = tempfile::tempdir().unwrap();
        let rig = rig(dir.path(), true);
        write_generation(dir.path(), 1, "one");
        let (installs, reloads, disables, _enabled) =
            disabled_engine(&rig, extension_path_string(dir.path()), true);
        let scripts = UserScripts::start_with_options(&rig.app, dir.path().to_path_buf(), FAST);
        pump_until(&rig.app, "disabled status", || {
            status(dir.path())["profiles"][&profile_name(&rig.app)]["disabled"] == json!(true)
        });
        assert_eq!(installs.load(Ordering::SeqCst), 1);
        assert_eq!(reloads.load(Ordering::SeqCst), 0);
        assert_eq!(disables.load(Ordering::SeqCst), 1);
        assert!(
            scripts
                .shared
                .inner
                .lock()
                .applied
                .values()
                .any(|applied| applied.outcome == ScriptsOutcome::Disabled)
        );
        scripts.stop();
    }

    #[test]
    fn a_disabled_copy_is_disabled_again_even_when_the_pass_stops_mid_install() {
        let dir = tempfile::tempdir().unwrap();
        let rig = rig(dir.path(), false);
        write_generation(dir.path(), 1, "one");
        let (_installs, _reloads, disables, enabled) =
            disabled_engine(&rig, extension_path_string(dir.path()), true);
        let stopper: Arc<Mutex<Option<Weak<Shared>>>> = Arc::new(Mutex::new(None));
        let enabled_by_install = Arc::new(AtomicUsize::new(0));
        {
            let stopper = Arc::clone(&stopper);
            let enabled_by_install = Arc::clone(&enabled_by_install);
            let enabled = Arc::clone(&enabled);
            rig.engine
                .set_service_handler("ac_extensions_install", move |_, _| {
                    if let Some(shared) = stopper.lock().as_ref().and_then(Weak::upgrade) {
                        shared.inner.lock().stopped = true;
                    }
                    *enabled.lock() = true;
                    enabled_by_install.fetch_add(1, Ordering::SeqCst);
                    Ok(json!({ "id": "scripts-ext-id" }))
                });
        }
        let scripts = UserScripts::start_with_options(&rig.app, dir.path().to_path_buf(), FAST);
        *stopper.lock() = Some(Arc::downgrade(&scripts.shared));
        rig.app
            .dispatch_action(ardia_state::Action::UpdateSettings {
                patch: ardia_state::settings::SettingsPatch::new().set("cliControl", true),
                from_sync: false,
            })
            .unwrap();
        scripts.sync();
        pump_until(&rig.app, "the install that stops the pass", || {
            enabled_by_install.load(Ordering::SeqCst) == 1
        });
        pump_until(&rig.app, "the copy to be disabled again", || {
            disables.load(Ordering::SeqCst) == 1
        });
        assert!(scripts.shared.halted());
        assert!(
            !*enabled.lock(),
            "the copy the install enabled ends disabled"
        );
        scripts.stop();
    }

    #[test]
    fn a_failed_disable_keeps_the_disabled_choice_until_a_retry_confirms_it() {
        let dir = tempfile::tempdir().unwrap();
        let rig = rig(dir.path(), true);
        write_generation(dir.path(), 1, "one");
        let (installs, _reloads, disables, enabled) =
            disabled_engine(&rig, extension_path_string(dir.path()), true);
        let refusals = Arc::new(AtomicUsize::new(0));
        {
            let refusals = Arc::clone(&refusals);
            let enabled = Arc::clone(&enabled);
            let disables = Arc::clone(&disables);
            rig.engine
                .set_service_handler("ac_extensions_set_enabled", move |_, args| {
                    if args["enabled"] != json!(false) {
                        return Ok(json!({}));
                    }
                    if refusals.fetch_add(1, Ordering::SeqCst) == 0 {
                        return Err(ardia_engine::EngineError::failed("the profile is busy"));
                    }
                    disables.fetch_add(1, Ordering::SeqCst);
                    *enabled.lock() = false;
                    Ok(json!({}))
                });
        }
        let scripts = UserScripts::start_with_options(&rig.app, dir.path().to_path_buf(), FAST);
        pump_until(&rig.app, "the retried disable", || {
            status(dir.path())["profiles"][&profile_name(&rig.app)]["disabled"] == json!(true)
        });
        assert!(!*enabled.lock());
        assert_eq!(disables.load(Ordering::SeqCst), 1);
        assert_eq!(installs.load(Ordering::SeqCst), 2);
        assert!(scripts.shared.inner.lock().keep_disabled.is_empty());
        scripts.stop();
    }

    #[test]
    fn a_transient_engine_failure_is_retried_without_another_folder_change() {
        let dir = tempfile::tempdir().unwrap();
        let rig = rig(dir.path(), true);
        write_generation(dir.path(), 1, "one");
        let lists = Arc::new(AtomicUsize::new(0));
        {
            let lists = Arc::clone(&lists);
            let loaded = Arc::clone(&rig.loaded);
            rig.engine
                .set_service_handler("ac_extensions_list", move |_, _| {
                    if lists.fetch_add(1, Ordering::SeqCst) == 0 {
                        return Err(ardia_engine::EngineError::failed("the profile is busy"));
                    }
                    let list = match loaded.lock().clone() {
                        Some(path) => json!([{
                            "id": "scripts-ext-id",
                            "path": path,
                            "enabled": true,
                            "state": "ENABLED",
                            "blockedByPolicy": false,
                            "errors": []
                        }]),
                        None => json!([]),
                    };
                    Ok(json!({ "extensions": list }))
                });
        }
        let scripts = UserScripts::start_with_options(&rig.app, dir.path().to_path_buf(), FAST);
        pump_until(&rig.app, "the retried install", || {
            status(dir.path())["profiles"][&profile_name(&rig.app)]["ok"] == json!(true)
        });
        assert_eq!(rig.installs.load(Ordering::SeqCst), 1);
        pump_until(&rig.app, "settled", || settled(&scripts));
        assert!(scripts.shared.inner.lock().retry.is_none());
        scripts.stop();
    }

    fn list_failing_first(rig: &Rig, failures: usize, path: Option<String>) {
        let lists = Arc::new(AtomicUsize::new(0));
        let loaded = Arc::clone(&rig.loaded);
        rig.engine
            .set_service_handler("ac_extensions_list", move |_, _| {
                if lists.fetch_add(1, Ordering::SeqCst) < failures {
                    return Err(ardia_engine::EngineError::failed("the profile is busy"));
                }
                let list = match (&path, loaded.lock().clone()) {
                    (Some(path), _) => json!([{
                        "id": "scripts-ext-id",
                        "path": path,
                        "enabled": false,
                        "state": "DISABLED",
                        "blockedByPolicy": false,
                        "errors": []
                    }]),
                    (None, Some(path)) => json!([{
                        "id": "scripts-ext-id",
                        "path": path,
                        "enabled": true,
                        "state": "ENABLED",
                        "blockedByPolicy": false,
                        "errors": []
                    }]),
                    (None, None) => json!([]),
                };
                Ok(json!({ "extensions": list }))
            });
    }

    #[cfg(unix)]
    #[test]
    fn writer_lock_retries_never_spend_the_engine_retry_budget() {
        let dir = tempfile::tempdir().unwrap();
        let rig = rig(dir.path(), true);
        write_generation(dir.path(), 1, "one");
        list_failing_first(&rig, 1, None);
        let scripts = UserScripts::start_with_options(
            &rig.app,
            dir.path().to_path_buf(),
            Options {
                first_retry: Duration::from_millis(1),
                max_retry: Duration::from_millis(2),
                watch_folder: false,
            },
        );
        let held: Arc<Mutex<Option<std::fs::File>>> = Arc::new(Mutex::new(None));
        let turns = Arc::new(AtomicUsize::new(0));
        {
            let held = Arc::clone(&held);
            let turns = Arc::clone(&turns);
            let data = dir.path().to_path_buf();
            *scripts.shared.before_snapshot.lock() = Some(Box::new(move || {
                let mut slot = held.lock();
                if turns.fetch_add(1, Ordering::SeqCst)
                    < usize::try_from(ENGINE_RETRIES).unwrap() + 2
                {
                    if slot.is_none() {
                        *slot = Some(hold_writer_lock(&data));
                    }
                } else {
                    slot.take();
                }
            }));
        }
        pump_until(
            &rig.app,
            "the install after busy passes and a failed list",
            || status(dir.path())["profiles"][&profile_name(&rig.app)]["ok"] == json!(true),
        );
        assert_eq!(rig.installs.load(Ordering::SeqCst), 1);
        scripts.stop();
    }

    #[test]
    fn a_failed_check_after_a_wake_keeps_the_cached_result_and_checks_again() {
        let dir = tempfile::tempdir().unwrap();
        let rig = rig(dir.path(), true);
        write_generation(dir.path(), 1, "one");
        let scripts = UserScripts::start_with_options(&rig.app, dir.path().to_path_buf(), FAST);
        pump_until(&rig.app, "generation 1", || {
            status(dir.path())["profiles"][&profile_name(&rig.app)]["ok"] == json!(true)
        });
        pump_until(&rig.app, "settled", || settled(&scripts));
        list_failing_first(&rig, 1, Some(extension_path_string(dir.path())));
        scripts.wake();
        pump_until(&rig.app, "the disabled copy reported", || {
            status(dir.path())["profiles"][&profile_name(&rig.app)]["disabled"] == json!(true)
        });
        assert_eq!(rig.installs.load(Ordering::SeqCst), 1);
        scripts.stop();
    }

    #[cfg(unix)]
    #[test]
    fn a_new_generation_gets_fresh_status_write_retries() {
        let dir = tempfile::tempdir().unwrap();
        let rig = rig(dir.path(), true);
        write_generation(dir.path(), 1, "one");
        let blocker = scripts_dir(dir.path()).join(STATUS_FILE);
        std::fs::create_dir_all(&blocker).unwrap();
        let scripts = UserScripts::start_with_options(
            &rig.app,
            dir.path().to_path_buf(),
            Options {
                first_retry: Duration::from_millis(5),
                max_retry: Duration::from_millis(10),
                watch_folder: false,
            },
        );
        pump_until(&rig.app, "generation 1's write budget to run out", || {
            let inner = scripts.shared.inner.lock();
            !inner.in_pass
                && inner.status_failures >= STATUS_WRITE_RETRIES
                && inner.retry.is_none_or(|retry| retry.at.is_none())
        });
        write_generation(dir.path(), 2, "two");
        scripts.notice();
        pump_until(&rig.app, "a fresh budget for generation 2", || {
            let inner = scripts.shared.inner.lock();
            inner
                .failed_status
                .as_deref()
                .is_some_and(|text| text.contains("\"generation\": 2"))
                && inner.status_failures < STATUS_WRITE_RETRIES
                && inner.retry.is_some_and(|retry| retry.at.is_some())
        });
        std::fs::remove_dir(&blocker).unwrap();
        pump_until(&rig.app, "generation 2 written", || {
            status_generation(dir.path()) == Some(2)
        });
        scripts.stop();
    }

    #[cfg(unix)]
    #[test]
    fn a_scripts_folder_replaced_while_its_lock_is_held_is_not_written() {
        let dir = tempfile::tempdir().unwrap();
        let rig = rig(dir.path(), true);
        write_generation(dir.path(), 1, "one");
        let scripts = UserScripts::start_with_options(&rig.app, dir.path().to_path_buf(), FAST);
        let data = dir.path().to_path_buf();
        let fired = Arc::new(AtomicUsize::new(0));
        {
            let fired = Arc::clone(&fired);
            *scripts.shared.after_publish_lock.lock() = Some(Box::new(move || {
                if fired.fetch_add(1, Ordering::SeqCst) == 0 {
                    std::fs::rename(scripts_dir(&data), data.join("Scripts-old")).unwrap();
                    write_generation(&data, 2, "two");
                }
            }));
        }
        pump_until(&rig.app, "generation 2 in the new folder", || {
            status_generation(dir.path()) == Some(2)
        });
        assert!(
            std::fs::symlink_metadata(dir.path().join("Scripts-old").join(STATUS_FILE)).is_err()
        );
        scripts.stop();
    }

    #[test]
    fn a_disable_whose_copy_is_missing_from_the_next_list_keeps_the_choice() {
        let dir = tempfile::tempdir().unwrap();
        let rig = rig(dir.path(), true);
        write_generation(dir.path(), 1, "one");
        let (_installs, _reloads, _disables, enabled) =
            disabled_engine(&rig, extension_path_string(dir.path()), true);
        let lists = Arc::new(AtomicUsize::new(0));
        {
            let lists = Arc::clone(&lists);
            let enabled = Arc::clone(&enabled);
            let path = extension_path_string(dir.path());
            rig.engine
                .set_service_handler("ac_extensions_list", move |_, _| {
                    if lists.fetch_add(1, Ordering::SeqCst) == 1 {
                        return Ok(json!({ "extensions": [] }));
                    }
                    let on = *enabled.lock();
                    Ok(json!({ "extensions": [{
                        "id": "scripts-ext-id",
                        "path": path,
                        "enabled": on,
                        "state": if on { "ENABLED" } else { "DISABLED" },
                        "blockedByPolicy": false,
                        "errors": []
                    }] }))
                });
        }
        let scripts = UserScripts::start_with_options(&rig.app, dir.path().to_path_buf(), FAST);
        pump_until(&rig.app, "the missing copy reported", || {
            status(dir.path())["profiles"][&profile_name(&rig.app)]["error"]
                .as_str()
                .is_some_and(|e| e.contains("didn't show up"))
        });
        assert_eq!(scripts.shared.inner.lock().keep_disabled.len(), 1);
        pump_until(&rig.app, "the confirmed disable", || {
            status(dir.path())["profiles"][&profile_name(&rig.app)]["disabled"] == json!(true)
        });
        assert!(scripts.shared.inner.lock().keep_disabled.is_empty());
        scripts.stop();
    }

    #[test]
    fn a_disable_still_owed_is_remembered_when_a_later_job_is_cancelled() {
        let dir = tempfile::tempdir().unwrap();
        let rig = rig(dir.path(), true);
        write_generation(dir.path(), 1, "one");
        let shared = Arc::new(Shared {
            data_dir: dir.path().to_path_buf(),
            options: FAST,
            inner: Mutex::new(Inner {
                watching: true,
                ..Inner::default()
            }),
            changed: Condvar::new(),
            refuse_streams: std::sync::atomic::AtomicU32::new(0),
            before_snapshot: Mutex::new(None),
            before_publish: Mutex::new(None),
            after_publish_lock: Mutex::new(None),
            after_publish: Mutex::new(None),
        });
        let path = extension_path_string(dir.path());
        {
            let path = path.clone();
            rig.engine
                .set_service_handler("ac_extensions_list", move |_, _| {
                    Ok(json!({ "extensions": [{
                        "id": "scripts-ext-id",
                        "path": path,
                        "enabled": true,
                        "state": "ENABLED",
                        "blockedByPolicy": false,
                        "errors": []
                    }] }))
                });
        }
        rig.engine
            .set_service_handler("ac_extensions_install", |_, _| {
                Ok(json!({ "id": "scripts-ext-id" }))
            });
        {
            let shared = Arc::downgrade(&shared);
            rig.engine
                .set_service_handler("ac_extensions_set_enabled", move |_, _| {
                    if let Some(shared) = shared.upgrade() {
                        shared.inner.lock().stopped = true;
                    }
                    Err(ardia_engine::EngineError::failed("the profile is busy"))
                });
        }
        let jobs = ["first", "second"]
            .into_iter()
            .map(|folder| Job {
                folder: folder.to_owned(),
                work: Work::Load(path.clone()),
                verify: None,
                disabled_intent: true,
            })
            .collect();
        let engine = rig.app.engine().unwrap();
        let reply = futures::executor::block_on(run_jobs(
            &engine,
            &rig.app.weak(),
            &Arc::downgrade(&shared),
            jobs,
        ));
        assert!(reply.is_none(), "the cancelled batch publishes nothing");
        let kept = shared.inner.lock().keep_disabled.clone();
        assert!(kept.contains("first"));
        assert!(!kept.contains("second"));
    }

    #[test]
    fn a_disable_owed_from_a_cancelled_batch_is_finished_before_a_saved_ok_is_trusted() {
        let dir = tempfile::tempdir().unwrap();
        let rig = rig(dir.path(), true);
        write_generation(dir.path(), 1, "one");
        let name = profile_name(&rig.app);
        std::fs::write(
            scripts_dir(dir.path()).join(STATUS_FILE),
            serde_json::to_string(&json!({
                "version": 1,
                "generation": 1,
                "profiles": { name.clone(): { "ok": true } }
            }))
            .unwrap(),
        )
        .unwrap();
        let folder_key = scripts_targets(&rig.app, &rig.app.store().snapshot())
            .keys()
            .next()
            .cloned()
            .unwrap();
        let path = extension_path_string(dir.path());
        let enabled = Arc::new(parking_lot::Mutex::new(false));
        let refuse_disable = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let batch = Arc::new(Shared {
            data_dir: dir.path().to_path_buf(),
            options: FAST,
            inner: Mutex::new(Inner {
                watching: true,
                ..Inner::default()
            }),
            changed: Condvar::new(),
            refuse_streams: std::sync::atomic::AtomicU32::new(0),
            before_snapshot: Mutex::new(None),
            before_publish: Mutex::new(None),
            after_publish_lock: Mutex::new(None),
            after_publish: Mutex::new(None),
        });
        {
            let path = path.clone();
            let enabled = Arc::clone(&enabled);
            rig.engine
                .set_service_handler("ac_extensions_list", move |_, _| {
                    let on = *enabled.lock();
                    Ok(json!({ "extensions": [{
                        "id": "scripts-ext-id",
                        "path": path,
                        "enabled": on,
                        "state": if on { "ENABLED" } else { "DISABLED" },
                        "blockedByPolicy": false,
                        "errors": []
                    }] }))
                });
        }
        {
            let enabled = Arc::clone(&enabled);
            let installs = Arc::clone(&rig.installs);
            rig.engine
                .set_service_handler("ac_extensions_install", move |_, _| {
                    installs.fetch_add(1, Ordering::SeqCst);
                    *enabled.lock() = true;
                    Ok(json!({ "id": "scripts-ext-id" }))
                });
        }
        {
            let enabled = Arc::clone(&enabled);
            let refuse_disable = Arc::clone(&refuse_disable);
            let cancelled = Arc::downgrade(&batch);
            rig.engine
                .set_service_handler("ac_extensions_set_enabled", move |_, args| {
                    if refuse_disable.load(Ordering::SeqCst) {
                        if let Some(batch) = cancelled.upgrade() {
                            batch.inner.lock().stopped = true;
                        }
                        return Err(ardia_engine::EngineError::failed("the profile is busy"));
                    }
                    if args["enabled"] == json!(false) {
                        *enabled.lock() = false;
                    }
                    Ok(json!({}))
                });
        }
        let jobs = [folder_key.clone(), "a-second-profile".to_owned()]
            .into_iter()
            .map(|folder| Job {
                folder,
                work: Work::Load(path.clone()),
                verify: None,
                disabled_intent: true,
            })
            .collect();
        let engine = rig.app.engine().unwrap();
        let reply = futures::executor::block_on(run_jobs(
            &engine,
            &rig.app.weak(),
            &Arc::downgrade(&batch),
            jobs,
        ));
        assert!(reply.is_none());
        assert!(*enabled.lock(), "the replacement was left enabled");
        let owed = batch.inner.lock().keep_disabled.clone();
        assert!(owed.contains(&folder_key));

        let control = |on: bool| {
            rig.app
                .dispatch_action(ardia_state::Action::UpdateSettings {
                    patch: ardia_state::settings::SettingsPatch::new().set("cliControl", on),
                    from_sync: false,
                })
                .unwrap();
        };
        control(false);
        let scripts = UserScripts::start_with_options(&rig.app, dir.path().to_path_buf(), FAST);
        scripts.shared.inner.lock().keep_disabled = owed;
        refuse_disable.store(false, Ordering::SeqCst);
        control(true);
        scripts.sync();
        pump_until(&rig.app, "the owed disable finished", || {
            status(dir.path())["profiles"][&name]["disabled"] == json!(true)
        });
        assert!(
            !*enabled.lock(),
            "the copy ends disabled, not reported ok while enabled"
        );
        assert!(scripts.shared.inner.lock().keep_disabled.is_empty());
        scripts.stop();
    }

    #[test]
    fn a_failed_cleanup_of_an_invalid_folder_keeps_the_owed_disable() {
        let dir = tempfile::tempdir().unwrap();
        let rig = rig(dir.path(), false);
        write_generation(dir.path(), 1, "one");
        let ext = scripts_dir(dir.path()).join(EXTENSION_DIR);
        let invalid = json!({
            "manifest_version": 3,
            "name": "n",
            "version": "1",
            "permissions": ["tabs"],
            "content_scripts": []
        });
        std::fs::write(ext.join(MANIFEST_FILE), invalid.to_string()).unwrap();
        let path = extension_path_string(dir.path());
        let enabled = Arc::new(parking_lot::Mutex::new(true));
        let lists_fail = Arc::new(std::sync::atomic::AtomicBool::new(true));
        {
            let enabled = Arc::clone(&enabled);
            let lists_fail = Arc::clone(&lists_fail);
            rig.engine
                .set_service_handler("ac_extensions_list", move |_, _| {
                    if lists_fail.load(Ordering::SeqCst) {
                        return Err(ardia_engine::EngineError::failed("the profile is busy"));
                    }
                    let on = *enabled.lock();
                    Ok(json!({ "extensions": [{
                        "id": "scripts-ext-id",
                        "path": path,
                        "enabled": on,
                        "state": if on { "ENABLED" } else { "DISABLED" },
                        "blockedByPolicy": false,
                        "errors": []
                    }] }))
                });
        }
        rig.engine
            .set_service_handler("ac_extensions_uninstall", |_, _| {
                Err(ardia_engine::EngineError::failed(
                    "the copy can't be removed",
                ))
            });
        {
            let enabled = Arc::clone(&enabled);
            rig.engine
                .set_service_handler("ac_extensions_install", move |_, _| {
                    *enabled.lock() = true;
                    Ok(json!({ "id": "scripts-ext-id" }))
                });
        }
        {
            let enabled = Arc::clone(&enabled);
            rig.engine
                .set_service_handler("ac_extensions_set_enabled", move |_, args| {
                    if args["enabled"] == json!(false) {
                        *enabled.lock() = false;
                    }
                    Ok(json!({}))
                });
        }
        let folder_key = scripts_targets(&rig.app, &rig.app.store().snapshot())
            .keys()
            .next()
            .cloned()
            .unwrap();
        let scripts = UserScripts::start_with_options(&rig.app, dir.path().to_path_buf(), FAST);
        scripts
            .shared
            .inner
            .lock()
            .keep_disabled
            .insert(folder_key.clone());
        rig.app
            .dispatch_action(ardia_state::Action::UpdateSettings {
                patch: ardia_state::settings::SettingsPatch::new().set("cliControl", true),
                from_sync: false,
            })
            .unwrap();
        scripts.sync();
        pump_until(&rig.app, "the failed cleanup reported", || {
            status(dir.path())["profiles"][&profile_name(&rig.app)]["error"]
                .as_str()
                .is_some_and(|e| e.contains("busy"))
        });
        assert!(
            scripts
                .shared
                .inner
                .lock()
                .keep_disabled
                .contains(&folder_key)
        );
        write_generation(dir.path(), 2, "two");
        lists_fail.store(false, Ordering::SeqCst);
        scripts.notice();
        pump_until(&rig.app, "the valid folder applied", || {
            status_generation(dir.path()) == Some(2)
                && status(dir.path())["profiles"][&profile_name(&rig.app)]["disabled"]
                    == json!(true)
        });
        assert!(!*enabled.lock(), "the copy ends disabled");
        assert!(scripts.shared.inner.lock().keep_disabled.is_empty());
        scripts.stop();
    }

    #[test]
    fn turning_control_back_on_checks_the_live_copy_before_reusing_a_result() {
        let dir = tempfile::tempdir().unwrap();
        let rig = rig(dir.path(), true);
        write_generation(dir.path(), 1, "one");
        let scripts = UserScripts::start_with_options(&rig.app, dir.path().to_path_buf(), FAST);
        pump_until(&rig.app, "generation 1", || {
            status(dir.path())["profiles"][&profile_name(&rig.app)]["ok"] == json!(true)
        });
        pump_until(&rig.app, "settled", || settled(&scripts));
        let control = |on: bool| {
            rig.app
                .dispatch_action(ardia_state::Action::UpdateSettings {
                    patch: ardia_state::settings::SettingsPatch::new().set("cliControl", on),
                    from_sync: false,
                })
                .unwrap();
            scripts.sync();
        };
        control(false);
        let path = extension_path_string(dir.path());
        rig.engine
            .set_service_handler("ac_extensions_list", move |_, _| {
                Ok(json!({ "extensions": [{
                    "id": "scripts-ext-id",
                    "path": path,
                    "enabled": false,
                    "state": "DISABLED",
                    "blockedByPolicy": false,
                    "errors": []
                }] }))
            });
        control(true);
        pump_until(&rig.app, "the disabled copy reported", || {
            status(dir.path())["profiles"][&profile_name(&rig.app)]["disabled"] == json!(true)
        });
        assert_eq!(rig.installs.load(Ordering::SeqCst), 1);
        scripts.stop();
    }

    #[test]
    fn an_older_status_file_with_the_same_generation_is_rewritten() {
        let dir = tempfile::tempdir().unwrap();
        let rig = rig(dir.path(), true);
        write_generation(dir.path(), 1, "one");
        let scripts = UserScripts::start_with_options(&rig.app, dir.path().to_path_buf(), FAST);
        pump_until(&rig.app, "generation 1", || {
            status(dir.path())["profiles"][&profile_name(&rig.app)]["ok"] == json!(true)
        });
        pump_until(&rig.app, "settled", || settled(&scripts));
        let current = read_status(dir.path()).unwrap();
        let stale = r#"{"version":1,"generation":1,"profiles":{}}"#;
        std::fs::write(scripts_dir(dir.path()).join(STATUS_FILE), stale).unwrap();
        scripts.notice();
        pump_until(&rig.app, "the status rewritten", || {
            read_status(dir.path()).as_deref() == Some(current.as_str())
        });
        scripts.stop();
    }

    #[test]
    fn a_wake_reports_a_copy_the_user_disabled_without_reinstalling_it() {
        let dir = tempfile::tempdir().unwrap();
        let rig = rig(dir.path(), true);
        write_generation(dir.path(), 1, "one");
        let scripts = UserScripts::start_with_options(&rig.app, dir.path().to_path_buf(), FAST);
        pump_until(&rig.app, "generation 1", || {
            status(dir.path())["profiles"][&profile_name(&rig.app)]["ok"] == json!(true)
        });
        pump_until(&rig.app, "settled", || settled(&scripts));
        let path = extension_path_string(dir.path());
        rig.engine
            .set_service_handler("ac_extensions_list", move |_, _| {
                Ok(json!({ "extensions": [{
                    "id": "scripts-ext-id",
                    "path": path,
                    "enabled": false,
                    "state": "DISABLED",
                    "blockedByPolicy": false,
                    "errors": []
                }] }))
            });
        scripts.wake();
        pump_until(&rig.app, "the disabled copy reported", || {
            status(dir.path())["profiles"][&profile_name(&rig.app)]["disabled"] == json!(true)
        });
        assert_eq!(rig.installs.load(Ordering::SeqCst), 1);
        scripts.stop();
    }

    #[cfg(unix)]
    #[test]
    fn an_unfinished_install_report_that_fails_to_write_is_retried() {
        let dir = tempfile::tempdir().unwrap();
        let rig = rig(dir.path(), true);
        write_generation(dir.path(), 1, "one");
        std::fs::write(scripts_dir(dir.path()).join(GENERATION_FILE), "2\n").unwrap();
        let blocker = scripts_dir(dir.path()).join(STATUS_FILE);
        std::fs::create_dir_all(&blocker).unwrap();
        let scripts = UserScripts::start_with_options(
            &rig.app,
            dir.path().to_path_buf(),
            Options {
                first_retry: Duration::from_millis(50),
                max_retry: Duration::from_millis(200),
                watch_folder: false,
            },
        );
        pump_until(&rig.app, "the first failed write", || {
            scripts.shared.inner.lock().status_failures >= 1
        });
        std::fs::remove_dir(&blocker).unwrap();
        pump_until(&rig.app, "the unfinished install reported", || {
            status(dir.path())["profiles"][&profile_name(&rig.app)]["error"]
                .as_str()
                .is_some_and(|e| e.contains("didn't finish"))
        });
        scripts.stop();
    }

    #[cfg(unix)]
    #[test]
    fn a_scripts_folder_replaced_during_a_pass_is_reconciled_in_its_new_place() {
        let dir = tempfile::tempdir().unwrap();
        let rig = rig(dir.path(), true);
        write_generation(dir.path(), 1, "one");
        let scripts = UserScripts::start_with_options(&rig.app, dir.path().to_path_buf(), FAST);
        let data = dir.path().to_path_buf();
        let fired = Arc::new(AtomicUsize::new(0));
        {
            let fired = Arc::clone(&fired);
            *scripts.shared.before_publish.lock() = Some(Box::new(move || {
                if fired.fetch_add(1, Ordering::SeqCst) == 0 {
                    std::fs::rename(scripts_dir(&data), data.join("Scripts-old")).unwrap();
                    write_generation(&data, 2, "two");
                }
            }));
        }
        pump_until(&rig.app, "generation 2 in the new folder", || {
            status_generation(dir.path()) == Some(2)
        });
        assert!(
            std::fs::symlink_metadata(dir.path().join("Scripts-old").join(STATUS_FILE)).is_err()
        );
        scripts.stop();
    }

    #[test]
    fn stopping_leaves_watcher_teardown_to_the_worker() {
        let dir = tempfile::tempdir().unwrap();
        let rig = rig(dir.path(), true);
        let scripts = UserScripts::start_with_options(
            &rig.app,
            dir.path().to_path_buf(),
            Options {
                watch_folder: true,
                ..FAST
            },
        );
        pump_until(&rig.app, "the first live stream", || {
            scripts.shared.inner.lock().stream_live
        });
        let watcher = scripts.watcher.clone();
        scripts.stop();
        pump_until(&rig.app, "the worker to drop the watcher", || {
            watcher.upgrade().is_none()
        });
    }

    #[test]
    fn a_disabled_copy_is_disabled_again_even_when_the_list_after_install_fails() {
        let dir = tempfile::tempdir().unwrap();
        let rig = rig(dir.path(), true);
        write_generation(dir.path(), 1, "one");
        let (installs, _reloads, disables, _enabled) =
            disabled_engine(&rig, extension_path_string(dir.path()), true);
        let lists = Arc::new(AtomicUsize::new(0));
        {
            let lists = Arc::clone(&lists);
            let path = extension_path_string(dir.path());
            rig.engine
                .set_service_handler("ac_extensions_list", move |_, _| {
                    if lists.fetch_add(1, Ordering::SeqCst) == 0 {
                        Ok(json!({ "extensions": [{
                            "id": "scripts-ext-id",
                            "path": path,
                            "enabled": false,
                            "state": "DISABLED",
                            "blockedByPolicy": false,
                            "errors": []
                        }] }))
                    } else {
                        Err(ardia_engine::EngineError::failed("the profile is busy"))
                    }
                });
        }
        let scripts = UserScripts::start_with_options(&rig.app, dir.path().to_path_buf(), FAST);
        pump_until(&rig.app, "the list error", || {
            status(dir.path())["profiles"][&profile_name(&rig.app)]["error"]
                .as_str()
                .is_some_and(|e| e.contains("busy"))
        });
        assert_eq!(installs.load(Ordering::SeqCst), 1);
        assert_eq!(disables.load(Ordering::SeqCst), 1);
        {
            let inner = scripts.shared.inner.lock();
            assert!(inner.applied.is_empty());
            assert_eq!(
                inner.keep_disabled.len(),
                1,
                "an unconfirmed disable keeps the user's choice"
            );
        }
        scripts.stop();
    }

    #[cfg(unix)]
    #[test]
    fn failed_status_writes_do_not_refill_the_retry_budget() {
        let dir = tempfile::tempdir().unwrap();
        let rig = rig(dir.path(), true);
        write_generation(dir.path(), 1, "one");
        std::fs::create_dir_all(scripts_dir(dir.path()).join(STATUS_FILE)).unwrap();
        let scripts = UserScripts::start_with_options(
            &rig.app,
            dir.path().to_path_buf(),
            Options {
                first_retry: Duration::from_millis(1),
                max_retry: Duration::from_millis(1),
                watch_folder: false,
            },
        );
        let held: Arc<Mutex<Option<std::fs::File>>> = Arc::new(Mutex::new(None));
        let turns = Arc::new(AtomicUsize::new(0));
        {
            let held = Arc::clone(&held);
            let turns = Arc::clone(&turns);
            let data = dir.path().to_path_buf();
            *scripts.shared.before_snapshot.lock() = Some(Box::new(move || {
                let mut slot = held.lock();
                if turns.fetch_add(1, Ordering::SeqCst).is_multiple_of(2) {
                    *slot = Some(hold_writer_lock(&data));
                } else {
                    slot.take();
                }
            }));
        }
        pump_until(&rig.app, "the shared budget to run out", || {
            let inner = scripts.shared.inner.lock();
            !inner.in_pass
                && inner.status_failures >= STATUS_WRITE_RETRIES
                && inner.retry.is_some_and(|retry| retry.at.is_none())
        });
        pump_for(&rig.app, Duration::from_millis(100));
        let spent = passes(&scripts);
        assert!(spent <= 2 * u64::from(STATUS_WRITE_RETRIES) + 3, "{spent}");
        pump_for(&rig.app, Duration::from_millis(100));
        assert_eq!(passes(&scripts), spent);
        scripts.stop();
    }

    #[cfg(unix)]
    #[test]
    fn a_system_wake_runs_one_pass_without_refilling_the_retry_budget() {
        let dir = tempfile::tempdir().unwrap();
        let rig = rig(dir.path(), true);
        write_generation(dir.path(), 1, "one");
        let lock = hold_writer_lock(dir.path());
        let scripts = UserScripts::start_with_options(
            &rig.app,
            dir.path().to_path_buf(),
            Options {
                first_retry: Duration::from_millis(1),
                max_retry: Duration::from_millis(1),
                watch_folder: false,
            },
        );
        pump_until(&rig.app, "busy retries to run out", || {
            let inner = scripts.shared.inner.lock();
            !inner.in_pass
                && inner
                    .retry
                    .is_some_and(|retry| retry.at.is_none() && retry.attempts > BUSY_RETRIES)
        });
        let spent = passes(&scripts);
        scripts.wake();
        pump_until(&rig.app, "the wake pass", || {
            let inner = scripts.shared.inner.lock();
            inner.passes > spent && !inner.in_pass && !inner.dirty
        });
        pump_for(&rig.app, Duration::from_millis(100));
        assert_eq!(passes(&scripts), spent + 1);
        drop(lock);
        scripts.wake();
        pump_until(&rig.app, "generation 1 after the lock clears", || {
            status_generation(dir.path()) == Some(1)
        });
        scripts.stop();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_rearm_that_fails_while_a_stream_was_live_retries_before_any_pass() {
        let dir = tempfile::tempdir().unwrap();
        let rig = rig(dir.path(), true);
        write_generation(dir.path(), 1, "one");
        let scripts = UserScripts::start_with_options(
            &rig.app,
            dir.path().to_path_buf(),
            Options {
                watch_folder: true,
                ..FAST
            },
        );
        pump_until(&rig.app, "the first live pass", || {
            let inner = scripts.shared.inner.lock();
            inner.stream_live && inner.passes > 0 && !inner.in_pass && !inner.dirty
        });
        let starts = scripts.shared.inner.lock().watch_starts;
        scripts
            .watcher
            .upgrade()
            .expect("the worker holds the watcher")
            .refuse_restarts(2);
        scripts.wake();
        pump_until(&rig.app, "the stream to come back", || {
            let inner = scripts.shared.inner.lock();
            inner.watch_starts >= starts + 2 && inner.stream_live && inner.watch_active
        });
        let inner = scripts.shared.inner.lock();
        assert_eq!(inner.watch_starts, starts + 2);
        assert_eq!(inner.passes_before_stream, 0);
        drop(inner);
        scripts.stop();
    }

    #[cfg(unix)]
    #[test]
    fn writer_contention_at_publish_time_stops_at_the_retry_bound() {
        let dir = tempfile::tempdir().unwrap();
        let rig = rig(dir.path(), true);
        write_generation(dir.path(), 1, "one");
        let scripts = UserScripts::start_with_options(
            &rig.app,
            dir.path().to_path_buf(),
            Options {
                first_retry: Duration::from_millis(1),
                max_retry: Duration::from_millis(1),
                watch_folder: false,
            },
        );
        let held: Arc<Mutex<Option<std::fs::File>>> = Arc::new(Mutex::new(None));
        {
            let held = Arc::clone(&held);
            *scripts.shared.before_snapshot.lock() = Some(Box::new(move || {
                held.lock().take();
            }));
        }
        {
            let held = Arc::clone(&held);
            let data = dir.path().to_path_buf();
            *scripts.shared.before_publish.lock() = Some(Box::new(move || {
                *held.lock() = Some(hold_writer_lock(&data));
            }));
        }
        pump_until(&rig.app, "publish retries to run out", || {
            scripts
                .shared
                .inner
                .lock()
                .retry
                .is_some_and(|retry| retry.at.is_none() && retry.attempts > BUSY_RETRIES)
        });
        let spent = passes(&scripts);
        assert!(spent <= u64::from(BUSY_RETRIES) + 2, "{spent}");
        pump_for(&rig.app, Duration::from_millis(100));
        assert_eq!(passes(&scripts), spent);
        assert_eq!(read_status(dir.path()), None);
        scripts.stop();
    }

    #[cfg(unix)]
    #[test]
    fn the_path_tree_takes_a_real_shared_lock_that_a_writer_blocks() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(scripts_dir(dir.path())).unwrap();
        let tree = path_tree::Dir::open(&scripts_dir(dir.path())).unwrap();
        let reader = tree.lock_shared(LOCK_FILE).unwrap().expect("free");
        let second = tree.lock_shared(LOCK_FILE).unwrap().expect("shared");
        drop((reader, second));
        let writer = hold_writer_lock(dir.path());
        assert!(tree.lock_shared(LOCK_FILE).unwrap().is_none());
        drop(writer);
        assert!(tree.lock_shared(LOCK_FILE).unwrap().is_some());
        std::os::unix::fs::symlink(
            dir.path().join("elsewhere"),
            scripts_dir(dir.path()).join("linked.lock"),
        )
        .unwrap();
        assert!(tree.lock_shared("linked.lock").is_err());
    }

    #[test]
    fn a_watcher_that_fails_to_start_is_retried_before_any_pass_and_then_armed() {
        let dir = tempfile::tempdir().unwrap();
        let rig = rig(dir.path(), true);
        let scripts = UserScripts::start_with_options(
            &rig.app,
            dir.path().to_path_buf(),
            Options {
                watch_folder: true,
                ..FAST
            },
        );
        pump_until(&rig.app, "the first live stream", || {
            let inner = scripts.shared.inner.lock();
            inner.stream_live && inner.passes > 0 && !inner.in_pass
        });
        let (starts, passes_before) = {
            let mut inner = scripts.shared.inner.lock();
            inner.stream_live = false;
            (inner.watch_starts, inner.passes)
        };
        scripts
            .shared
            .refuse_streams
            .store(2, std::sync::atomic::Ordering::Release);
        scripts.wake();
        pump_until(&rig.app, "the stream to come back", || {
            let inner = scripts.shared.inner.lock();
            inner.stream_live && inner.watch_active
        });
        let inner = scripts.shared.inner.lock();
        assert_eq!(inner.watch_starts, starts + 3);
        assert_eq!(inner.passes_before_stream, 0);
        assert!(inner.passes >= passes_before);
        drop(inner);
        scripts.stop();
    }

    #[test]
    fn a_watcher_that_never_starts_stops_retrying_and_still_reconciles() {
        let dir = tempfile::tempdir().unwrap();
        let rig = rig(dir.path(), true);
        write_generation(dir.path(), 1, "one");
        let scripts = UserScripts::start_with_options(
            &rig.app,
            dir.path().to_path_buf(),
            Options {
                watch_folder: true,
                ..FAST
            },
        );
        pump_until(&rig.app, "the first live stream", || {
            scripts.shared.inner.lock().stream_live
        });
        let starts = {
            let mut inner = scripts.shared.inner.lock();
            inner.stream_live = false;
            inner.watch_starts
        };
        scripts
            .shared
            .refuse_streams
            .store(1_000, std::sync::atomic::Ordering::Release);
        scripts.wake();
        pump_until(&rig.app, "degraded but armed", || {
            let inner = scripts.shared.inner.lock();
            inner.watch_active && !inner.stream_live && !inner.dirty && !inner.in_pass
        });
        pump_for(&rig.app, Duration::from_millis(150));
        let inner = scripts.shared.inner.lock();
        assert_eq!(inner.watch_starts, starts + u64::from(WATCH_ATTEMPTS));
        assert!(inner.watch_retry_at.is_none());
        drop(inner);
        assert_eq!(status_generation(dir.path()), Some(1));
        scripts.stop();
    }

    #[cfg(unix)]
    #[test]
    fn alternating_busy_and_unfinished_states_share_one_retry_budget() {
        let dir = tempfile::tempdir().unwrap();
        let rig = rig(dir.path(), true);
        write_generation(dir.path(), 1, "one");
        std::fs::write(scripts_dir(dir.path()).join(GENERATION_FILE), "2\n").unwrap();
        let scripts = UserScripts::start_with_options(
            &rig.app,
            dir.path().to_path_buf(),
            Options {
                first_retry: Duration::from_millis(1),
                max_retry: Duration::from_millis(1),
                watch_folder: false,
            },
        );
        let held: Arc<Mutex<Option<std::fs::File>>> = Arc::new(Mutex::new(None));
        let turns = Arc::new(AtomicUsize::new(0));
        {
            let held = Arc::clone(&held);
            let turns = Arc::clone(&turns);
            let data = dir.path().to_path_buf();
            *scripts.shared.before_snapshot.lock() = Some(Box::new(move || {
                let mut slot = held.lock();
                if turns.fetch_add(1, Ordering::SeqCst).is_multiple_of(2) {
                    *slot = Some(hold_writer_lock(&data));
                } else {
                    slot.take();
                }
            }));
        }
        pump_until(&rig.app, "the shared budget to run out", || {
            let inner = scripts.shared.inner.lock();
            !inner.in_pass
                && !inner.dirty
                && inner.retry.is_none_or(|retry| retry.at.is_none())
                && inner.passes > 2
        });
        pump_for(&rig.app, Duration::from_millis(100));
        let spent = passes(&scripts);
        assert!(spent <= u64::from(PENDING_RETRIES) + 3, "{spent}");
        pump_for(&rig.app, Duration::from_millis(100));
        assert_eq!(passes(&scripts), spent);
        scripts.stop();
    }

    #[test]
    fn dropping_the_controller_without_stop_ends_the_worker_even_while_control_is_off() {
        let dir = tempfile::tempdir().unwrap();
        let rig = rig(dir.path(), false);
        let scripts = UserScripts::start_with_options(&rig.app, dir.path().to_path_buf(), FAST);
        let shared = Arc::downgrade(&scripts.shared);
        drop(scripts);
        pump_until(&rig.app, "worker exit", || shared.upgrade().is_none());
    }

    #[test]
    fn queued_engine_work_is_skipped_after_the_controller_stops() {
        let dir = tempfile::tempdir().unwrap();
        let rig = rig(dir.path(), true);
        write_generation(dir.path(), 1, "one");
        let baseline = rig.app.queued_jobs();
        let scripts = UserScripts::start_with_options(&rig.app, dir.path().to_path_buf(), FAST);
        let deadline = Instant::now() + Duration::from_secs(10);
        while scripts.shared.inner.lock().request == 0 || rig.app.queued_jobs() <= baseline {
            assert!(Instant::now() < deadline, "the engine job was never queued");
            std::thread::sleep(Duration::from_millis(2));
        }
        let shared = Arc::downgrade(&scripts.shared);
        drop(scripts);
        pump_until(&rig.app, "worker exit", || shared.upgrade().is_none());
        pump_for(&rig.app, Duration::from_millis(50));
        assert_eq!(rig.installs.load(Ordering::SeqCst), 0);
        assert_eq!(read_status(dir.path()), None);
    }
}
