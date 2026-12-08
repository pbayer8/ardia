use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

use crate::sync_engine::store::durable::Durable;

pub const ADOPTED_FILE: &str = "gpui-adopted.json";
pub const BACKUPS_DIR: &str = "Backups";
pub const BACKUP_PREFIX: &str = "react-native-";
pub const ENGINE_DIR: &str = "Chromium";
pub const ENGINE_LOCK: &str = "Chromium/SingletonLock";
pub const ENGINE_FILES: &[&str] = &["Preferences", "Secure Preferences"];
pub const ENGINE_ROOT_FILES: &[&str] = &["Local State", "Last Version"];
pub const APP_EXECUTABLES: &[&str] = &["Ardia", "ardia", "Netnyahoo"];
pub const ADOPTIONS: &str = "gpui_adoptions";
pub const ADOPTION_FAILURES: &str = "gpui_adoption_failures";
pub const BESIDE_REFUSALS: &str = "gpui_refused_beside_running_app";
pub const MANIFEST_FILE: &str = "session-files.json";
pub const MANIFEST_VERSION: u64 = 2;
pub const TEST_ENGINE_GATE_ENV: &str = "ARDIA_TEST_ENGINE_GATE";
pub const TEST_ENGINE_GATE_LIMIT: std::time::Duration = std::time::Duration::from_secs(120);
pub const TEST_ADOPT_ENV: &str = "ARDIA_TEST_ADOPT";
pub const PARTIAL_PREFIX: &str = ".partial-";
pub const REUSES: &str = "gpui_adoption_reuses";
pub const MAX_SMALL_DOC: u64 = 1024 * 1024;
pub const MAX_ENTRIES: usize = 4096;
pub const MAX_CANDIDATES: usize = 8;
pub const MAX_SCAN: usize = 16384;
pub const MAX_DOCUMENT: u64 = 250_000_000;
pub const MAX_BACKUP: u64 = 1_000_000_000;
pub const INCOMPLETE_READS: &str = "gpui_adoption_incomplete_reads";
pub const SKIPPED_BACKUPS: &str = "gpui_adoption_skipped";
pub const TEST_REFUSAL_ANSWER_ENV: &str = "ARDIA_TEST_REFUSAL_ANSWER";
pub const PENDING_VERSION: u64 = 1;
pub const PENDING_FIELDS: &[&str] = &[
    ADOPTIONS,
    REUSES,
    ADOPTION_FAILURES,
    INCOMPLETE_READS,
    SKIPPED_BACKUPS,
    BESIDE_REFUSALS,
    ENGINE_REFUSALS,
    FOREIGN_REFUSALS,
    crate::webui_import::IMPORTS,
    crate::webui_import::IMPORT_FAILURES,
];
pub const MAX_PENDING: u64 = 10_000;
pub const MAX_ASKS: usize = 32;
pub const LIMITS: Limits = Limits {
    document: MAX_DOCUMENT,
    total: MAX_BACKUP,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub document: u64,
    pub total: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reason {
    TooLarge {
        path: PathBuf,
        size: u64,
        limit: u64,
        whole_copy: bool,
    },
    Grew {
        path: PathBuf,
        limit: u64,
    },
    TooMany {
        folder: PathBuf,
        limit: usize,
    },
    Unreadable {
        path: PathBuf,
        problem: String,
    },
    NotSaved {
        problem: String,
    },
}

fn shown_size(bytes: u64) -> String {
    let (value, unit) = match bytes {
        0..1_000 => return format!("{bytes} bytes"),
        1_000..1_000_000 => (bytes as f64 / 1e3, "KB"),
        1_000_000..1_000_000_000 => (bytes as f64 / 1e6, "MB"),
        _ => (bytes as f64 / 1e9, "GB"),
    };
    let rounded = format!("{value:.1}");
    let rounded = rounded.strip_suffix(".0").unwrap_or(&rounded);
    format!("{rounded} {unit}")
}

fn quoted(path: &Path) -> String {
    format!("\u{201C}{}\u{201D}", path.display())
}

impl Reason {
    pub fn incomplete_read(&self) -> bool {
        !matches!(self, Reason::NotSaved { .. })
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Reason::TooLarge {
                whole_copy: false, ..
            } => "document_too_large",
            Reason::TooLarge { .. } => "copy_too_large",
            Reason::Grew { .. } => "document_grew",
            Reason::TooMany { .. } => "too_many_entries",
            Reason::Unreadable { .. } => "unreadable",
            Reason::NotSaved { .. } => "not_saved",
        }
    }

    pub fn plain(&self) -> String {
        match self {
            Reason::TooLarge {
                path,
                size,
                limit,
                whole_copy: false,
            } => format!(
                "{} is {}, larger than the {} Ardia can copy from one file.",
                quoted(path),
                shown_size(*size),
                shown_size(*limit)
            ),
            Reason::TooLarge { path, limit, .. } => format!(
                "Your tabs and settings take up more than the {} Ardia can copy. It reached that limit at {}.",
                shown_size(*limit),
                quoted(path)
            ),
            Reason::Grew { path, limit } => format!(
                "{} kept growing while Ardia copied it, past the {} Ardia can copy from one file.",
                quoted(path),
                shown_size(*limit)
            ),
            Reason::TooMany { folder, limit } => format!(
                "{} holds more than {limit} items, too many for Ardia to look through.",
                quoted(folder)
            ),
            Reason::Unreadable { path, problem } => {
                format!("Ardia couldn't read {}: {problem}.", quoted(path))
            }
            Reason::NotSaved { problem } => format!(
                "Ardia couldn't save the copy: {problem}. Check that your disk has free space."
            ),
        }
    }
}

impl std::fmt::Display for Reason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.plain())
    }
}

#[derive(Debug)]
struct Incomplete(Reason);

impl std::fmt::Display for Incomplete {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl std::error::Error for Incomplete {}

fn incomplete(reason: Reason) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, Incomplete(reason))
}

fn reason_of(problem: &std::io::Error) -> Option<Reason> {
    problem
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<Incomplete>())
        .map(|inner| inner.0.clone())
}

fn storage_problem(problem: &std::io::Error) -> bool {
    matches!(
        problem.kind(),
        std::io::ErrorKind::StorageFull
            | std::io::ErrorKind::QuotaExceeded
            | std::io::ErrorKind::ReadOnlyFilesystem
            | std::io::ErrorKind::FileTooLarge
    )
}

fn read_problem(problem: std::io::Error, path: &Path) -> std::io::Error {
    if reason_of(&problem).is_some() || storage_problem(&problem) {
        return problem;
    }
    incomplete(Reason::Unreadable {
        path: path.to_path_buf(),
        problem: problem.to_string(),
    })
}

fn reason_for(problem: &std::io::Error) -> Reason {
    reason_of(problem).unwrap_or_else(|| Reason::NotSaved {
        problem: problem.to_string(),
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub data_dir: PathBuf,
    pub reason: Reason,
    pub cleanup: Option<String>,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.reason.kind(), self.reason.plain())?;
        if let Some(cleanup) = &self.cleanup {
            write!(f, " (cleaning up after it also failed: {cleanup})")?;
        }
        Ok(())
    }
}

static STARTUP_DATA_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
static DELIVERING: std::sync::OnceLock<()> = std::sync::OnceLock::new();

struct Charged<'a, R> {
    inner: R,
    used: &'a mut u64,
}

impl<R: std::io::Read> std::io::Read for Charged<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let read = self.inner.read(buf)?;
        *self.used += read as u64;
        Ok(read)
    }
}

struct Budget {
    limits: Limits,
    used: u64,
}

impl Budget {
    fn new(limits: Limits) -> Self {
        Budget { limits, used: 0 }
    }

    fn allowance(&self) -> u64 {
        self.limits
            .document
            .min(self.limits.total.saturating_sub(self.used))
    }

    fn stream(
        &mut self,
        root: &Path,
        relative: &str,
        sink: &mut dyn std::io::Write,
    ) -> std::io::Result<u64> {
        let path = root.join(relative);
        let (file, declared) =
            open_regular(root, relative).map_err(|problem| read_problem(problem, &path))?;
        self.stream_open(file, declared, &path, sink)
    }

    fn stream_open(
        &mut self,
        mut file: std::fs::File,
        declared: u64,
        path: &Path,
        sink: &mut dyn std::io::Write,
    ) -> std::io::Result<u64> {
        use std::io::Read;
        let allowance = self.allowance();
        let total = self.limits.total;
        let whole_copy = allowance < self.limits.document;
        if declared > allowance {
            return Err(incomplete(Reason::TooLarge {
                path: path.to_path_buf(),
                size: declared,
                limit: if whole_copy { total } else { allowance },
                whole_copy,
            }));
        }
        let mut charged = Charged {
            inner: &mut file,
            used: &mut self.used,
        };
        let copied = std::io::copy(&mut (&mut charged).take(allowance), sink)
            .map_err(|problem| read_problem(problem, path))?;
        if copied == allowance
            && charged
                .read(&mut [0u8; 1])
                .map_err(|problem| read_problem(problem, path))?
                > 0
        {
            return Err(incomplete(if whole_copy {
                Reason::TooLarge {
                    path: path.to_path_buf(),
                    size: copied + 1,
                    limit: total,
                    whole_copy,
                }
            } else {
                Reason::Grew {
                    path: path.to_path_buf(),
                    limit: allowance,
                }
            }));
        }
        Ok(copied)
    }
}

fn scan(dir: &Path) -> std::io::Result<impl Iterator<Item = std::io::Result<std::fs::DirEntry>>> {
    scan_up_to(dir, MAX_SCAN)
}

fn scan_up_to(
    dir: &Path,
    limit: usize,
) -> std::io::Result<impl Iterator<Item = std::io::Result<std::fs::DirEntry>>> {
    let mut entries = std::fs::read_dir(dir)?;
    let mut seen = 0usize;
    let mut over = false;
    let dir = dir.to_path_buf();
    Ok(std::iter::from_fn(move || {
        if over {
            return None;
        }
        let next = entries.next()?;
        seen += 1;
        if seen > limit {
            over = true;
            return Some(Err(incomplete(Reason::TooMany {
                folder: dir.clone(),
                limit,
            })));
        }
        Some(next)
    }))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Adoption {
    stamp: u128,
    unreadable: Option<Reason>,
    startup: Startup,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Startup {
    pub cache: Option<PathBuf>,
}

impl Startup {
    pub fn from_env(env: &dyn Fn(&str) -> Option<String>) -> Startup {
        Startup {
            cache: cache_root(env),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Adopted {
    pub backup: PathBuf,
    pub files: usize,
    pub reused: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Prepared {
    Scratch,
    Fresh,
    Needed(Adoption),
    AlreadyAdopted,
    OtherAppRunning { pid: u32 },
}

pub fn adopts(scratch: bool, test_hooks: bool, env: &dyn Fn(&str) -> Option<String>) -> bool {
    !scratch || (test_hooks && env(TEST_ADOPT_ENV).as_deref() == Some("1"))
}

pub fn test_engine_gate(test_hooks: bool, env: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    test_hooks
        .then(|| env(TEST_ENGINE_GATE_ENV))
        .flatten()
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
}

pub fn wait_for_test_gate(config: &crate::cli::LaunchConfig) {
    let test_hooks = crate::cli::test_hooks_allowed(config.scratch);
    let Some(gate) = test_engine_gate(test_hooks, &|name| std::env::var(name).ok()) else {
        return;
    };
    log::info!("waiting for {} before the engine starts", gate.display());
    let deadline = std::time::Instant::now() + TEST_ENGINE_GATE_LIMIT;
    while std::time::Instant::now() < deadline && !gate.exists() {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

pub fn other_app_holding(data_dir: &Path) -> Option<u32> {
    let _ = STARTUP_DATA_DIR.set(data_dir.to_path_buf());
    deliver_startup_counts(data_dir);
    engine_lock_holder(data_dir)
}

pub fn prepare(data_dir: &Path, adopts: bool) -> Prepared {
    if let Some(pid) = engine_lock_holder(data_dir) {
        return Prepared::OtherAppRunning { pid };
    }
    decide(data_dir, adopts)
}

pub fn decide(data_dir: &Path, adopts: bool) -> Prepared {
    decide_with(
        data_dir,
        adopts,
        Startup::from_env(&|name| std::env::var(name).ok()),
    )
}

pub fn decide_with(data_dir: &Path, adopts: bool, startup: Startup) -> Prepared {
    if !adopts {
        return Prepared::Scratch;
    }
    if adopted(data_dir) || crate::webui_import::has_valid_marker(data_dir) {
        return Prepared::AlreadyAdopted;
    }
    let unreadable = match holds_a_session(data_dir) {
        Ok(false) => return Prepared::Fresh,
        Ok(true) => None,
        Err(problem) => Some(reason_of(&problem).unwrap_or_else(|| Reason::Unreadable {
            path: data_dir.to_path_buf(),
            problem: problem.to_string(),
        })),
    };
    Prepared::Needed(Adoption {
        stamp: now_ms(),
        unreadable,
        startup,
    })
}

pub fn holds_a_session(data_dir: &Path) -> std::io::Result<bool> {
    holds_a_session_within(data_dir, MAX_SCAN)
}

fn holds_a_session_within(data_dir: &Path, limit: usize) -> std::io::Result<bool> {
    if regular_file(&data_dir.join("session.json"))? {
        return Ok(true);
    }
    let entries = match scan_up_to(data_dir, limit) {
        Ok(entries) => entries,
        Err(problem) if problem.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(problem) => return Err(problem),
    };
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("session-backup-")
            && name.ends_with(".json")
            && entry.file_type()?.is_file()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn adopted(data_dir: &Path) -> bool {
    let Ok(bytes) = read_regular(data_dir, ADOPTED_FILE) else {
        return false;
    };
    let Ok(marker) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return false;
    };
    let Some(relative) = marker["backup"].as_str().filter(|relative| {
        relative.starts_with(&format!("{BACKUPS_DIR}/"))
            && relative.split('/').count() == 2
            && !relative
                .split('/')
                .any(|part| part == ".." || part == "." || part.is_empty())
    }) else {
        return false;
    };
    let (Some(files), Some(manifest_sha)) =
        (marker["files"].as_u64(), marker["manifestSha256"].as_str())
    else {
        return false;
    };
    let manifest = format!("{relative}/{MANIFEST_FILE}");
    read_regular(data_dir, &manifest)
        .is_ok_and(|bytes| hex(&Sha256::digest(&bytes)) == manifest_sha)
        && backup_listing(&data_dir.join(relative)).is_some_and(|count| count as u64 == files)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn real_dir(path: &Path) -> std::io::Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => Ok(meta.file_type().is_dir()),
        Err(problem) if problem.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(problem) => Err(problem),
    }
}

pub(crate) fn regular_file(path: &Path) -> std::io::Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => Ok(meta.file_type().is_file()),
        Err(problem) if problem.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(problem) => Err(problem),
    }
}

fn not_regular(path: &Path) -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        format!("{} isn't a regular file inside its folder", path.display()),
    )
}

pub(crate) fn open_regular(root: &Path, relative: &str) -> std::io::Result<(std::fs::File, u64)> {
    let parts: Vec<&str> = relative.split('/').collect();
    let mut at = root.to_path_buf();
    for part in &parts[..parts.len() - 1] {
        at.push(part);
        if !real_dir(&at)? {
            return Err(not_regular(&root.join(relative)));
        }
    }
    let path = root.join(relative);
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg_attr(not(unix), allow(clippy::map_identity))]
    let file = options.open(&path).map_err(|problem| {
        #[cfg(unix)]
        if problem.raw_os_error() == Some(libc::ELOOP) {
            return not_regular(&path);
        }
        problem
    })?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(not_regular(&path));
    }
    Ok((file, meta.len()))
}

pub(crate) fn read_regular(root: &Path, relative: &str) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let (file, declared) = open_regular(root, relative)?;
    let mut bytes = Vec::new();
    if declared <= MAX_SMALL_DOC {
        file.take(MAX_SMALL_DOC + 1).read_to_end(&mut bytes)?;
    }
    if declared > MAX_SMALL_DOC || bytes.len() as u64 > MAX_SMALL_DOC {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "{} is over {MAX_SMALL_DOC} bytes",
                root.join(relative).display()
            ),
        ));
    }
    Ok(bytes)
}

fn digest_regular(
    root: &Path,
    relative: &str,
    budget: &mut Budget,
) -> std::io::Result<(u64, String)> {
    let mut hasher = Sha256::new();
    let size = budget.stream(root, relative, &mut hasher)?;
    Ok((size, hex(&hasher.finalize())))
}

pub fn backup_is_whole(backup: &Path) -> bool {
    backup_listing(backup).is_some()
}

fn backup_listing(backup: &Path) -> Option<usize> {
    manifest_of(backup).map(|(files, _)| files.len())
}

fn manifest_of(backup: &Path) -> Option<(Vec<Listed>, String)> {
    let (files, manifest_sha) = read_manifest(backup)?;
    payload_matches(backup, &files, &mut Budget::new(LIMITS)).then_some((files, manifest_sha))
}

fn payload_matches(backup: &Path, files: &[Listed], budget: &mut Budget) -> bool {
    files.iter().all(|file| {
        digest_regular(backup, &file.path, budget)
            .is_ok_and(|(found, hash)| found == file.size && hash == file.sha256)
    })
}

fn read_manifest(backup: &Path) -> Option<(Vec<Listed>, String)> {
    if !real_dir(backup).ok()? {
        return None;
    }
    let bytes = read_regular(backup, MANIFEST_FILE).ok()?;
    let manifest = serde_json::from_slice::<serde_json::Value>(&bytes).ok()?;
    if manifest["version"].as_u64() != Some(MANIFEST_VERSION) {
        return None;
    }
    let entries = manifest["files"].as_array()?;
    if entries.len() > MAX_ENTRIES {
        return None;
    }
    let mut seen = std::collections::HashSet::new();
    let mut files = Vec::with_capacity(entries.len());
    for file in entries {
        let (Some(path), Some(size), Some(sha)) = (
            file["path"].as_str(),
            file["size"].as_u64(),
            file["sha256"].as_str(),
        ) else {
            return None;
        };
        if path.is_empty()
            || path.starts_with('/')
            || path == MANIFEST_FILE
            || path
                .split('/')
                .any(|part| part == ".." || part == "." || part.is_empty())
            || !seen.insert(path.to_owned())
        {
            return None;
        }
        files.push(Listed {
            path: path.to_owned(),
            size,
            sha256: sha.to_owned(),
        });
    }
    (!files.is_empty()).then(|| (files, hex(&Sha256::digest(&bytes))))
}

fn kept_document(name: &str) -> bool {
    name != ADOPTED_FILE
        && !name.starts_with('.')
        && (name.ends_with(".json") || name.ends_with(".nns"))
}

fn engine_profiles(engine: &Path) -> std::io::Result<Vec<String>> {
    let mut profiles = Vec::new();
    for entry in scan(engine)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let shown = name.to_string_lossy().into_owned();
        if shown == "Default" || shown.starts_with("Profile ") {
            let Some(name) = name.to_str() else {
                return Err(std::io::Error::other(format!(
                    "an engine profile folder's name isn't UTF-8: {shown}"
                )));
            };
            profiles.push(name.to_owned());
        }
    }
    profiles.sort();
    Ok(profiles)
}

fn kept_sources(data_dir: &Path) -> std::io::Result<Vec<String>> {
    let mut sources = Vec::new();
    for entry in scan(data_dir).map_err(|problem| read_problem(problem, data_dir))? {
        let entry = entry.map_err(|problem| read_problem(problem, data_dir))?;
        let file = entry.file_name();
        let Some(file) = file.to_str() else {
            if kept_document(&file.to_string_lossy()) {
                return Err(std::io::Error::other(format!(
                    "a document's name isn't UTF-8: {}",
                    file.to_string_lossy()
                )));
            }
            continue;
        };
        if kept_document(file)
            && entry
                .file_type()
                .map_err(|problem| read_problem(problem, &entry.path()))?
                .is_file()
        {
            sources.push(file.to_owned());
        }
    }
    let engine = data_dir.join(ENGINE_DIR);
    if real_dir(&engine).map_err(|problem| read_problem(problem, &engine))? {
        for file in ENGINE_ROOT_FILES {
            let path = engine.join(file);
            if regular_file(&path).map_err(|problem| read_problem(problem, &path))? {
                sources.push(format!("{ENGINE_DIR}/{file}"));
            }
        }
        for profile in engine_profiles(&engine).map_err(|problem| read_problem(problem, &engine))? {
            for file in ENGINE_FILES {
                let path = engine.join(&profile).join(file);
                if regular_file(&path).map_err(|problem| read_problem(problem, &path))? {
                    sources.push(format!("{ENGINE_DIR}/{profile}/{file}"));
                }
            }
        }
    }
    if sources.len() > MAX_ENTRIES {
        return Err(std::io::Error::other(format!(
            "{} documents to keep, over the {MAX_ENTRIES} a backup holds",
            sources.len()
        )));
    }
    sources.sort();
    Ok(sources)
}

fn source_listing(
    data_dir: &Path,
    sources: &[String],
    limits: Limits,
) -> std::io::Result<Vec<Listed>> {
    let mut budget = Budget::new(limits);
    sources
        .iter()
        .map(|path| {
            digest_regular(data_dir, path, &mut budget).map(|(size, sha256)| Listed {
                path: path.clone(),
                size,
                sha256,
            })
        })
        .collect()
}

pub(crate) fn create_new(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW).mode(0o600);
    }
    options.open(path)
}

fn copy_into(
    fs: &dyn Durable,
    data_dir: &Path,
    partial: &Path,
    sources: &[String],
    limits: Limits,
) -> std::io::Result<(Vec<Listed>, String)> {
    let mut folders = std::collections::BTreeSet::new();
    let mut budget = Budget::new(limits);
    for path in sources {
        let to = partial.join(path);
        if let Some(parent) = to.parent()
            && parent != partial
        {
            std::fs::create_dir_all(parent)?;
            folders.insert(parent.to_path_buf());
        }
        let mut copy = create_new(&to)?;
        budget.stream(data_dir, path, &mut copy)?;
        drop(copy);
        fs.fsync(&to)?;
    }
    for folder in folders.iter().rev() {
        fs.fsync_dir(folder)?;
    }
    let listed = source_listing(partial, sources, limits)?;
    let entries: Vec<serde_json::Value> = listed
        .iter()
        .map(|file| serde_json::json!({ "path": file.path, "size": file.size, "sha256": file.sha256 }))
        .collect();
    let manifest = serde_json::to_vec_pretty(
        &serde_json::json!({ "version": MANIFEST_VERSION, "files": entries }),
    )?;
    if manifest.len() as u64 > MAX_SMALL_DOC || listed.len() > MAX_ENTRIES {
        return Err(std::io::Error::other(format!(
            "the backup's manifest would be {} bytes for {} files, over what a start reads back",
            manifest.len(),
            listed.len()
        )));
    }
    let manifest_sha = hex(&Sha256::digest(&manifest));
    {
        use std::io::Write;
        let mut file = create_new(&partial.join(MANIFEST_FILE))?;
        file.write_all(&manifest)?;
    }
    fs.fsync(&partial.join(MANIFEST_FILE))?;
    fs.fsync_dir(partial)?;
    Ok((listed, manifest_sha))
}

pub(crate) fn backups_folder(data_dir: &Path) -> std::io::Result<(PathBuf, bool)> {
    let backups = data_dir.join(BACKUPS_DIR);
    match std::fs::symlink_metadata(&backups) {
        Ok(meta) if meta.file_type().is_dir() => Ok((backups, false)),
        Ok(_) => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "{} isn't a folder of its own (a link or a file), so no backup goes there",
                backups.display()
            ),
        )),
        Err(problem) if problem.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir(&backups)?;
            Ok((backups, true))
        }
        Err(problem) => Err(problem),
    }
}

fn interrupted(name: &str) -> Option<&str> {
    let kept = name.strip_prefix(PARTIAL_PREFIX).unwrap_or(name);
    kept.starts_with(BACKUP_PREFIX).then_some(kept)
}

fn reusable(backups: &Path, now: &[Listed]) -> std::io::Result<Option<(PathBuf, String, String)>> {
    reusable_within(backups, now, &mut Budget::new(LIMITS))
}

fn reusable_within(
    backups: &Path,
    now: &[Listed],
    budget: &mut Budget,
) -> std::io::Result<Option<(PathBuf, String, String)>> {
    let mut candidates = Vec::new();
    for entry in scan(backups)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let name = entry.file_name();
        if let Some(kept) = name.to_str().and_then(interrupted) {
            candidates.push((entry.path(), kept.to_owned()));
        }
    }
    candidates.sort_by(|a, b| b.1.cmp(&a.1));
    for (path, kept) in candidates.into_iter().take(MAX_CANDIDATES) {
        if let Some((files, manifest_sha)) = read_manifest(&path)
            && files == now
            && payload_matches(&path, &files, budget)
        {
            return Ok(Some((path, kept, manifest_sha)));
        }
    }
    Ok(None)
}

fn clear_partials(backups: &Path) -> Result<(), String> {
    clear_partials_within(backups, MAX_SCAN)
}

fn clear_partials_within(backups: &Path, limit: usize) -> Result<(), String> {
    let mut problems = Vec::new();
    match scan_up_to(backups, limit) {
        Err(problem) => problems.push(format!("listing {}: {problem}", backups.display())),
        Ok(entries) => {
            for entry in entries {
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(problem) => {
                        problems.push(match reason_of(&problem) {
                            Some(Reason::TooMany { limit, .. }) => format!(
                                "stopped looking for partial copies in {} after {limit} entries, so any past those weren't checked",
                                backups.display()
                            ),
                            _ => format!("listing {}: {problem}", backups.display()),
                        });
                        continue;
                    }
                };
                if !entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(PARTIAL_PREFIX)
                {
                    continue;
                }
                let path = entry.path();
                let removed = match entry.file_type() {
                    Ok(kind) if kind.is_dir() => std::fs::remove_dir_all(&path),
                    Ok(_) => std::fs::remove_file(&path),
                    Err(problem) => Err(problem),
                };
                if let Err(problem) = removed
                    && problem.kind() != std::io::ErrorKind::NotFound
                {
                    problems.push(format!("removing {}: {problem}", path.display()));
                }
            }
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("; "))
    }
}

#[derive(Default)]
struct Made {
    backups: Option<PathBuf>,
    created_backups: bool,
    copies: Vec<PathBuf>,
    staging: Option<PathBuf>,
    marker: Option<PathBuf>,
}

impl Made {
    fn undo(&self, fs: &dyn Durable, data_dir: &Path) -> Result<(), String> {
        let mut problems = Vec::new();
        let mut note = |what: String, done: std::io::Result<()>| match done {
            Err(problem) if problem.kind() != std::io::ErrorKind::NotFound => {
                problems.push(format!("{what}: {problem}"));
            }
            _ => {}
        };
        if let Some(marker) = &self.marker {
            note(
                format!("removing {}", marker.display()),
                std::fs::remove_file(marker),
            );
        }
        if let Some(staging) = &self.staging {
            note(
                format!("removing {}", staging.display()),
                std::fs::remove_file(staging),
            );
        }
        for copy in &self.copies {
            note(
                format!("removing {}", copy.display()),
                std::fs::remove_dir_all(copy),
            );
        }
        let existing = data_dir.join(BACKUPS_DIR);
        let backups = match &self.backups {
            Some(backups) => Some(backups.clone()),
            None => match real_dir(&existing) {
                Ok(true) => Some(existing),
                Ok(false) => None,
                Err(problem) => {
                    note(format!("looking for {}", existing.display()), Err(problem));
                    None
                }
            },
        };
        if let Some(backups) = &backups {
            note(
                format!("clearing partial copies in {}", backups.display()),
                clear_partials(backups).map_err(std::io::Error::other),
            );
            if self.created_backups {
                note(
                    format!("removing {}", backups.display()),
                    std::fs::remove_dir(backups),
                );
            } else {
                note(
                    format!("syncing {}", backups.display()),
                    fs.fsync_dir(backups),
                );
            }
        }
        note(
            format!("syncing {}", data_dir.display()),
            fs.fsync_dir(data_dir),
        );
        if problems.is_empty() {
            Ok(())
        } else {
            Err(problems.join("; "))
        }
    }
}

fn write_marker(
    fs: &dyn Durable,
    data_dir: &Path,
    marker: &serde_json::Value,
    made: &mut Made,
) -> std::io::Result<()> {
    use std::io::Write;
    let staging = data_dir.join(format!(".{ADOPTED_FILE}.partial"));
    match std::fs::symlink_metadata(&staging) {
        Ok(meta) if meta.file_type().is_dir() => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("{} is a folder", staging.display()),
            ));
        }
        Ok(_) => std::fs::remove_file(&staging)?,
        Err(problem) if problem.kind() == std::io::ErrorKind::NotFound => {}
        Err(problem) => return Err(problem),
    }
    made.staging = Some(staging.clone());
    {
        let mut file = create_new(&staging)?;
        file.write_all(&serde_json::to_vec_pretty(marker)?)?;
    }
    fs.fsync(&staging)?;
    let kept = data_dir.join(ADOPTED_FILE);
    std::fs::rename(&staging, &kept)?;
    made.staging = None;
    made.marker = Some(kept);
    fs.fsync_dir(data_dir)
}

pub(crate) fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or_default()
}

pub fn data_dir_key(data_dir: &Path) -> String {
    let resolved = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    let digest = hex(&Sha256::digest(resolved.as_os_str().as_encoded_bytes()));
    digest[..16].to_owned()
}

impl Adoption {
    pub fn at(stamp: u128) -> Self {
        Adoption {
            stamp,
            unreadable: None,
            startup: Startup::default(),
        }
    }

    pub fn take(self, fs: &dyn Durable, data_dir: &Path) -> Result<Adopted, Refusal> {
        self.take_within(fs, data_dir, LIMITS)
    }

    pub fn take_within(
        self,
        fs: &dyn Durable,
        data_dir: &Path,
        limits: Limits,
    ) -> Result<Adopted, Refusal> {
        let pending = self
            .startup
            .cache
            .as_deref()
            .and_then(|cache| PendingCounts::under(cache, data_dir));
        let note = |field: &'static str| {
            if let Some(pending) = &pending {
                pending.note(field);
            }
        };
        let mut made = Made::default();
        match self.keep_copy(fs, data_dir, limits, &mut made) {
            Ok(adopted) => {
                note(ADOPTIONS);
                if adopted.reused {
                    note(REUSES);
                }
                Ok(adopted)
            }
            Err(problem) => Err(Refusal {
                data_dir: data_dir.to_path_buf(),
                reason: reason_for(&problem),
                cleanup: made.undo(fs, data_dir).err(),
            }),
        }
    }

    fn keep_copy(
        self,
        fs: &dyn Durable,
        data_dir: &Path,
        limits: Limits,
        made: &mut Made,
    ) -> std::io::Result<Adopted> {
        if let Some(reason) = self.unreadable {
            return Err(incomplete(reason));
        }
        let sources = kept_sources(data_dir)?;
        let now = source_listing(data_dir, &sources, limits)?;
        let (backups, created_backups) = backups_folder(data_dir)?;
        made.backups = Some(backups.clone());
        made.created_backups = created_backups;
        let (from, name, manifest_sha, reused) = match reusable(&backups, &now)? {
            Some((from, name, manifest_sha)) => (from, name, manifest_sha, true),
            None => {
                clear_partials(&backups).map_err(std::io::Error::other)?;
                let name = (0..)
                    .map(|n: u32| match n {
                        0 => format!("{BACKUP_PREFIX}{}", self.stamp),
                        n => format!("{BACKUP_PREFIX}{}-{n}", self.stamp),
                    })
                    .find(|name| {
                        std::fs::symlink_metadata(backups.join(name)).is_err()
                            && std::fs::symlink_metadata(
                                backups.join(format!("{PARTIAL_PREFIX}{name}")),
                            )
                            .is_err()
                    })
                    .unwrap_or_else(|| format!("{BACKUP_PREFIX}{}", self.stamp));
                let partial = backups.join(format!("{PARTIAL_PREFIX}{name}"));
                std::fs::create_dir(&partial)?;
                made.copies.push(partial.clone());
                let (_, manifest_sha) = copy_into(fs, data_dir, &partial, &sources, limits)?;
                (partial, name, manifest_sha, false)
            }
        };
        let kept = backups.join(&name);
        if from != kept {
            std::fs::rename(&from, &kept)?;
            if !reused {
                made.copies = vec![kept.clone()];
            }
            fs.fsync_dir(&backups)?;
        }
        clear_partials(&backups).map_err(std::io::Error::other)?;
        write_marker(
            fs,
            data_dir,
            &serde_json::json!({
                "version": 1,
                "adoptedAt": self.stamp as u64,
                "backup": format!("{BACKUPS_DIR}/{name}"),
                "files": now.len(),
                "manifestSha256": manifest_sha,
                "app": crate::cli::current_app_version(),
            }),
            made,
        )?;
        Ok(Adopted {
            backup: kept,
            files: now.len(),
            reused,
        })
    }
}

pub fn holds_engine_lock(data_dir: &Path, acquired: &Path) -> Result<(), String> {
    let expected = data_dir.join(ENGINE_DIR);
    if !crate::cli::same_folder(&expected, acquired) {
        return Err(format!(
            "the engine took {} but this app opens {}",
            acquired.display(),
            expected.display()
        ));
    }
    let lock = data_dir.join(ENGINE_LOCK);
    let target = std::fs::read_link(&lock)
        .map_err(|problem| format!("{} isn't the engine's lock: {problem}", lock.display()))?;
    let Some((host, pid)) = target.to_str().and_then(lock_owner) else {
        return Err(format!("{} names {}", lock.display(), target.display()));
    };
    match this_host() {
        Some(here) if here == host && pid == std::process::id() => Ok(()),
        _ => Err(format!(
            "{} names {host}-{pid}, not this process ({})",
            lock.display(),
            std::process::id()
        )),
    }
}

pub fn lock_owner(target: &str) -> Option<(String, u32)> {
    let (host, pid) = target.rsplit_once('-')?;
    let pid = pid.parse::<u32>().ok().filter(|pid| *pid > 0)?;
    (!host.is_empty()).then(|| (host.to_owned(), pid))
}

pub fn is_app_executable(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| APP_EXECUTABLES.contains(&name))
}

#[cfg(target_os = "macos")]
fn executable_of(pid: u32) -> Option<PathBuf> {
    let mut buffer = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    let written = unsafe {
        libc::proc_pidpath(
            pid as libc::c_int,
            buffer.as_mut_ptr().cast(),
            buffer.len() as u32,
        )
    };
    if written <= 0 {
        return None;
    }
    buffer.truncate(written as usize);
    String::from_utf8(buffer).ok().map(PathBuf::from)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn executable_of(pid: u32) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/exe")).ok()
}

#[cfg(unix)]
fn holder(data_dir: &Path) -> Option<u32> {
    let target = std::fs::read_link(data_dir.join(ENGINE_LOCK)).ok()?;
    let (host, pid) = lock_owner(target.to_str()?)?;
    if host != this_host()? || pid == std::process::id() {
        return None;
    }
    executable_of(pid)
        .filter(|path| is_app_executable(path))
        .map(|_| pid)
}

#[cfg(unix)]
fn engine_lock_holder(data_dir: &Path) -> Option<u32> {
    holder(data_dir)
}

#[cfg(not(unix))]
fn engine_lock_holder(_: &Path) -> Option<u32> {
    None
}

#[cfg(not(unix))]
fn this_host() -> Option<String> {
    None
}

#[cfg(unix)]
fn this_host() -> Option<String> {
    let mut buffer = [0u8; 256];
    let made = unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len()) };
    if made != 0 {
        return None;
    }
    let end = buffer.iter().position(|b| *b == 0).unwrap_or(buffer.len());
    std::str::from_utf8(&buffer[..end]).ok().map(str::to_owned)
}

pub const RUNNING_TITLE: &str = "Ardia is already open";
pub const RUNNING_DETAIL: &str =
    "Another copy of Ardia is using your tabs and profiles. Quit it, then open Ardia again.";
pub const BACKUP_TITLE: &str = "Ardia couldn't start";
pub const BACKUP_DETAIL: &str = "Before its first start, the new Ardia keeps a copy of your tabs and settings, and that copy couldn't be saved. Nothing was changed. Check that your disk has free space, then open Ardia again.";

static START_FAILURE: std::sync::OnceLock<std::ffi::CString> = std::sync::OnceLock::new();

pub fn start_failure_line(title: &str, detail: &str) -> String {
    format!("{title}\n\n{detail}")
}

pub fn note_start_failure(title: &str, detail: &str) {
    let text = start_failure_line(title, detail).replace('\0', " ");
    if let Ok(text) = std::ffi::CString::new(text) {
        let _ = START_FAILURE.set(text);
    }
}

pub fn start_failure_text() -> Option<&'static std::ffi::CStr> {
    START_FAILURE.get().map(std::ffi::CString::as_c_str)
}

pub fn refuse_beside(pid: u32, background: bool) -> i32 {
    log::error!("another app (pid {pid}) holds this data folder's engine; not starting beside it");
    record_startup_failure(BESIDE_REFUSALS);
    note_start_failure(RUNNING_TITLE, RUNNING_DETAIL);
    if !background {
        alert(RUNNING_TITLE, RUNNING_DETAIL);
    }
    3
}

pub const ENGINE_TITLE: &str = "Ardia couldn't start";
pub const ENGINE_DETAIL: &str = "Its browser engine is missing or doesn't match this version of Ardia. Nothing was changed. Download Ardia again from ardia.dev and install it over this copy.";
pub const ENGINE_REFUSALS: &str = "gpui_refused_without_engine";

pub fn refuse_without_engine(problem: &str, background: bool) -> i32 {
    log::error!("not starting on this data folder without its engine: {problem}");
    record_startup_failure(ENGINE_REFUSALS);
    note_start_failure(ENGINE_TITLE, ENGINE_DETAIL);
    if !background {
        alert(ENGINE_TITLE, ENGINE_DETAIL);
    }
    5
}

pub const FOREIGN_REFUSALS: &str = "gpui_refused_foreign_profile";

pub const FOREIGN_DETAIL: &str = "Ardia's engine opened a different profile folder than Ardia's own, so Ardia stopped before using it. Nothing was changed. Quit any other copy of Ardia, then open Ardia again.";

pub fn refuse_foreign_profile(problem: &str, background: bool) -> i32 {
    log::error!("the engine took a profile this app didn't ask for, so not starting: {problem}");
    record_startup_failure(FOREIGN_REFUSALS);
    note_start_failure(BACKUP_TITLE, FOREIGN_DETAIL);
    if !background {
        alert(BACKUP_TITLE, FOREIGN_DETAIL);
    }
    6
}

pub const SKIP_TITLE: &str = "Ardia couldn't back up your tabs and settings.";
pub const SKIP_DETAIL: &str = "Before its first start, this version of Ardia keeps a copy of the previous version's tabs and settings, so you can go back to it. Nothing was changed.";
pub const SKIP_WARNING: &str = "If you continue without a backup, going back to the previous version of Ardia won't be possible.";
pub const QUIT_BUTTON: &str = if cfg!(target_os = "windows") {
    "Exit"
} else {
    "Quit"
};
pub const CONTINUE_BUTTON: &str = "Continue Without Backup";
pub const COPY_BUTTON: &str = "Copy Details";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Quit,
    ContinueWithoutBackup,
    CopyDetails,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dialog {
    pub title: String,
    pub detail: String,
    pub buttons: Vec<(&'static str, Choice)>,
}

pub trait RefusalHost {
    fn ask(&mut self, dialog: &Dialog) -> Choice;
    fn copy(&mut self, text: &str);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Quit,
    ContinueWithoutBackup,
}

pub fn refusal_dialog(refusal: &Refusal) -> Dialog {
    Dialog {
        title: SKIP_TITLE.to_owned(),
        detail: format!(
            "{}\n\n{SKIP_DETAIL}\n\n{SKIP_WARNING}",
            refusal.reason.plain()
        ),
        buttons: vec![
            (QUIT_BUTTON, Choice::Quit),
            (CONTINUE_BUTTON, Choice::ContinueWithoutBackup),
            (COPY_BUTTON, Choice::CopyDetails),
        ],
    }
}

pub fn refusal_details(refusal: &Refusal) -> String {
    [
        format!(
            "Ardia {} couldn't back up the previous version's tabs and settings.",
            crate::cli::current_app_version()
        ),
        format!("Reason: {}", refusal.reason.plain()),
        format!("Kind: {}", refusal.reason.kind()),
        format!("Data folder: {}", refusal.data_dir.display()),
        format!("Cleanup: {}", refusal.cleanup.as_deref().unwrap_or("done")),
    ]
    .join("\n")
}

fn note_refusal(refusal: &Refusal, pending: Option<&PendingCounts>) {
    log::error!("couldn't keep a copy of the React Native documents: {refusal}");
    if let Some(pending) = pending {
        pending.note(ADOPTION_FAILURES);
        if refusal.reason.incomplete_read() {
            pending.note(INCOMPLETE_READS);
        }
    }
}

fn settle_choice(
    refusal: &Refusal,
    choice: Choice,
    pending: Option<&PendingCounts>,
) -> Option<Answer> {
    match choice {
        Choice::Quit => Some(Answer::Quit),
        Choice::CopyDetails => None,
        Choice::ContinueWithoutBackup => {
            log::warn!(
                "starting without a backup of {} this time, at the person's choice ({})",
                refusal.data_dir.display(),
                refusal.reason.kind()
            );
            if let Some(pending) = pending {
                pending.note(SKIPPED_BACKUPS);
            }
            Some(Answer::ContinueWithoutBackup)
        }
    }
}

pub fn answer_refusal(
    refusal: &Refusal,
    host: Option<&mut dyn RefusalHost>,
    pending: Option<&PendingCounts>,
) -> Answer {
    note_refusal(refusal, pending);
    let Some(host) = host else {
        return Answer::Quit;
    };
    let dialog = refusal_dialog(refusal);
    for _ in 0..MAX_ASKS {
        let choice = host.ask(&dialog);
        if let Some(answer) = settle_choice(refusal, choice, pending) {
            return answer;
        }
        host.copy(&refusal_details(refusal));
    }
    Answer::Quit
}

pub fn refusal_alert(dialog: &Dialog) -> ardia_ui::alert::AlertSpec {
    use ardia_ui::alert::{AlertButton, AlertSpec};
    use ardia_ui::primitives::controls::ButtonKind;
    let index_of = |wanted: Choice| {
        dialog
            .buttons
            .iter()
            .position(|(_, choice)| *choice == wanted)
            .unwrap_or(0)
    };
    AlertSpec {
        title: dialog.title.clone().into(),
        detail: dialog.detail.clone().into(),
        buttons: dialog
            .buttons
            .iter()
            .map(|(label, choice)| AlertButton {
                label: (*label).into(),
                kind: match choice {
                    Choice::Quit => ButtonKind::Primary,
                    Choice::ContinueWithoutBackup => ButtonKind::Destructive,
                    Choice::CopyDetails => ButtonKind::Plain,
                },
            })
            .collect(),
        default: index_of(Choice::Quit),
        cancel: index_of(Choice::Quit),
    }
}

pub type RefusalAnswered = Box<dyn FnOnce(Answer, Refusal, &mut gpui::App)>;

pub fn ask_in_window(
    cx: &mut gpui::App,
    refusal: Refusal,
    pending: Option<PendingCounts>,
    answered: impl FnOnce(Answer, Refusal, &mut gpui::App) + 'static,
) {
    let quit_mode = cx.quit_mode();
    cx.set_quit_mode(gpui::QuitMode::Explicit);
    note_refusal(&refusal, pending.as_ref());
    let dialog = refusal_dialog(&refusal);
    let spec = refusal_alert(&dialog);
    let details = refusal_details(&refusal);
    let shared = std::rc::Rc::new(std::cell::RefCell::new(Some((
        refusal,
        Box::new(answered) as RefusalAnswered,
    ))));
    let finish = {
        let shared = shared.clone();
        let carried = crate::counted::carried();
        move |answer: Answer, cx: &mut gpui::App| {
            let taken = shared.borrow_mut().take();
            if let Some((refusal, answered)) = taken {
                let carried = carried.clone();
                cx.defer(move |cx| {
                    let _counting = carried.enter();
                    answered(answer, refusal, cx)
                });
            }
        }
    };
    let mut asks = 0usize;
    let choices = dialog.buttons.clone();
    let on_choice = {
        let shared = shared.clone();
        let finish = finish.clone();
        move |index: usize, cx: &mut gpui::App| {
            let Some((_, choice)) = choices.get(index).copied() else {
                return ardia_ui::alert::AfterChoice::StayOpen;
            };
            asks += 1;
            let settled = match shared.borrow().as_ref() {
                Some((refusal, _)) => settle_choice(refusal, choice, pending.as_ref()),
                None => return ardia_ui::alert::AfterChoice::Close,
            };
            match settled {
                Some(answer) => {
                    finish(answer, cx);
                    ardia_ui::alert::AfterChoice::Close
                }
                None => {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(details.clone()));
                    if asks >= MAX_ASKS {
                        finish(Answer::Quit, cx);
                        ardia_ui::alert::AfterChoice::Close
                    } else {
                        ardia_ui::alert::AfterChoice::StayOpen
                    }
                }
            }
        }
    };
    if let Err(problem) = ardia_ui::alert::open_alert(cx, spec, on_choice, move |cx| {
        cx.set_quit_mode(quit_mode);
    }) {
        log::error!("couldn't show the backup refusal dialog, so not starting: {problem:#}");
        cx.set_quit_mode(quit_mode);
        finish(Answer::Quit, cx);
    }
}

pub fn take_for_start_in(
    cx: &mut gpui::App,
    adoption: Adoption,
    config: &crate::cli::LaunchConfig,
    done: impl FnOnce(Result<Option<Adopted>, Refusal>, &mut gpui::App) + 'static,
) {
    let pending = PendingCounts::for_start(&config.data_dir);
    let test_hooks = crate::cli::test_hooks_allowed(config.scratch);
    let answering = test_refusal_answer(test_hooks, &|name| std::env::var(name).ok());
    if answering.is_some() || config.background {
        let mut answering = answering.map(Answering);
        let host = answering
            .as_mut()
            .map(|answering| answering as &mut dyn RefusalHost);
        let taken = take_or_ask(
            adoption,
            &crate::sync_engine::store::durable::RealFs,
            &config.data_dir,
            host,
            pending.as_ref(),
        );
        done(taken, cx);
        return;
    }
    match adoption.take(
        &crate::sync_engine::store::durable::RealFs,
        &config.data_dir,
    ) {
        Ok(adopted) => done(Ok(Some(adopted)), cx),
        Err(refusal) => ask_in_window(cx, refusal, pending, move |answer, refusal, cx| {
            done(
                match answer {
                    Answer::ContinueWithoutBackup => Ok(None),
                    Answer::Quit => Err(refusal),
                },
                cx,
            )
        }),
    }
}

pub const TEST_BUILD: bool = cfg!(any(test, feature = "test-build"));

pub fn test_refusal_answer(
    test_hooks: bool,
    env: &dyn Fn(&str) -> Option<String>,
) -> Option<Choice> {
    test_refusal_answer_in(TEST_BUILD, test_hooks, env)
}

pub fn test_refusal_answer_in(
    test_build: bool,
    test_hooks: bool,
    env: &dyn Fn(&str) -> Option<String>,
) -> Option<Choice> {
    if !(test_build && test_hooks) {
        return None;
    }
    match env(TEST_REFUSAL_ANSWER_ENV).as_deref() {
        Some("quit") => Some(Choice::Quit),
        Some("continue") => Some(Choice::ContinueWithoutBackup),
        _ => None,
    }
}

struct Answering(Choice);

impl RefusalHost for Answering {
    fn ask(&mut self, _: &Dialog) -> Choice {
        self.0
    }

    fn copy(&mut self, _: &str) {}
}

pub fn take_or_ask(
    adoption: Adoption,
    fs: &dyn Durable,
    data_dir: &Path,
    host: Option<&mut dyn RefusalHost>,
    pending: Option<&PendingCounts>,
) -> Result<Option<Adopted>, Refusal> {
    match adoption.take(fs, data_dir) {
        Ok(adopted) => Ok(Some(adopted)),
        Err(refusal) => match answer_refusal(&refusal, host, pending) {
            Answer::ContinueWithoutBackup => Ok(None),
            Answer::Quit => Err(refusal),
        },
    }
}

pub fn take_for_start(
    adoption: Adoption,
    config: &crate::cli::LaunchConfig,
) -> Result<Option<Adopted>, Refusal> {
    let pending = PendingCounts::for_start(&config.data_dir);
    let test_hooks = crate::cli::test_hooks_allowed(config.scratch);
    let mut answering =
        test_refusal_answer(test_hooks, &|name| std::env::var(name).ok()).map(Answering);
    let mut system = SystemHost;
    let host: Option<&mut dyn RefusalHost> = match &mut answering {
        Some(answering) => Some(answering),
        None if config.background => None,
        None => Some(&mut system),
    };
    take_or_ask(
        adoption,
        &crate::sync_engine::store::durable::RealFs,
        &config.data_dir,
        host,
        pending.as_ref(),
    )
}

pub fn refuse_without_backup(refusal: &Refusal) -> i32 {
    log::error!(
        "not starting without a backup of {}: {refusal}",
        refusal.data_dir.display()
    );
    note_start_failure(
        SKIP_TITLE,
        &format!("{}\n\n{SKIP_DETAIL}", refusal.reason.plain()),
    );
    if let Some(queue) = crate::instance::launch_queue(&refusal.data_dir) {
        crate::instance::discard_queued(&queue);
    }
    4
}

pub fn cache_root(env: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let named = |name: &str| {
        env(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    if cfg!(target_os = "macos") {
        Some(
            named("HOME")?
                .join("Library/Caches")
                .join(crate::cli::mac_data_folder(
                    crate::cli::main_bundle_id().as_deref(),
                )),
        )
    } else if cfg!(target_os = "windows") {
        Some(named("LOCALAPPDATA")?.join("Ardia GPUI").join("Cache"))
    } else {
        Some(
            named("XDG_CACHE_HOME")
                .or_else(|| named("HOME").map(|home| home.join(".cache")))?
                .join("ardia-gpui"),
        )
    }
}

pub fn pending_path(cache_root: &Path, data_dir: &Path) -> PathBuf {
    cache_root.join(format!("startup-failures-{}.json", data_dir_key(data_dir)))
}

fn startup_failures_path(data_dir: &Path) -> Option<PathBuf> {
    cache_root(&|name| std::env::var(name).ok()).map(|root| pending_path(&root, data_dir))
}

fn record_startup_failure(field: &'static str) {
    if let Some(pending) = STARTUP_DATA_DIR
        .get()
        .and_then(|dir| PendingCounts::for_start(dir))
    {
        pending.note(field);
    }
}

fn sharing_lapsed(saved: &ardia_telemetry::choice::Saved, now: i64) -> bool {
    saved.number("sharingUntil").is_some_and(|until| {
        now >= until
            || matches!(
                saved.check_watch(now, None),
                ardia_telemetry::choice::WatchCheck::Ended(_)
            )
    })
}

pub fn sharing_epoch(data_dir: &Path) -> Option<String> {
    let bytes = read_regular(data_dir, ardia_telemetry::choice::STATE_DOC).ok()?;
    let serde_json::Value::Object(doc) = serde_json::from_slice(&bytes).ok()? else {
        return None;
    };
    let saved = ardia_telemetry::choice::Saved::from_doc(doc);
    (saved.sharing() && !sharing_lapsed(&saved, now_ms() as i64))
        .then(|| saved.epoch())
        .flatten()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingCounts {
    pub path: PathBuf,
    pub data_dir: PathBuf,
    pub epoch: String,
}

impl PendingCounts {
    pub fn for_start(data_dir: &Path) -> Option<PendingCounts> {
        PendingCounts::under(&cache_root(&|name| std::env::var(name).ok())?, data_dir)
    }

    pub fn under(cache_root: &Path, data_dir: &Path) -> Option<PendingCounts> {
        Some(PendingCounts {
            path: pending_path(cache_root, data_dir),
            data_dir: data_dir.to_path_buf(),
            epoch: sharing_epoch(data_dir)?,
        })
    }

    fn note(&self, field: &'static str) {
        match self.record(field) {
            Ok(true) => {}
            Ok(false) => log::info!(
                "not keeping the {field} count: sharing isn't on in the same period any more"
            ),
            Err(failed) => log::warn!(
                "couldn't keep the {field} count for the next start in {}: {failed}",
                self.path.display()
            ),
        }
    }

    pub fn record(&self, field: &'static str) -> std::io::Result<bool> {
        use std::io::Write;
        if !PENDING_FIELDS.contains(&field) {
            return Err(std::io::Error::other(format!(
                "{field} isn't kept between starts"
            )));
        }
        if sharing_epoch(&self.data_dir).as_deref() != Some(self.epoch.as_str()) {
            return Ok(false);
        }
        let folder = self
            .path
            .parent()
            .ok_or_else(|| std::io::Error::other("the count file has no folder"))?;
        std::fs::create_dir_all(folder)?;
        let (epoch, mut counts) = read_pending(&self.path);
        if epoch.as_deref() != Some(self.epoch.as_str()) {
            counts.clear();
        }
        let count = counts
            .get(field)
            .and_then(|count| count.as_u64())
            .unwrap_or(0);
        counts.insert(
            field.to_owned(),
            serde_json::json!((count + 1).min(MAX_PENDING)),
        );
        let staging = folder.join(format!(
            ".{}.{}.tmp",
            self.path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("startup-failures"),
            std::process::id()
        ));
        let _ = std::fs::remove_file(&staging);
        {
            let mut file = create_new(&staging)?;
            file.write_all(&serde_json::to_vec(&serde_json::json!({
                "version": PENDING_VERSION,
                "epoch": self.epoch,
                "counts": counts,
            }))?)?;
        }
        std::fs::rename(&staging, &self.path)
            .inspect_err(|_| {
                let _ = std::fs::remove_file(&staging);
            })
            .map(|()| true)
    }
}

fn read_pending(pending: &Path) -> (Option<String>, serde_json::Map<String, serde_json::Value>) {
    let (Some(folder), Some(name)) = (
        pending.parent(),
        pending.file_name().and_then(|n| n.to_str()),
    ) else {
        return (None, serde_json::Map::new());
    };
    let Some(saved) = read_regular(folder, name)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
    else {
        return (None, serde_json::Map::new());
    };
    if saved["version"].as_u64() != Some(PENDING_VERSION) {
        return (None, serde_json::Map::new());
    }
    let epoch = saved["epoch"]
        .as_str()
        .filter(|epoch| !epoch.is_empty())
        .map(str::to_owned);
    let counts = saved["counts"]
        .as_object()
        .map(|counts| {
            PENDING_FIELDS
                .iter()
                .filter_map(|field| {
                    let count = counts.get(*field)?.as_u64()?.min(MAX_PENDING);
                    (count > 0).then(|| ((*field).to_owned(), serde_json::json!(count)))
                })
                .collect()
        })
        .unwrap_or_default();
    (epoch, counts)
}

pub fn take_pending(
    pending: &Path,
    sharing_epoch: Option<&str>,
) -> serde_json::Map<String, serde_json::Value> {
    let Some(sharing_epoch) = sharing_epoch else {
        return serde_json::Map::new();
    };
    let (epoch, counts) = read_pending(pending);
    match std::fs::remove_file(pending) {
        Ok(()) if epoch.as_deref() == Some(sharing_epoch) => counts,
        Ok(()) => serde_json::Map::new(),
        Err(problem) => {
            if problem.kind() != std::io::ErrorKind::NotFound {
                log::warn!(
                    "couldn't clear the start counts in {}, so they aren't sent: {problem}",
                    pending.display()
                );
            }
            serde_json::Map::new()
        }
    }
}

pub fn deliver_startup_counts(data_dir: &Path) {
    let Some(pending) = startup_failures_path(data_dir) else {
        return;
    };
    if DELIVERING.set(()).is_err() {
        return;
    }
    ardia_telemetry::counts::register_source(move |consent| {
        let sharing =
            consent.filter(|consent| ardia_telemetry::consent::still_valid(Some(consent)));
        take_pending(&pending, sharing.map(|consent| consent.epoch()))
    });
}

struct SystemHost;

impl RefusalHost for SystemHost {
    fn ask(&mut self, dialog: &Dialog) -> Choice {
        ask(dialog)
    }

    fn copy(&mut self, text: &str) {
        copy_text(text);
    }
}

#[cfg(target_os = "macos")]
fn ask(dialog: &Dialog) -> Choice {
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use objc2_foundation::NSString;
    unsafe {
        let _: Retained<AnyObject> = msg_send![class!(NSApplication), sharedApplication];
        let alert: Option<Retained<AnyObject>> = msg_send![class!(NSAlert), new];
        let Some(alert) = alert else {
            return Choice::Quit;
        };
        let title = NSString::from_str(&dialog.title);
        let detail = NSString::from_str(&dialog.detail);
        let _: () = msg_send![&*alert, setMessageText: &*title];
        let _: () = msg_send![&*alert, setInformativeText: &*detail];
        for (label, choice) in &dialog.buttons {
            let label = NSString::from_str(label);
            let button: Option<Retained<AnyObject>> =
                msg_send![&*alert, addButtonWithTitle: &*label];
            if *choice == Choice::ContinueWithoutBackup
                && let Some(button) = button
            {
                let _: () = msg_send![&*button, setHasDestructiveAction: true];
            }
        }
        let response: isize = msg_send![&*alert, runModal];
        usize::try_from(response - 1000)
            .ok()
            .and_then(|index| dialog.buttons.get(index))
            .map_or(Choice::Quit, |(_, choice)| *choice)
    }
}

#[cfg(not(target_os = "macos"))]
fn ask(_: &Dialog) -> Choice {
    Choice::Quit
}

#[cfg(target_os = "macos")]
fn copy_text(text: &str) {
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use objc2_foundation::NSString;
    unsafe {
        let board: Option<Retained<AnyObject>> = msg_send![class!(NSPasteboard), generalPasteboard];
        let Some(board) = board else { return };
        let text = NSString::from_str(text);
        let kind = NSString::from_str("public.utf8-plain-text");
        let _: isize = msg_send![&*board, clearContents];
        let _: bool = msg_send![&*board, setString: &*text, forType: &*kind];
    }
}

#[cfg(not(target_os = "macos"))]
fn copy_text(_: &str) {}

#[cfg(target_os = "macos")]
fn alert(title: &str, detail: &str) {
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use objc2_foundation::NSString;
    unsafe {
        let _: Retained<AnyObject> = msg_send![class!(NSApplication), sharedApplication];
        let alert: Option<Retained<AnyObject>> = msg_send![class!(NSAlert), new];
        let Some(alert) = alert else { return };
        let title = NSString::from_str(title);
        let detail = NSString::from_str(detail);
        let ok = NSString::from_str("OK");
        let _: () = msg_send![&*alert, setMessageText: &*title];
        let _: () = msg_send![&*alert, setInformativeText: &*detail];
        let _: Option<Retained<AnyObject>> = msg_send![&*alert, addButtonWithTitle: &*ok];
        let _: isize = msg_send![&*alert, runModal];
    }
}

#[cfg(not(target_os = "macos"))]
fn alert(_: &str, _: &str) {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync_engine::store::durable::RealFs;
    use serde_json::{Value, json};
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::symlink;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    struct Temp(tempfile::TempDir);

    impl Temp {
        fn new() -> Self {
            Self(tempfile::tempdir().unwrap())
        }
    }

    impl std::ops::Deref for Temp {
        type Target = Path;
        fn deref(&self) -> &Path {
            self.0.path()
        }
    }

    impl AsRef<Path> for Temp {
        fn as_ref(&self) -> &Path {
            self
        }
    }

    fn put(path: impl AsRef<Path>, body: impl AsRef<[u8]>) {
        let path = path.as_ref();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
    }

    fn text(path: impl AsRef<Path>) -> String {
        fs::read_to_string(path).unwrap()
    }

    fn folder_with(files: &[(&str, &str)]) -> Temp {
        let dir = Temp::new();
        for (name, body) in files {
            put(dir.join(name), body);
        }
        dir
    }

    fn react_native_folder() -> Temp {
        folder_with(&[
            ("session.json", "{\"version\":11}"),
            ("sync-state.nns", "state"),
            ("plugins.json", "{}"),
            ("Chromium/Local State", "{\"profile\":{}}"),
            ("Chromium/Default/Preferences", "{\"a\":1}"),
            ("Chromium/Default/Secure Preferences", "{\"protection\":{}}"),
            ("Chromium/Default/Cookies", "sqlite"),
            ("Chromium/Profile p-1/Preferences", "{\"b\":2}"),
            ("ardia.lock", ""),
        ])
    }

    fn adopt_now(dir: &Path) -> Result<Adopted, String> {
        match prepare(dir, true) {
            Prepared::Needed(adoption) => adoption.take(&RealFs, dir).map_err(|p| p.to_string()),
            other => Err(format!("{other:?}")),
        }
    }

    fn adopted_dir() -> (Temp, Adopted) {
        let dir = react_native_folder();
        let taken = adopt_now(&dir).unwrap();
        (dir, taken)
    }

    fn need(dir: &Path, cache: Option<&Path>) -> Adoption {
        let res = match cache {
            Some(c) => decide_with(
                dir,
                true,
                Startup {
                    cache: Some(c.to_path_buf()),
                },
            ),
            None => decide(dir, true),
        };
        let Prepared::Needed(adoption) = res else {
            panic!("no adoption needed");
        };
        adoption
    }

    fn take_dir(dir: &Path) -> Result<Adopted, Refusal> {
        need(dir, None).take(&RealFs, dir)
    }

    fn adopt_at(dir: &Path, at: u128) -> Adopted {
        Adoption::at(at).take(&RealFs, dir).unwrap()
    }

    fn take_lim(
        dir: &Path,
        fs: &dyn Durable,
        document: u64,
        total: u64,
    ) -> Result<Adopted, Refusal> {
        need(dir, None).take_within(fs, dir, Limits { document, total })
    }

    fn too_large(path: PathBuf, size: u64, limit: u64, whole_copy: bool) -> Reason {
        Reason::TooLarge {
            path,
            size,
            limit,
            whole_copy,
        }
    }

    fn read_json(path: &Path) -> Value {
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    }

    fn write_json(path: &Path, val: &Value) {
        fs::write(path, serde_json::to_vec(val).unwrap()).unwrap();
    }

    fn grow_sync_state(dir: &Path) {
        crate::sparse_files::grow(
            &fs::File::create(dir.join("sync-state.nns")).unwrap(),
            1 << 40,
        )
        .unwrap();
    }

    fn sorted_names(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn assert_clean(dir: &Path) {
        assert!(!dir.join(ADOPTED_FILE).exists() && !dir.join(BACKUPS_DIR).exists());
    }

    fn listing(dir: &Path) -> Vec<Listed> {
        source_listing(dir, &kept_sources(dir).unwrap(), LIMITS).unwrap()
    }

    #[cfg(unix)]
    fn with_mode<R>(path: &Path, mode: u32, f: impl FnOnce() -> R) -> R {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
        let out = f();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        out
    }

    #[derive(Default)]
    struct FaultFs {
        grow_on_fsync: Option<(PathBuf, AtomicBool)>,
        fail_dir_sync: Option<PathBuf>,
    }

    impl Durable for FaultFs {
        fn read(&self, path: &Path) -> std::io::Result<Option<Vec<u8>>> {
            RealFs.read(path)
        }
        fn list(&self, dir: &Path) -> std::io::Result<Vec<String>> {
            RealFs.list(dir)
        }
        fn exists(&self, path: &Path) -> bool {
            RealFs.exists(path)
        }
        fn create_dir(&self, path: &Path) -> std::io::Result<()> {
            RealFs.create_dir(path)
        }
        fn write_tmp(&self, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
            RealFs.write_tmp(path, bytes)
        }
        fn fsync(&self, path: &Path) -> std::io::Result<()> {
            if let Some((target, done)) = &self.grow_on_fsync
                && !done.swap(true, Ordering::SeqCst)
            {
                use std::io::Write;
                fs::OpenOptions::new()
                    .append(true)
                    .open(target)?
                    .write_all(&[b'x'; 64])?;
            }
            RealFs.fsync(path)
        }
        fn rename(&self, from: &Path, to: &Path) -> std::io::Result<()> {
            RealFs.rename(from, to)
        }
        fn fsync_dir(&self, dir: &Path) -> std::io::Result<()> {
            if self.fail_dir_sync.as_deref() == Some(dir) {
                return Err(std::io::Error::other("injected"));
            }
            RealFs.fsync_dir(dir)
        }
        fn remove(&self, path: &Path) -> std::io::Result<()> {
            RealFs.remove(path)
        }
        fn remove_dir_all(&self, path: &Path) -> std::io::Result<()> {
            RealFs.remove_dir_all(path)
        }
        fn lock(&self, path: &Path) -> std::io::Result<Box<dyn Send + Sync>> {
            RealFs.lock(path)
        }
        fn ubiquitous(&self, dir: &Path) -> bool {
            RealFs.ubiquitous(dir)
        }
    }

    fn walk(dir: &Path, skip_adoption: bool) -> Vec<(String, PathBuf)> {
        let mut out = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(at) = stack.pop() {
            for entry in fs::read_dir(&at).unwrap() {
                let path = entry.unwrap().path();
                let rel = path
                    .strip_prefix(dir)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                if skip_adoption && (rel == BACKUPS_DIR || rel == ADOPTED_FILE) {
                    continue;
                }
                if path.is_dir() {
                    stack.push(path.clone());
                }
                out.push((rel, path));
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    fn snapshot(dir: &Path) -> Vec<(String, Vec<u8>)> {
        walk(dir, true)
            .into_iter()
            .filter(|(_, p)| !p.is_dir())
            .map(|(rel, p)| {
                let size = fs::symlink_metadata(&p).unwrap().len();
                let body = if size > 1 << 20 {
                    size.to_le_bytes().to_vec()
                } else {
                    fs::read(&p).unwrap_or_default()
                };
                (rel, body)
            })
            .collect()
    }

    fn copy_tree(from: &Path, to: &Path) {
        fs::create_dir_all(to).unwrap();
        for entry in fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let target = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_tree(&entry.path(), &target);
            } else {
                fs::copy(entry.path(), target).unwrap();
            }
        }
    }

    #[derive(Default)]
    struct FakeHost {
        answers: Vec<Choice>,
        asked: Vec<Dialog>,
        copied: Vec<String>,
    }

    impl RefusalHost for FakeHost {
        fn ask(&mut self, dialog: &Dialog) -> Choice {
            self.asked.push(dialog.clone());
            if self.answers.is_empty() {
                Choice::Quit
            } else {
                self.answers.remove(0)
            }
        }

        fn copy(&mut self, text: &str) {
            self.copied.push(text.to_owned());
        }
    }

    fn write_telemetry(dir: &Path, epoch: &str, sharing: bool, watch: Option<(i64, i64)>) {
        let mut doc = json!({ "version": 2, "sharing": sharing, "epoch": epoch });
        let o = doc.as_object_mut().unwrap();
        if sharing {
            o.insert(
                "installId".into(),
                json!("11111111-2222-4333-8444-555555555555"),
            );
            o.insert("decidedAt".into(), json!(1));
            o.insert("askDoneAt".into(), json!(1));
        }
        if let Some((s, u)) = watch {
            for (k, v) in [
                ("watchReport", json!("FB-1")),
                ("watchStartedAt", json!(s)),
                ("watchUntil", json!(u)),
                ("sharingUntil", json!(u)),
                ("watchCountedMs", json!(0)),
                ("watchCheckedAt", json!(s)),
            ] {
                o.insert(k.into(), v);
            }
        }
        put(dir.join("telemetry.json"), doc.to_string());
    }

    fn oversized_folder() -> Temp {
        let dir = react_native_folder();
        grow_sync_state(&dir);
        write_telemetry(&dir, "e1", true, None);
        dir
    }

    fn refused_folder() -> (Temp, Refusal) {
        let dir = oversized_folder();
        let refusal = take_dir(&dir).unwrap_err();
        (dir, refusal)
    }

    fn start_with(
        dir: &Path,
        cache: &Path,
        host: Option<&mut dyn RefusalHost>,
    ) -> Result<Option<Adopted>, Refusal> {
        let pending = PendingCounts::under(cache, dir);
        take_or_ask(need(dir, Some(cache)), &RealFs, dir, host, pending.as_ref())
    }

    type Heard = std::rc::Rc<std::cell::RefCell<Vec<(Answer, bool)>>>;

    fn ask_drawn(cx: &mut gpui::TestAppContext) -> (Heard, gpui::VisualTestContext) {
        let (_dir, refusal) = refused_folder();
        let heard: Heard = Default::default();
        let recorded = heard.clone();
        cx.update(|cx| {
            ask_in_window(cx, refusal, None, move |answer, _, cx| {
                let readable = cx
                    .windows()
                    .into_iter()
                    .filter_map(|w| w.downcast::<ardia_ui::alert::AlertView>())
                    .all(|w| w.read_with(cx, |v, _| v.answered()).is_ok());
                recorded.borrow_mut().push((answer, readable));
            })
        });
        cx.run_until_parked();
        let window = cx
            .update(|cx| cx.windows().into_iter().next())
            .expect("the dialog opened");
        (heard, gpui::VisualTestContext::from_window(window, cx))
    }

    fn quit_mode(cx: &mut gpui::TestAppContext) -> gpui::QuitMode {
        cx.update(|cx| cx.quit_mode())
    }

    fn expect_heard(heard: &Heard, visual: &mut gpui::VisualTestContext, answer: Answer) {
        visual.run_until_parked();
        assert_eq!(*heard.borrow(), vec![(answer, true)]);
    }

    #[test]
    fn react_native_adoption_and_folder_state_decisions() {
        let (d, Adopted { backup, files, .. }) = adopted_dir();
        assert_eq!(
            (files, text(backup.join("session.json")).as_str()),
            (7, "{\"version\":11}")
        );
        for copied in [
            "sync-state.nns",
            "Chromium/Local State",
            "Chromium/Default/Secure Preferences",
            "Chromium/Profile p-1/Preferences",
        ] {
            assert!(backup.join(copied).is_file(), "{copied}");
        }
        for skipped in ["Chromium/Default/Cookies", "ardia.lock"] {
            assert!(!backup.join(skipped).exists(), "{skipped}");
        }
        let marker = read_json(&d.join(ADOPTED_FILE));
        assert_eq!(d.join(marker["backup"].as_str().unwrap()), backup);
        assert!(fs::symlink_metadata(d.join(ENGINE_LOCK)).is_err());
        assert_eq!(prepare(&d, true), Prepared::AlreadyAdopted);
        assert_eq!(fs::read_dir(d.join(BACKUPS_DIR)).unwrap().count(), 1);
        assert_eq!(text(d.join("session.json")), "{\"version\":11}");
        assert_eq!(text(d.join("Chromium/Default/Preferences")), "{\"a\":1}");
        assert_eq!(
            sorted_names(&d.join(ENGINE_DIR)),
            ["Default", "Local State", "Profile p-1"]
        );

        let scratch = folder_with(&[("session.json", "{}")]);
        assert_eq!(prepare(&scratch, false), Prepared::Scratch);
        assert!(!scratch.join(ADOPTED_FILE).exists());

        let f = folder_with(&[]);
        assert_eq!(prepare(&f, true), Prepared::Fresh);
        assert!(!f.join(BACKUPS_DIR).exists() && !f.join(ENGINE_DIR).exists());
        assert_eq!(decide(&f.join("absent"), true), Prepared::Fresh);

        let backups_only = folder_with(&[("session-backup-2.json", "{}"), ("plugins.json", "{}")]);
        assert!(matches!(
            adopt_now(&backups_only),
            Ok(Adopted { files: 2, .. })
        ));

        let b = folder_with(&[("session.json", "{}"), (BACKUPS_DIR, "a file")]);
        assert!(adopt_now(&b).is_err() && !b.join(ADOPTED_FILE).exists() && !adopted(&b));

        let l = folder_with(&[("plugins.json", "{}")]);
        assert_eq!(
            (other_app_holding(&l), decide(&l, true)),
            (None, Prepared::Fresh)
        );
        put(l.join("session.json"), "{\"version\":11}");
        assert!(matches!(decide(&l, true), Prepared::Needed(_)));

        let d = react_native_folder();
        let before = sorted_names(&d);
        let Prepared::Needed(adoption) = prepare(&d, true) else {
            panic!("no adoption needed");
        };
        assert_eq!(sorted_names(&d), before);
        assert!(!d.join(BACKUPS_DIR).exists());
        let taken = adoption.take(&RealFs, &d).unwrap();
        assert!(!taken.reused && adopted(&d) && prepare(&d, true) == Prepared::AlreadyAdopted);
    }

    #[test]
    fn untrusted_markers_corrupted_partial_and_interrupted_backups() {
        let outside = folder_with(&[
            ("session.json", "{}"),
            (ADOPTED_FILE, "{\"backup\":\"../elsewhere\"}"),
        ]);
        assert!(!adopted(&outside));

        let (d, Adopted { backup, files, .. }) = adopted_dir();
        assert!(adopted(&d));
        let marker_path = d.join(ADOPTED_FILE);
        let marker = read_json(&marker_path);

        let mut fewer = marker.clone();
        fewer["files"] = json!(files - 1);
        write_json(&marker_path, &fewer);
        assert!(!adopted(&d));
        write_json(&marker_path, &marker);
        assert!(adopted(&d));

        let manifest = backup.join(MANIFEST_FILE);
        let mut listed = read_json(&manifest);
        let first = listed["files"][0].clone();
        let arr = listed["files"].as_array_mut().unwrap();
        arr.pop();
        arr.push(first);
        write_json(&manifest, &listed);
        assert!(!backup_is_whole(&backup) && !adopted(&d));

        let mut no_manifest = marker;
        no_manifest
            .as_object_mut()
            .unwrap()
            .remove("manifestSha256");
        write_json(&marker_path, &no_manifest);
        assert!(!adopted(&d));

        let (d, Adopted { backup, .. }) = adopted_dir();
        fs::remove_dir_all(&backup).unwrap();
        let _ = fs::remove_file(d.join(ENGINE_LOCK));
        assert!(!adopted(&d));
        let Adopted { backup, .. } = adopt_now(&d).unwrap();
        assert!(backup_is_whole(&backup));

        fs::remove_file(backup.join("session.json")).unwrap();
        assert!(!adopted(&d) && adopt_now(&d).is_ok());
        let newest = fs::read_dir(d.join(BACKUPS_DIR))
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| backup_is_whole(p))
            .max()
            .expect("no whole backup");
        let prefs = newest.join("Chromium/Default/Preferences");
        put(&prefs, "{\"a\":2}");
        assert!(!backup_is_whole(&newest));
        put(&prefs, "{\"a\":1}");
        assert!(backup_is_whole(&newest));
        put(
            newest.join(MANIFEST_FILE),
            "{\"version\":2,\"files\":[{\"path\":\"../session.json\",\"size\":1,\"sha256\":\"x\"}]}",
        );
        assert!(!backup_is_whole(&newest));

        let d = react_native_folder();
        let leftover = d.join(BACKUPS_DIR).join(".partial-react-native-7");
        let older = d.join(BACKUPS_DIR).join(".partial-react-native-3");
        for half in [&leftover, &older] {
            put(half.join("session.json"), "half");
        }
        let taken = adopt_at(&d, 7);
        assert!(!taken.reused && !older.exists() && !leftover.exists() && adopted(&d));
        assert_eq!(text(taken.backup.join("session.json")), "{\"version\":11}");

        let d = react_native_folder();
        let first = adopt_at(&d, 5);
        fs::remove_file(d.join(ADOPTED_FILE)).unwrap();
        put(d.join("session.json"), "{\"version\":12}");
        let again = adopt_at(&d, 9);
        assert!(!again.reused && again.backup != first.backup);
        assert_eq!(text(again.backup.join("session.json")), "{\"version\":12}");

        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let d = react_native_folder();
            let first = adopt_at(&d, 5);
            fs::remove_file(d.join(ADOPTED_FILE)).unwrap();
            let partial = d
                .join(BACKUPS_DIR)
                .join(format!("{PARTIAL_PREFIX}react-native-5"));
            fs::rename(&first.backup, &partial).unwrap();
            let inode = |p: &Path| fs::metadata(p.join("session.json")).unwrap().ino();
            let before = inode(&partial);
            let again = adopt_at(&d, 9);
            assert!(again.reused && again.backup == first.backup && inode(&again.backup) == before);
            assert!(adopted(&d));
            fs::remove_file(d.join(ADOPTED_FILE)).unwrap();
            let kept = adopt_at(&d, 11);
            assert!(kept.reused && kept.backup == first.backup);
        }
    }

    #[test]
    fn lock_owner_executable_and_test_hook_predicates() {
        for (raw, expected) in [
            ("studio.local-4242", Some(("studio.local".into(), 4242))),
            ("host-0", None),
            ("-12", None),
            ("nohyphen", None),
        ] {
            assert_eq!(lock_owner(raw), expected, "{raw}");
        }
        for (path, expected) in [
            ("/Applications/Ardia.app/Contents/MacOS/Ardia", true),
            ("/tmp/x/Ardia.app/Contents/MacOS/ardia", true),
            ("/bin/sleep", false),
            ("/bin/zsh", false),
            ("/usr/lib/ardia/ardia", true),
            ("/usr/lib/ardia/chrome", false),
            ("/opt/google/chrome/chrome", false),
        ] {
            assert_eq!(is_app_executable(Path::new(path)), expected, "{path}");
        }

        let env = |k: &'static str, v: &'static str| move |n: &str| (n == k).then(|| v.to_owned());
        let gate = env(TEST_ENGINE_GATE_ENV, "/tmp/gate");
        assert_eq!(
            test_engine_gate(true, &gate),
            Some(PathBuf::from("/tmp/gate"))
        );
        assert_eq!(test_engine_gate(false, &gate), None);
        assert_eq!(test_engine_gate(true, &|_| None), None);
        assert_eq!(test_engine_gate(true, &|_| Some(String::new())), None);

        let a1 = env(TEST_ADOPT_ENV, "1");
        let a0 = env(TEST_ADOPT_ENV, "0");
        assert!(adopts(false, false, &|_| None) && !adopts(true, true, &|_| None));
        assert!(adopts(true, true, &a1) && !adopts(true, false, &a1) && !adopts(true, true, &a0));

        let cont = env(TEST_REFUSAL_ANSWER_ENV, "continue");
        for (val, expected) in [
            ("continue", Some(Choice::ContinueWithoutBackup)),
            ("quit", Some(Choice::Quit)),
            ("maybe", None),
        ] {
            assert_eq!(
                test_refusal_answer(true, &env(TEST_REFUSAL_ANSWER_ENV, val)),
                expected
            );
        }
        assert_eq!(test_refusal_answer(false, &cont), None);
        assert_eq!(test_refusal_answer(true, &|_| None), None);
        assert_eq!(test_refusal_answer_in(false, true, &cont), None);
        assert!(crate::cli::test_hooks_allowed_for(
            true,
            false,
            Some(crate::cli::DEV_BUNDLE_ID)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn unix_permissions_locks_symlinks_and_fifos() {
        for sub in [ENGINE_DIR, "Chromium/Default"] {
            let d = react_native_folder();
            let taken = with_mode(&d.join(sub), 0o000, || adopt_now(&d));
            assert!(taken.is_err() && !d.join(ADOPTED_FILE).exists());
        }

        let host = this_host().unwrap();
        let link_lock = |d: &Path, t: &str| symlink(t, d.join(ENGINE_LOCK)).unwrap();
        let replace_with_link = |target: &Path, link: &Path| {
            fs::remove_file(link).unwrap();
            symlink(target, link).unwrap();
        };
        let session_dir = || {
            let dir = folder_with(&[("session.json", "{}")]);
            fs::create_dir_all(dir.join(ENGINE_DIR)).unwrap();
            dir
        };

        let d = session_dir();
        let mut other = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        link_lock(&d, &format!("{host}-{}", other.id()));
        assert!(adopt_now(&d).is_ok());
        let _ = (other.kill(), other.wait());

        let d = session_dir();
        let fake = Temp::new();
        let exe = fake.join("Ardia");
        assert!(
            std::process::Command::new("cp")
                .args(["/bin/sleep", exe.to_str().unwrap()])
                .status()
                .unwrap()
                .success()
        );
        let mut ardia = crate::spawn::spawn(std::process::Command::new(&exe).arg("30")).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !executable_of(ardia.id()).is_some_and(|p| is_app_executable(&p)) {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        link_lock(&d, &format!("{host}-{}", ardia.id()));
        assert_eq!(
            prepare(&d, true),
            Prepared::OtherAppRunning { pid: ardia.id() }
        );
        assert_clean(&d);
        let _ = (ardia.kill(), ardia.wait());
        assert!(adopt_now(&d).is_ok());

        let d = session_dir();
        let engine = d.join(ENGINE_DIR);
        assert!(holds_engine_lock(&d, &engine).is_err());
        link_lock(&d, &format!("{host}-{}", std::process::id()));
        assert_eq!(holds_engine_lock(&d, &engine), Ok(()));
        let e = Temp::new();
        assert!(
            holds_engine_lock(&d, &e)
                .unwrap_err()
                .contains("the engine took")
        );
        fs::remove_file(d.join(ENGINE_LOCK)).unwrap();
        link_lock(&d, &format!("{host}-1"));
        assert!(holds_engine_lock(&d, &engine).is_err());

        let d = react_native_folder();
        let precious = e.join(".partial-react-native-1");
        put(precious.join("keep.txt"), "mine");
        symlink(&e, d.join(BACKUPS_DIR)).unwrap();
        assert!(adopt_now(&d).is_err() && precious.join("keep.txt").exists());
        assert_eq!(fs::read_dir(&e).unwrap().count(), 1);
        assert!(!d.join(ADOPTED_FILE).exists());

        let d = react_native_folder();
        let target = e.join("target");
        put(&target, "untouched");
        symlink(&target, d.join(format!(".{ADOPTED_FILE}.partial"))).unwrap();
        adopt_now(&d).unwrap();
        assert_eq!(text(&target), "untouched");
        assert!(adopted(&d));

        let (_d, Adopted { backup, .. }) = adopted_dir();
        let fifo = backup.join("session.json");
        fs::remove_file(&fifo).unwrap();
        let cpath = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(cpath.as_ptr(), 0o600) }, 0);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(backup_is_whole(&backup));
        });
        assert!(!rx.recv_timeout(Duration::from_secs(5)).expect("FIFO"));

        let (d, Adopted { backup, .. }) = adopted_dir();
        let prefs = backup.join("Chromium/Default/Preferences");
        let outside = e.join("Preferences");
        fs::copy(&prefs, &outside).unwrap();
        replace_with_link(&outside, &prefs);
        assert!(!backup_is_whole(&backup) && !adopted(&d));

        let (d, Adopted { backup, .. }) = adopted_dir();
        let moved = e.join("copy");
        fs::rename(&backup, &moved).unwrap();
        symlink(&moved, &backup).unwrap();
        assert!(!adopted(&d));
        fs::remove_file(&backup).unwrap();
        fs::create_dir(&backup).unwrap();
        symlink(moved.join("Chromium"), backup.join("Chromium")).unwrap();
        for name in [
            MANIFEST_FILE,
            "session.json",
            "sync-state.nns",
            "plugins.json",
        ] {
            fs::rename(moved.join(name), backup.join(name)).unwrap();
        }
        assert!(!backup_is_whole(&backup));

        let d = react_native_folder();
        let secret = e.join("secret");
        put(&secret, "not the profile's");
        replace_with_link(&secret, &d.join("Chromium/Profile p-1/Preferences"));
        let Adopted { backup, files, .. } = adopt_now(&d).unwrap();
        assert_eq!(files, 6);
        assert!(!backup.join("Chromium/Profile p-1/Preferences").exists());

        let not_a_folder = e.join("profile");
        put(&not_a_folder, "a file");
        let err = Made::default().undo(&RealFs, &not_a_folder).unwrap_err();
        assert!(err.contains(&format!(
            "looking for {}",
            not_a_folder.join(BACKUPS_DIR).display()
        )));
    }

    #[test]
    fn backup_manifest_scan_and_partial_limits_are_enforced() {
        let (d, Adopted { backup, .. }) = adopted_dir();
        let manifest = backup.join(MANIFEST_FILE);
        let mut listed = read_json(&manifest);
        let first = listed["files"][0].clone();
        listed["files"] = Value::Array((0..=MAX_ENTRIES).map(|_| first.clone()).collect());
        write_json(&manifest, &listed);
        assert!(!backup_is_whole(&backup));
        put(&manifest, vec![b' '; (MAX_SMALL_DOC + 10) as usize]);
        assert!(!backup_is_whole(&backup));
        let (size, _) = digest_regular(&d, "session.json", &mut Budget::new(LIMITS)).unwrap();
        assert_eq!(size, "{\"version\":11}".len() as u64);

        let d = react_native_folder();
        let backups = d.join(BACKUPS_DIR);
        for n in 0..(MAX_CANDIDATES + 5) {
            fs::create_dir_all(backups.join(format!("{PARTIAL_PREFIX}react-native-{n:04}")))
                .unwrap();
        }
        assert_eq!(reusable(&backups, &listing(&d)).unwrap(), None);

        let d = folder_with(&[
            ("a.json", "{}"),
            ("b.json", "{}"),
            ("c.json", "{}"),
            ("d.json", "{}"),
        ]);
        let seen: Vec<_> = scan_up_to(&d, 3).unwrap().collect();
        assert!(seen.len() == 4 && seen[3].is_err());
        assert_eq!(scan_up_to(&d, 10).unwrap().count(), 4);

        let d = Temp::new();
        for n in 0..4 {
            fs::create_dir(d.join(format!("{PARTIAL_PREFIX}react-native-{n}"))).unwrap();
        }
        let err = clear_partials_within(&d, 2).unwrap_err();
        assert!(err.contains("after 2 entries") && err.contains("weren't checked"));
        assert_eq!(fs::read_dir(&d).unwrap().count(), 2);

        let d = folder_with(&[("session.json", "{}")]);
        let long = "x".repeat(200);
        for n in 0..4000 {
            fs::write(d.join(format!("{long}-{n:04}.json")), "{}").unwrap();
        }
        assert!(
            adopt_now(&d)
                .unwrap_err()
                .contains("over what a start reads back")
        );
        assert!(!d.join(ADOPTED_FILE).exists() && !adopted(&d));

        let d = folder_with(&[("session.json", "{\"version\":11}")]);
        let mut made = 0;
        let at = loop {
            fs::write(d.join(format!("junk-{made:03}.txt")), "").unwrap();
            made += 1;
            let at = fs::read_dir(&d)
                .unwrap()
                .position(|e| e.unwrap().file_name() == "session.json")
                .unwrap();
            if at > 0 {
                break at;
            }
        };
        assert!(
            !scan_up_to(&d, at)
                .unwrap()
                .flatten()
                .any(|e| e.file_name() == "session.json")
        );
        assert!(holds_a_session_within(&d, at).unwrap());
        fs::rename(d.join("session.json"), d.join("session-backup-1.json")).unwrap();
        let err = holds_a_session_within(&d, 0).unwrap_err();
        assert!(matches!(reason_of(&err), Some(Reason::TooMany { .. })));

        let d = Temp::new();
        for n in 0..=MAX_SCAN {
            fs::File::create(d.join(format!("junk-{n:05}"))).unwrap();
        }
        assert_eq!(
            take_dir(&d).unwrap_err().reason,
            Reason::TooMany {
                folder: d.to_path_buf(),
                limit: MAX_SCAN
            }
        );
        assert_clean(&d);
        put(d.join("session.json"), "{\"version\":11}");
        assert!(matches!(
            take_dir(&d).unwrap_err().reason,
            Reason::TooMany { .. }
        ));
        assert!(!d.join(BACKUPS_DIR).exists() && !adopted(&d));
    }

    #[test]
    fn size_growth_dir_sync_and_candidate_budgets() {
        let lim = |document, total| Limits { document, total };
        let run_grow = |dir: &Path| {
            let fs_fault = FaultFs {
                grow_on_fsync: Some((dir.join("sync-state.nns"), AtomicBool::new(false))),
                fail_dir_sync: None,
            };
            take_lim(dir, &fs_fault, 32, 4096)
        };

        let d = react_native_folder();
        grow_sync_state(&d);
        let started = Instant::now();
        assert_eq!(
            take_dir(&d).unwrap_err().reason,
            too_large(d.join("sync-state.nns"), 1 << 40, MAX_DOCUMENT, false)
        );
        assert!(started.elapsed() < Duration::from_secs(30));
        assert_eq!(
            fs::read_dir(d.join(BACKUPS_DIR)).map_or(0, |e| e.count()),
            0
        );
        assert!(!d.join(ADOPTED_FILE).exists());

        let d = react_native_folder();
        let err = take_lim(&d, &RealFs, 1024, 40).unwrap_err();
        assert!(matches!(
            err.reason,
            Reason::TooLarge {
                whole_copy: true,
                limit: 40,
                ..
            }
        ));
        assert_clean(&d);
        assert!(
            Adoption::at(3)
                .take_within(&RealFs, &d, lim(1024, 4096))
                .is_ok()
        );

        let d = react_native_folder();
        let err = run_grow(&d).unwrap_err();
        assert_eq!(
            err.reason,
            too_large(d.join("sync-state.nns"), 69, 32, false)
        );
        assert!(err.cleanup.is_none());
        assert_clean(&d);

        let d = react_native_folder();
        let older = d.join(BACKUPS_DIR).join("react-native-1");
        put(older.join("note.txt"), "an older copy");
        assert!(run_grow(&d).is_err());
        assert_eq!(sorted_names(&d.join(BACKUPS_DIR)), ["react-native-1"]);
        assert_eq!(text(older.join("note.txt")), "an older copy");

        use std::io::Write;
        let d = folder_with(&[("sync-state.nns", "state")]);
        let target = d.join("sync-state.nns");
        let (file, declared) = open_regular(&d, "sync-state.nns").unwrap();
        assert_eq!(declared, 5);
        fs::OpenOptions::new()
            .append(true)
            .open(&target)
            .unwrap()
            .write_all(&[b'x'; 100])
            .unwrap();
        let mut budget = Budget::new(lim(16, 1024));
        let mut sink = Vec::new();
        let err = budget
            .stream_open(file, declared, &target, &mut sink)
            .unwrap_err();
        assert_eq!(
            reason_of(&err),
            Some(Reason::Grew {
                path: target,
                limit: 16
            })
        );
        assert_eq!((sink.len(), budget.used, budget.allowance()), (16, 17, 16));

        for fail_root in [true, false] {
            let d = react_native_folder();
            let before = snapshot(&d);
            let fs_fault = FaultFs {
                fail_dir_sync: Some(if fail_root {
                    d.to_path_buf()
                } else {
                    d.join(BACKUPS_DIR)
                }),
                ..FaultFs::default()
            };
            let refusal = need(&d, None).take(&fs_fault, &d).unwrap_err();
            if fail_root {
                assert!(matches!(refusal.reason, Reason::NotSaved { .. }));
                assert!(
                    refusal
                        .cleanup
                        .as_deref()
                        .is_some_and(|c| c.contains("syncing"))
                );
                assert!(matches!(decide(&d, true), Prepared::Needed(_)));
            } else {
                assert!(refusal.cleanup.is_none());
            }
            assert_clean(&d);
            assert_eq!(snapshot(&d), before);
        }

        for mutate_copy in [false, true] {
            let d = react_native_folder();
            let first = adopt_at(&d, 5);
            fs::remove_file(d.join(ADOPTED_FILE)).unwrap();
            let backups = d.join(BACKUPS_DIR);
            for n in 0..MAX_CANDIDATES {
                let cand = backups.join(format!("{PARTIAL_PREFIX}react-native-9{n}"));
                copy_tree(&first.backup, &cand);
                if mutate_copy {
                    put(cand.join("sync-state.nns"), "STATE");
                }
            }
            let one_copy: u64 = read_manifest(&first.backup)
                .unwrap()
                .0
                .iter()
                .map(|f| f.size)
                .sum();
            let mut budget = if mutate_copy {
                put(first.backup.join("sync-state.nns"), "STATE");
                Budget::new(lim(1024, one_copy * 2))
            } else {
                put(d.join("session.json"), "{\"version\":12}");
                Budget::new(LIMITS)
            };
            assert_eq!(
                reusable_within(&backups, &listing(&d), &mut budget).unwrap(),
                None
            );
            assert!(if mutate_copy {
                budget.used > 0 && budget.used <= one_copy * 2
            } else {
                budget.used == 0
            });
        }
    }

    #[gpui::test]
    fn the_drawn_dialog_quits_after_as_many_copies_as_the_mac_asks(cx: &mut gpui::TestAppContext) {
        let (heard, mut visual) = ask_drawn(cx);
        visual.simulate_keystrokes("tab tab");
        for _ in 0..MAX_ASKS - 1 {
            visual.simulate_keystrokes("space");
        }
        visual.run_until_parked();
        assert!(heard.borrow().is_empty());
        visual.simulate_keystrokes("space");
        expect_heard(&heard, &mut visual, Answer::Quit);
    }

    #[gpui::test]
    fn the_drawn_dialog_continues_and_closes(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.set_quit_mode(gpui::QuitMode::LastWindowClosed));
        let (heard, mut visual) = ask_drawn(cx);
        assert_eq!(quit_mode(cx), gpui::QuitMode::Explicit);
        visual.simulate_keystrokes("tab space");
        expect_heard(&heard, &mut visual, Answer::ContinueWithoutBackup);
        assert!(cx.update(|cx| cx.windows().is_empty()));
        assert_eq!(quit_mode(cx), gpui::QuitMode::LastWindowClosed);
    }

    #[gpui::test]
    fn the_quit_mode_holds_until_a_closed_dialog_is_gone(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.set_quit_mode(gpui::QuitMode::LastWindowClosed));
        let (heard, mut visual) = ask_drawn(cx);
        assert!(visual.simulate_close());
        expect_heard(&heard, &mut visual, Answer::Quit);
        assert_eq!(quit_mode(cx), gpui::QuitMode::Explicit);
        visual.update(|window, _| window.remove_window());
        visual.run_until_parked();
        assert_eq!(quit_mode(cx), gpui::QuitMode::LastWindowClosed);
    }

    #[gpui::test]
    fn a_dialog_removed_without_an_answer_quits(cx: &mut gpui::TestAppContext) {
        let (heard, mut visual) = ask_drawn(cx);
        visual.update(|window, _| window.remove_window());
        expect_heard(&heard, &mut visual, Answer::Quit);
    }

    #[test]
    fn dialog_copy_refusal_choices_early_partial_cleanup_and_hidden_start() {
        use ardia_ui::primitives::controls::ButtonKind;
        let (dir, refusal) = refused_folder();
        let dialog = refusal_dialog(&refusal);
        let spec = refusal_alert(&dialog);
        let p = spec.paragraphs();
        let paras: Vec<&str> = p.iter().map(AsRef::as_ref).collect();
        assert_eq!(dialog.title, SKIP_TITLE);
        assert_eq!(spec.title.as_ref(), SKIP_TITLE);
        assert_eq!(spec.detail.as_ref(), dialog.detail);
        assert_eq!(
            paras,
            [refusal.reason.plain().as_str(), SKIP_DETAIL, SKIP_WARNING]
        );
        let buttons: Vec<_> = spec
            .buttons
            .iter()
            .map(|b| (b.label.as_ref(), b.kind))
            .collect();
        assert_eq!(
            buttons,
            [
                (QUIT_BUTTON, ButtonKind::Primary),
                (CONTINUE_BUTTON, ButtonKind::Destructive),
                (COPY_BUTTON, ButtonKind::Plain),
            ]
        );
        assert_eq!((spec.default, spec.cancel), (0, 0));
        assert_eq!(
            start_failure_line(SKIP_TITLE, SKIP_DETAIL),
            format!("{SKIP_TITLE}\n\n{SKIP_DETAIL}")
        );
        assert!(dialog.detail.starts_with(&format!(
            "\u{201C}{}\u{201D} is 1099.5 GB, larger than the 250 MB Ardia can copy from one file.",
            dir.join("sync-state.nns").display()
        )));
        assert!(
            dialog.detail.ends_with(SKIP_WARNING) && !dialog.detail.to_lowercase().contains("mac")
        );
        assert_eq!(
            dialog.buttons,
            [
                (QUIT_BUTTON, Choice::Quit),
                (CONTINUE_BUTTON, Choice::ContinueWithoutBackup),
                (COPY_BUTTON, Choice::CopyDetails),
            ]
        );
        let reasons = [
            (
                Reason::TooMany {
                    folder: "/x/Chromium".into(),
                    limit: MAX_SCAN,
                },
                "\u{201C}/x/Chromium\u{201D} holds more than 16384 items, too many for Ardia to look through.",
            ),
            (
                Reason::Unreadable {
                    path: "/x/session.json".into(),
                    problem: "Permission denied".into(),
                },
                "Ardia couldn't read \u{201C}/x/session.json\u{201D}: Permission denied.",
            ),
            (
                too_large("/x/a.json".into(), 5, MAX_BACKUP, true),
                "Your tabs and settings take up more than the 1 GB Ardia can copy. It reached that limit at \u{201C}/x/a.json\u{201D}.",
            ),
        ];
        for (reason, expected) in reasons {
            assert_eq!(reason.plain(), expected);
        }

        let run_host = |answers: &[Choice]| {
            let (d, c) = (oversized_folder(), Temp::new());
            let mut host = FakeHost {
                answers: answers.to_vec(),
                ..FakeHost::default()
            };
            let before = (snapshot(&d), walk(&d, false));
            let res = start_with(&d, &c, Some(&mut host));
            (d, c, host, before, res)
        };

        let (d, c, host, (before, _), res) = run_host(&[Choice::Quit]);
        assert_eq!(
            (refuse_without_backup(&res.unwrap_err()), host.asked.len()),
            (4, 1)
        );
        assert_clean(&d);
        assert_eq!(snapshot(&d), before);
        let counts = take_pending(&pending_path(&c, &d), Some("e1"));
        assert!(counts[ADOPTION_FAILURES] == 1 && counts[INCOMPLETE_READS] == 1);
        assert!(counts.get(SKIPPED_BACKUPS).is_none());

        let (d, c, _, before, res) = run_host(&[Choice::ContinueWithoutBackup]);
        assert!(matches!(res, Ok(None)));
        assert_eq!((snapshot(&d), walk(&d, false)), before);
        let pending = pending_path(&c, &d);
        let cache_files: Vec<_> = walk(&c, false).into_iter().map(|(r, _)| r).collect();
        assert_eq!(
            cache_files,
            [pending.file_name().unwrap().to_string_lossy().into_owned()]
        );
        assert_eq!(take_pending(&pending, Some("e1"))[SKIPPED_BACKUPS], 1);
        assert!(matches!(decide(&d, true), Prepared::Needed(_)));
        let mut next = FakeHost::default();
        assert!(start_with(&d, &c, Some(&mut next)).is_err() && next.asked.len() == 1);

        let (d, _, host, _, res) = run_host(&[Choice::CopyDetails, Choice::Quit]);
        assert!(res.is_err() && host.asked.len() == 2 && host.copied.len() == 1);
        let copied = &host.copied[0];
        assert!(
            copied.contains("Kind: document_too_large")
                && copied.contains(&format!("Data folder: {}", d.display()))
                && copied.contains("sync-state.nns")
                && !d.join(ADOPTED_FILE).exists()
        );

        let (d, c) = (oversized_folder(), Temp::new());
        assert!(start_with(&d, &c, None).is_err() && !d.join(ADOPTED_FILE).exists());
        fs::remove_file(d.join("telemetry.json")).unwrap();
        let crate::cli::CliOutcome::Run(config) = crate::cli::parse(
            [
                "ardia".into(),
                "--data-dir".into(),
                d.as_os_str().to_owned(),
                "--background".into(),
            ],
            &|_| None,
        ) else {
            panic!("no launch config");
        };
        let err = crate::boot::take_adoption(need(&d, None), &config).unwrap_err();
        assert_eq!(
            (err.data_dir.as_path(), err.reason.kind()),
            (d.0.path(), "document_too_large")
        );

        let d = react_native_folder();
        let backups = d.join(BACKUPS_DIR);
        let stuck = backups.join(format!("{PARTIAL_PREFIX}react-native-1"));
        let loose = backups.join(format!("{PARTIAL_PREFIX}react-native-2"));
        let kept = backups.join("react-native-0");
        for folder in [&stuck, &loose, &kept] {
            put(folder.join("session.json"), "half");
        }
        grow_sync_state(&d);
        #[cfg(unix)]
        let refusal = with_mode(&stuck, 0o500, || take_dir(&d)).unwrap_err();
        #[cfg(not(unix))]
        let refusal = take_dir(&d).unwrap_err();
        assert!(
            matches!(refusal.reason, Reason::TooLarge { .. }) && !loose.exists() && kept.exists()
        );
        #[cfg(unix)]
        assert!(
            refusal
                .cleanup
                .as_deref()
                .is_some_and(|c| c.contains("react-native-1"))
        );
    }

    #[test]
    fn start_counts_and_sharing_consent_rules() {
        let pair = |ep: Option<&str>| {
            let (d, c) = (react_native_folder(), Temp::new());
            if let Some(ep) = ep {
                write_telemetry(&d, ep, true, None);
            }
            (d, c)
        };

        let (d, c) = pair(Some("period-a"));
        assert!(need(&d, Some(&c)).take(&RealFs, &d).is_ok());
        let counts = take_pending(&pending_path(&c, &d), Some("period-a"));
        assert!(counts[ADOPTIONS] == 1 && counts.get(REUSES).is_none());

        let (d, c) = pair(Some("e1"));
        let pending = PendingCounts::under(&c, &d).unwrap();
        let take = |ep| take_pending(&pending.path, ep);
        assert!(pending.path.starts_with(&c) && pending.path != pending_path(&c, &d.join("other")));
        assert!(
            pending.record(INCOMPLETE_READS).unwrap() && pending.record(INCOMPLETE_READS).unwrap()
        );
        assert!(
            pending.record(ADOPTION_FAILURES).unwrap() && pending.record("made_up_field").is_err()
        );
        assert!(take(None).is_empty() && pending.path.exists());
        let counts = take(Some("e1"));
        assert!(counts[INCOMPLETE_READS] == 2 && counts[ADOPTION_FAILURES] == 1);
        assert!(!pending.path.exists() && take(Some("e1")).is_empty());

        assert!(pending.record(INCOMPLETE_READS).unwrap());
        assert!(take(Some("e2")).is_empty() && !pending.path.exists());

        assert!(pending.record(INCOMPLETE_READS).unwrap());
        write_telemetry(&d, "e2", true, None);
        assert!(
            PendingCounts::under(&c, &d)
                .unwrap()
                .record(ADOPTION_FAILURES)
                .unwrap()
        );
        let counts = take(Some("e2"));
        assert!(counts.len() == 1 && counts[ADOPTION_FAILURES] == 1);

        for (ver, expected) in [
            (PENDING_VERSION + 1, None),
            (PENDING_VERSION, Some(MAX_PENDING)),
        ] {
            write_json(
                &pending.path,
                &json!({ "version": ver, "epoch": "e1", "counts": { INCOMPLETE_READS: 1u64 << 40, "page_url": 3 } }),
            );
            let counts = take(Some("e1"));
            assert_eq!(
                (
                    counts.get(INCOMPLETE_READS).and_then(Value::as_u64),
                    counts.len(),
                ),
                (expected, usize::from(expected.is_some()))
            );
        }

        let (d, c) = pair(None);
        assert_eq!(sharing_epoch(&d), None);
        write_telemetry(&d, "e1", true, None);
        let before = snapshot(&d);
        assert_eq!(sharing_epoch(&d).as_deref(), Some("e1"));
        assert_eq!(snapshot(&d), before);
        let pending = PendingCounts::under(&c, &d).unwrap();

        let now = now_ms() as i64;
        for (epoch, on, watch, ep_out) in [
            ("e1", false, None, None),
            ("e2", true, None, Some("e2")),
            ("e1", true, Some((now - 2_000, now - 1)), None),
            ("period-w", true, Some((1_000, 2_000)), None),
            (
                "period-w",
                true,
                Some((now - 1_000, now + 86_400_000)),
                Some("period-w"),
            ),
        ] {
            write_telemetry(&d, epoch, on, watch);
            assert!(!pending.record(ADOPTION_FAILURES).unwrap());
            assert_eq!(sharing_epoch(&d).as_deref(), ep_out);
        }
        assert!(!pending.path.exists());
        write_telemetry(&d, "e1", true, None);
        assert!(pending.record(ADOPTION_FAILURES).unwrap());
    }
}
