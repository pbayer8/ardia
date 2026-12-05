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
    crate::webui_import::RECOVERIES,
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

fn real_dir(path: &Path) -> std::io::Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => Ok(meta.file_type().is_dir()),
        Err(problem) if problem.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(problem) => Err(problem),
    }
}

fn regular_file(path: &Path) -> std::io::Result<bool> {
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

fn open_regular(root: &Path, relative: &str) -> std::io::Result<(std::fs::File, u64)> {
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

fn read_regular(root: &Path, relative: &str) -> std::io::Result<Vec<u8>> {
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

fn create_new(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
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

fn backups_folder(data_dir: &Path) -> std::io::Result<(PathBuf, bool)> {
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

fn now_ms() -> u128 {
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

    fn folder_with(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (name, body) in files {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, body).unwrap();
        }
        dir
    }

    fn adopt_now(dir: &Path) -> Result<Adopted, String> {
        match prepare(dir, true) {
            Prepared::Needed(adoption) => adoption
                .take(&RealFs, dir)
                .map_err(|problem| problem.to_string()),
            other => Err(format!("{other:?}")),
        }
    }

    fn react_native_folder() -> tempfile::TempDir {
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

    #[test]
    fn a_react_native_folder_is_copied_once_with_the_engine_preferences() {
        let dir = react_native_folder();
        let Ok(Adopted { backup, files, .. }) = adopt_now(dir.path()) else {
            panic!("not adopted");
        };
        assert_eq!(files, 7);
        assert_eq!(
            std::fs::read_to_string(backup.join("session.json")).unwrap(),
            "{\"version\":11}"
        );
        assert!(backup.join("sync-state.nns").is_file());
        assert!(backup.join("Chromium/Local State").is_file());
        assert!(backup.join("Chromium/Default/Secure Preferences").is_file());
        assert!(backup.join("Chromium/Profile p-1/Preferences").is_file());
        assert!(!backup.join("Chromium/Default/Cookies").exists());
        assert!(!backup.join("ardia.lock").exists());
        let marker: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.path().join(ADOPTED_FILE)).unwrap()).unwrap();
        assert_eq!(dir.path().join(marker["backup"].as_str().unwrap()), backup);
        let _ = std::fs::remove_file(dir.path().join(ENGINE_LOCK));
        assert_eq!(prepare(dir.path(), true), Prepared::AlreadyAdopted);
        let kept = std::fs::read_dir(dir.path().join(BACKUPS_DIR))
            .unwrap()
            .count();
        assert_eq!(kept, 1);
    }

    #[test]
    fn a_marker_whose_backup_is_gone_is_not_trusted() {
        let dir = react_native_folder();
        let Ok(Adopted { backup, .. }) = adopt_now(dir.path()) else {
            panic!("not adopted");
        };
        std::fs::remove_dir_all(&backup).unwrap();
        let _ = std::fs::remove_file(dir.path().join(ENGINE_LOCK));
        assert!(!adopted(dir.path()));
        assert!(adopt_now(dir.path()).is_ok());
    }

    #[test]
    fn a_marker_pointing_outside_the_backups_is_not_trusted() {
        let dir = folder_with(&[
            ("session.json", "{}"),
            (ADOPTED_FILE, "{\"backup\":\"../elsewhere\"}"),
        ]);
        assert!(!adopted(dir.path()));
    }

    #[test]
    fn the_react_native_files_are_left_as_they_were() {
        let dir = react_native_folder();
        adopt_now(dir.path()).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("session.json")).unwrap(),
            "{\"version\":11}"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("Chromium/Default/Preferences")).unwrap(),
            "{\"a\":1}"
        );
    }

    #[test]
    fn a_folder_with_only_session_backups_is_adopted() {
        let dir = folder_with(&[("session-backup-2.json", "{}"), ("plugins.json", "{}")]);
        assert!(matches!(
            adopt_now(dir.path()),
            Ok(Adopted { files: 2, .. })
        ));
    }

    #[test]
    fn a_backup_that_cant_be_written_stops_the_start_and_writes_no_marker() {
        let dir = folder_with(&[
            ("session.json", "{}"),
            (BACKUPS_DIR, "a file, not a folder"),
        ]);
        assert!(adopt_now(dir.path()).is_err());
        assert!(!dir.path().join(ADOPTED_FILE).exists());
        assert!(!adopted(dir.path()));
    }

    #[test]
    fn a_partial_backup_from_a_killed_start_is_replaced() {
        let dir = react_native_folder();
        let leftover = dir.path().join(BACKUPS_DIR).join(".partial-react-native-7");
        let older = dir.path().join(BACKUPS_DIR).join(".partial-react-native-3");
        for half in [&leftover, &older] {
            std::fs::create_dir_all(half).unwrap();
            std::fs::write(half.join("session.json"), "half").unwrap();
        }
        let adopted = Adoption::at(7).take(&RealFs, dir.path()).unwrap();
        assert!(!adopted.reused);
        assert!(!older.exists() && !leftover.exists());
        assert_eq!(
            std::fs::read_to_string(adopted.backup.join("session.json")).unwrap(),
            "{\"version\":11}"
        );
        assert!(super::adopted(dir.path()));
    }

    #[test]
    #[cfg(unix)]
    fn an_interrupted_backup_that_still_matches_the_documents_is_kept_not_copied_again() {
        let dir = react_native_folder();
        let first = Adoption::at(5).take(&RealFs, dir.path()).unwrap();
        std::fs::remove_file(dir.path().join(ADOPTED_FILE)).unwrap();
        let partial = dir
            .path()
            .join(BACKUPS_DIR)
            .join(format!("{PARTIAL_PREFIX}react-native-5"));
        std::fs::rename(&first.backup, &partial).unwrap();
        let inode = |path: &Path| {
            use std::os::unix::fs::MetadataExt;
            std::fs::metadata(path.join("session.json")).unwrap().ino()
        };
        let before = inode(&partial);
        let again = Adoption::at(9).take(&RealFs, dir.path()).unwrap();
        assert!(again.reused, "the killed start's whole copy is kept");
        assert_eq!(again.backup, first.backup);
        assert_eq!(inode(&again.backup), before, "renamed, not copied");
        assert!(super::adopted(dir.path()));
        std::fs::remove_file(dir.path().join(ADOPTED_FILE)).unwrap();
        let kept = Adoption::at(11).take(&RealFs, dir.path()).unwrap();
        assert!(
            kept.reused,
            "a finished backup without its marker is kept too"
        );
        assert_eq!(kept.backup, first.backup);
    }

    #[test]
    fn an_interrupted_backup_that_no_longer_matches_is_replaced() {
        let dir = react_native_folder();
        let first = Adoption::at(5).take(&RealFs, dir.path()).unwrap();
        std::fs::remove_file(dir.path().join(ADOPTED_FILE)).unwrap();
        std::fs::write(dir.path().join("session.json"), "{\"version\":12}").unwrap();
        let again = Adoption::at(9).take(&RealFs, dir.path()).unwrap();
        assert!(!again.reused);
        assert_ne!(again.backup, first.backup);
        assert_eq!(
            std::fs::read_to_string(again.backup.join("session.json")).unwrap(),
            "{\"version\":12}"
        );
    }

    #[test]
    fn scratch_and_fresh_folders_get_no_copy() {
        let scratch = folder_with(&[("session.json", "{}")]);
        assert_eq!(prepare(scratch.path(), false), Prepared::Scratch);
        assert!(!scratch.path().join(ADOPTED_FILE).exists());
        let fresh = folder_with(&[]);
        assert_eq!(prepare(fresh.path(), true), Prepared::Fresh);
        assert!(!fresh.path().join(BACKUPS_DIR).exists());
    }

    #[test]
    fn the_engine_lock_names_its_host_and_pid() {
        assert_eq!(
            lock_owner("studio.local-4242"),
            Some(("studio.local".into(), 4242))
        );
        assert_eq!(lock_owner("host-0"), None);
        assert_eq!(lock_owner("-12"), None);
        assert_eq!(lock_owner("nohyphen"), None);
    }

    #[test]
    fn only_ardia_executables_hold_the_lock() {
        assert!(is_app_executable(Path::new(
            "/Applications/Ardia.app/Contents/MacOS/Ardia"
        )));
        assert!(is_app_executable(Path::new(
            "/tmp/x/Ardia.app/Contents/MacOS/ardia"
        )));
        assert!(!is_app_executable(Path::new("/bin/sleep")));
        assert!(!is_app_executable(Path::new("/bin/zsh")));
    }

    #[test]
    fn a_start_writes_nothing_into_the_engine_folder() {
        let fresh = folder_with(&[]);
        assert_eq!(prepare(fresh.path(), true), Prepared::Fresh);
        assert!(!fresh.path().join(ENGINE_DIR).exists());
        let kept = react_native_folder();
        adopt_now(kept.path()).unwrap();
        assert!(std::fs::symlink_metadata(kept.path().join(ENGINE_LOCK)).is_err());
        let names: Vec<String> = std::fs::read_dir(kept.path().join(ENGINE_DIR))
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        let mut names = names;
        names.sort();
        assert_eq!(names, ["Default", "Local State", "Profile p-1"]);
    }

    #[test]
    fn a_marker_must_match_its_manifest_and_file_count() {
        let dir = react_native_folder();
        let Ok(Adopted { backup, files, .. }) = adopt_now(dir.path()) else {
            panic!("not adopted");
        };
        assert!(adopted(dir.path()));
        let marker_path = dir.path().join(ADOPTED_FILE);
        let marker: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&marker_path).unwrap()).unwrap();
        let mut fewer = marker.clone();
        fewer["files"] = serde_json::json!(files - 1);
        std::fs::write(&marker_path, serde_json::to_vec(&fewer).unwrap()).unwrap();
        assert!(
            !adopted(dir.path()),
            "a marker counting other files than the manifest"
        );
        std::fs::write(&marker_path, serde_json::to_vec(&marker).unwrap()).unwrap();
        assert!(adopted(dir.path()));
        let manifest = backup.join(MANIFEST_FILE);
        let mut listed: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&manifest).unwrap()).unwrap();
        let first = listed["files"][0].clone();
        listed["files"].as_array_mut().unwrap().pop();
        listed["files"].as_array_mut().unwrap().push(first);
        std::fs::write(&manifest, serde_json::to_vec(&listed).unwrap()).unwrap();
        assert!(
            !backup_is_whole(&backup),
            "a manifest listing one file twice"
        );
        assert!(
            !adopted(dir.path()),
            "a manifest that isn't the one the marker hashed"
        );
        let mut no_manifest = marker;
        no_manifest
            .as_object_mut()
            .unwrap()
            .remove("manifestSha256");
        std::fs::write(&marker_path, serde_json::to_vec(&no_manifest).unwrap()).unwrap();
        assert!(!adopted(dir.path()));
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_engine_folder_stops_the_backup() {
        use std::os::unix::fs::PermissionsExt;
        let dir = react_native_folder();
        let engine = dir.path().join(ENGINE_DIR);
        std::fs::set_permissions(&engine, std::fs::Permissions::from_mode(0o000)).unwrap();
        let taken = adopt_now(dir.path());
        std::fs::set_permissions(&engine, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(taken.is_err(), "{taken:?}");
        assert!(!dir.path().join(ADOPTED_FILE).exists());
    }

    #[test]
    fn the_engine_gate_is_only_for_scratch_instances() {
        let named = |name: &str| (name == TEST_ENGINE_GATE_ENV).then(|| "/tmp/gate".to_owned());
        assert_eq!(
            test_engine_gate(true, &named),
            Some(PathBuf::from("/tmp/gate"))
        );
        assert_eq!(test_engine_gate(false, &named), None);
        assert_eq!(test_engine_gate(true, &|_| None), None);
        assert_eq!(test_engine_gate(true, &|_| Some(String::new())), None);
    }

    #[test]
    fn a_backup_missing_a_file_or_with_a_changed_one_is_not_trusted() {
        let dir = react_native_folder();
        let Ok(Adopted { backup, .. }) = adopt_now(dir.path()) else {
            panic!("not adopted");
        };
        assert!(backup_is_whole(&backup));
        std::fs::remove_file(backup.join("session.json")).unwrap();
        assert!(!adopted(dir.path()));
        assert!(adopt_now(dir.path()).is_ok());
        let Some(newest) = std::fs::read_dir(dir.path().join(BACKUPS_DIR))
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| backup_is_whole(path))
            .max()
        else {
            panic!("no whole backup");
        };
        std::fs::write(newest.join("Chromium/Default/Preferences"), "{\"a\":2}").unwrap();
        assert!(!backup_is_whole(&newest));
        std::fs::write(newest.join("Chromium/Default/Preferences"), "{\"a\":1}").unwrap();
        assert!(backup_is_whole(&newest));
        std::fs::write(newest.join(MANIFEST_FILE), "{\"version\":2,\"files\":[{\"path\":\"../session.json\",\"size\":1,\"sha256\":\"x\"}]}").unwrap();
        assert!(!backup_is_whole(&newest));
    }

    #[cfg(unix)]
    #[test]
    fn a_lock_held_by_a_process_that_isnt_ardia_is_stale() {
        let dir = folder_with(&[("session.json", "{}")]);
        std::fs::create_dir_all(dir.path().join(ENGINE_DIR)).unwrap();
        let host = this_host().unwrap();
        let mut other = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        std::os::unix::fs::symlink(
            format!("{host}-{}", other.id()),
            dir.path().join(ENGINE_LOCK),
        )
        .unwrap();
        assert!(adopt_now(dir.path()).is_ok());
        other.kill().unwrap();
        other.wait().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_live_ardia_process_holding_the_lock_stops_the_start() {
        let dir = folder_with(&[("session.json", "{}")]);
        std::fs::create_dir_all(dir.path().join(ENGINE_DIR)).unwrap();
        let fake = tempfile::tempdir().unwrap();
        let executable = fake.path().join("Ardia");
        let copied = std::process::Command::new("cp")
            .arg("/bin/sleep")
            .arg(&executable)
            .status()
            .unwrap();
        assert!(copied.success(), "copying sleep as Ardia: {copied}");
        let mut other =
            crate::spawn::spawn(std::process::Command::new(&executable).arg("30")).unwrap();
        let exec_deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !executable_of(other.id()).is_some_and(|path| is_app_executable(&path)) {
            assert!(
                std::time::Instant::now() < exec_deadline,
                "the copied sleep never ran as Ardia: {:?}",
                executable_of(other.id())
            );
            std::thread::yield_now();
        }
        let host = this_host().unwrap();
        std::os::unix::fs::symlink(
            format!("{host}-{}", other.id()),
            dir.path().join(ENGINE_LOCK),
        )
        .unwrap();
        assert_eq!(
            prepare(dir.path(), true),
            Prepared::OtherAppRunning { pid: other.id() }
        );
        assert!(!dir.path().join(ADOPTED_FILE).exists());
        assert!(!dir.path().join(BACKUPS_DIR).exists());
        other.kill().unwrap();
        other.wait().unwrap();
        assert!(adopt_now(dir.path()).is_ok());
    }

    #[test]
    fn deciding_writes_nothing_until_the_folder_is_owned() {
        let dir = react_native_folder();
        let before: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name())
            .collect();
        let Prepared::Needed(adoption) = prepare(dir.path(), true) else {
            panic!("no adoption needed");
        };
        let after: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name())
            .collect();
        assert_eq!(
            before.len(),
            after.len(),
            "no Backups, no marker before ownership"
        );
        assert!(!dir.path().join(BACKUPS_DIR).exists());
        let taken = adoption.take(&RealFs, dir.path()).unwrap();
        assert!(!taken.reused);
        assert!(adopted(dir.path()));
        assert_eq!(prepare(dir.path(), true), Prepared::AlreadyAdopted);
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_backups_folder_is_refused_before_anything_is_cleaned_or_written() {
        let dir = react_native_folder();
        let elsewhere = tempfile::tempdir().unwrap();
        let precious = elsewhere.path().join(".partial-react-native-1");
        std::fs::create_dir_all(&precious).unwrap();
        std::fs::write(precious.join("keep.txt"), "mine").unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), dir.path().join(BACKUPS_DIR)).unwrap();
        let taken = adopt_now(dir.path());
        assert!(taken.is_err(), "{taken:?}");
        assert!(
            precious.join("keep.txt").exists(),
            "nothing behind the link was cleaned"
        );
        assert_eq!(std::fs::read_dir(elsewhere.path()).unwrap().count(), 1);
        assert!(!dir.path().join(ADOPTED_FILE).exists());
    }

    #[cfg(unix)]
    #[test]
    fn the_marker_is_staged_in_a_file_of_its_own_not_through_a_planted_link() {
        let dir = react_native_folder();
        let elsewhere = tempfile::tempdir().unwrap();
        let target = elsewhere.path().join("target");
        std::fs::write(&target, "untouched").unwrap();
        std::os::unix::fs::symlink(&target, dir.path().join(format!(".{ADOPTED_FILE}.partial")))
            .unwrap();
        adopt_now(dir.path()).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "untouched");
        assert!(adopted(dir.path()));
    }

    #[cfg(unix)]
    #[test]
    fn a_fifo_in_a_backup_fails_its_check_instead_of_blocking_it() {
        let dir = react_native_folder();
        let Ok(Adopted { backup, .. }) = adopt_now(dir.path()) else {
            panic!("not adopted");
        };
        let fifo = backup.join("session.json");
        std::fs::remove_file(&fifo).unwrap();
        let path = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
        let (sender, answer) = std::sync::mpsc::channel();
        let checked = backup;
        std::thread::spawn(move || {
            let _ = sender.send(backup_is_whole(&checked));
        });
        let whole = answer
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("the check blocked on a FIFO");
        assert!(!whole);
    }

    #[test]
    fn scratch_instances_adopt_only_when_a_test_asks() {
        let asked = |name: &str| (name == TEST_ADOPT_ENV).then(|| "1".to_owned());
        assert!(adopts(false, false, &|_| None));
        assert!(!adopts(true, true, &|_| None));
        assert!(adopts(true, true, &asked));
        assert!(
            !adopts(true, false, &asked),
            "a release copy never honours it"
        );
        assert!(!adopts(true, true, &|name| (name == TEST_ADOPT_ENV)
            .then(|| "0".to_owned())));
    }

    #[cfg(unix)]
    #[test]
    fn a_backup_file_swapped_for_a_link_is_not_trusted() {
        let dir = react_native_folder();
        let Ok(Adopted { backup, .. }) = adopt_now(dir.path()) else {
            panic!("not adopted");
        };
        let preferences = backup.join("Chromium/Default/Preferences");
        let elsewhere = tempfile::tempdir().unwrap();
        let outside = elsewhere.path().join("Preferences");
        std::fs::copy(&preferences, &outside).unwrap();
        std::fs::remove_file(&preferences).unwrap();
        std::os::unix::fs::symlink(&outside, &preferences).unwrap();
        assert!(
            !backup_is_whole(&backup),
            "a linked file with the same bytes"
        );
        assert!(!adopted(dir.path()));
    }

    #[cfg(unix)]
    #[test]
    fn a_backup_folder_swapped_for_a_link_is_not_trusted() {
        let dir = react_native_folder();
        let Ok(Adopted { backup, .. }) = adopt_now(dir.path()) else {
            panic!("not adopted");
        };
        let elsewhere = tempfile::tempdir().unwrap();
        let moved = elsewhere.path().join("copy");
        std::fs::rename(&backup, &moved).unwrap();
        std::os::unix::fs::symlink(&moved, &backup).unwrap();
        assert!(!adopted(dir.path()), "the whole backup behind a link");
        std::fs::remove_file(&backup).unwrap();
        std::fs::create_dir(&backup).unwrap();
        std::fs::rename(moved.join(MANIFEST_FILE), backup.join(MANIFEST_FILE)).unwrap();
        std::os::unix::fs::symlink(moved.join("Chromium"), backup.join("Chromium")).unwrap();
        for name in ["session.json", "sync-state.nns", "plugins.json"] {
            std::fs::rename(moved.join(name), backup.join(name)).unwrap();
        }
        assert!(
            !backup_is_whole(&backup),
            "a folder inside the backup behind a link"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_engine_file_is_not_copied_through_its_link() {
        let dir = react_native_folder();
        let elsewhere = tempfile::tempdir().unwrap();
        let outside = elsewhere.path().join("secret");
        std::fs::write(&outside, "not the profile's").unwrap();
        let preferences = dir.path().join("Chromium/Profile p-1/Preferences");
        std::fs::remove_file(&preferences).unwrap();
        std::os::unix::fs::symlink(&outside, &preferences).unwrap();
        let Ok(Adopted { backup, files, .. }) = adopt_now(dir.path()) else {
            panic!("not adopted");
        };
        assert_eq!(files, 6);
        assert!(!backup.join("Chromium/Profile p-1/Preferences").exists());
    }

    #[cfg(unix)]
    #[test]
    fn an_engine_file_whose_metadata_cant_be_read_stops_the_backup() {
        use std::os::unix::fs::PermissionsExt;
        let dir = react_native_folder();
        let profile = dir.path().join("Chromium/Default");
        std::fs::set_permissions(&profile, std::fs::Permissions::from_mode(0o000)).unwrap();
        let taken = adopt_now(dir.path());
        std::fs::set_permissions(&profile, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(
            taken.is_err(),
            "an unreadable profile isn't an empty one: {taken:?}"
        );
        assert!(!dir.path().join(ADOPTED_FILE).exists());
    }

    #[cfg(unix)]
    #[test]
    fn the_engine_lock_must_be_this_processs_in_the_folder_this_app_opens() {
        let dir = folder_with(&[("session.json", "{}")]);
        let engine = dir.path().join(ENGINE_DIR);
        std::fs::create_dir_all(&engine).unwrap();
        assert!(
            holds_engine_lock(dir.path(), &engine).is_err(),
            "no lock yet"
        );
        let host = this_host().unwrap();
        std::os::unix::fs::symlink(
            format!("{host}-{}", std::process::id()),
            dir.path().join(ENGINE_LOCK),
        )
        .unwrap();
        assert_eq!(holds_engine_lock(dir.path(), &engine), Ok(()));
        let elsewhere = tempfile::tempdir().unwrap();
        let other = holds_engine_lock(dir.path(), elsewhere.path());
        assert!(
            other
                .as_ref()
                .is_err_and(|why| why.contains("the engine took")),
            "a lock of ours, but Chromium took another folder: {other:?}"
        );
        std::fs::remove_file(dir.path().join(ENGINE_LOCK)).unwrap();
        std::os::unix::fs::symlink(format!("{host}-1"), dir.path().join(ENGINE_LOCK)).unwrap();
        assert!(
            holds_engine_lock(dir.path(), &engine).is_err(),
            "another pid's lock"
        );
    }

    #[test]
    fn a_session_made_after_the_early_check_is_still_adopted() {
        let dir = folder_with(&[("plugins.json", "{}")]);
        assert_eq!(other_app_holding(dir.path()), None);
        assert_eq!(
            decide(dir.path(), true),
            Prepared::Fresh,
            "no session at the early check"
        );
        std::fs::write(dir.path().join("session.json"), "{\"version\":11}").unwrap();
        assert!(
            matches!(decide(dir.path(), true), Prepared::Needed(_)),
            "deciding again at acquisition sees the session the React Native app made meanwhile"
        );
    }

    #[test]
    fn oversized_or_overlong_backups_are_bounded() {
        let dir = react_native_folder();
        let Ok(Adopted { backup, .. }) = adopt_now(dir.path()) else {
            panic!("not adopted");
        };
        let manifest = backup.join(MANIFEST_FILE);
        let mut listed: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&manifest).unwrap()).unwrap();
        let first = listed["files"][0].clone();
        let many: Vec<serde_json::Value> = (0..=MAX_ENTRIES).map(|_| first.clone()).collect();
        listed["files"] = serde_json::Value::Array(many);
        std::fs::write(&manifest, serde_json::to_vec(&listed).unwrap()).unwrap();
        assert!(
            !backup_is_whole(&backup),
            "more entries than a backup holds"
        );
        let big = vec![b' '; (MAX_SMALL_DOC + 10) as usize];
        std::fs::write(&manifest, big).unwrap();
        assert!(
            !backup_is_whole(&backup),
            "a manifest over the size cap isn't read whole"
        );
        let (size, _) =
            digest_regular(dir.path(), "session.json", &mut Budget::new(LIMITS)).unwrap();
        assert_eq!(size, "{\"version\":11}".len() as u64);
    }

    #[test]
    fn only_the_newest_few_interrupted_backups_are_looked_at() {
        let dir = react_native_folder();
        let backups = dir.path().join(BACKUPS_DIR);
        std::fs::create_dir_all(&backups).unwrap();
        for n in 0..(MAX_CANDIDATES + 5) {
            std::fs::create_dir_all(backups.join(format!("{PARTIAL_PREFIX}react-native-{n:04}")))
                .unwrap();
        }
        let sources = kept_sources(dir.path()).unwrap();
        let now = source_listing(dir.path(), &sources, LIMITS).unwrap();
        assert_eq!(reusable(&backups, &now).unwrap(), None);
    }

    #[test]
    fn a_scan_stops_at_its_limit_with_an_error() {
        let dir = folder_with(&[
            ("a.json", "{}"),
            ("b.json", "{}"),
            ("c.json", "{}"),
            ("d.json", "{}"),
        ]);
        let seen: Vec<std::io::Result<std::fs::DirEntry>> =
            scan_up_to(dir.path(), 3).unwrap().collect();
        assert_eq!(seen.len(), 4, "three entries, then one error, then nothing");
        assert!(seen[3].is_err());
        assert_eq!(scan_up_to(dir.path(), 10).unwrap().count(), 4);
    }

    #[test]
    fn a_manifest_a_start_couldnt_read_back_is_never_published() {
        let dir = folder_with(&[("session.json", "{}")]);
        let long = "x".repeat(200);
        for n in 0..4000 {
            std::fs::write(dir.path().join(format!("{long}-{n:04}.json")), "{}").unwrap();
        }
        let taken = adopt_now(dir.path());
        assert!(
            taken
                .as_ref()
                .is_err_and(|why| why.contains("over what a start reads back")),
            "{taken:?}"
        );
        assert!(!dir.path().join(ADOPTED_FILE).exists());
        assert!(!adopted(dir.path()));
    }

    fn read_dir_names(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect()
    }

    fn backups_kept(dir: &Path) -> usize {
        std::fs::read_dir(dir.join(BACKUPS_DIR)).map_or(0, |entries| entries.count())
    }

    #[test]
    fn a_session_past_where_the_scan_stops_is_still_found() {
        let dir = folder_with(&[("session.json", "{\"version\":11}")]);
        let mut made = 0;
        let at = loop {
            std::fs::write(dir.path().join(format!("junk-{made:03}.txt")), "").unwrap();
            made += 1;
            let names = read_dir_names(dir.path());
            let at = names
                .iter()
                .position(|name| name == "session.json")
                .unwrap();
            if at > 0 {
                break at;
            }
        };
        assert!(
            !scan_up_to(dir.path(), at)
                .unwrap()
                .filter_map(|entry| entry.ok())
                .any(|entry| entry.file_name() == "session.json"),
            "the scan stops before it reaches session.json"
        );
        assert!(holds_a_session_within(dir.path(), at).unwrap());
        std::fs::rename(
            dir.path().join("session.json"),
            dir.path().join("session-backup-1.json"),
        )
        .unwrap();
        let unsure = holds_a_session_within(dir.path(), 0);
        assert!(
            unsure
                .as_ref()
                .is_err_and(|problem| matches!(reason_of(problem), Some(Reason::TooMany { .. }))),
            "a scan cut short is an incomplete answer, not a fresh folder: {unsure:?}"
        );
    }

    #[test]
    fn a_folder_over_the_scan_limit_is_never_fresh() {
        let dir = tempfile::tempdir().unwrap();
        for n in 0..=MAX_SCAN {
            std::fs::File::create(dir.path().join(format!("junk-{n:05}"))).unwrap();
        }
        let Prepared::Needed(adoption) = decide(dir.path(), true) else {
            panic!("a folder too big to scan was taken for a fresh one");
        };
        let refused = adoption.take(&RealFs, dir.path());
        assert!(
            refused.as_ref().is_err_and(|refusal| matches!(
                &refusal.reason,
                Reason::TooMany { folder, limit } if folder == dir.path() && *limit == MAX_SCAN
            )),
            "{refused:?}"
        );
        assert!(!dir.path().join(BACKUPS_DIR).exists());
        assert!(!dir.path().join(ADOPTED_FILE).exists());
        std::fs::write(dir.path().join("session.json"), "{\"version\":11}").unwrap();
        let Prepared::Needed(adoption) = decide(dir.path(), true) else {
            panic!("the session wasn't found");
        };
        let refused = adoption.take(&RealFs, dir.path());
        assert!(
            refused
                .as_ref()
                .is_err_and(|refusal| matches!(refusal.reason, Reason::TooMany { .. })),
            "a backup that couldn't list every document refuses the start: {refused:?}"
        );
        assert!(!dir.path().join(BACKUPS_DIR).exists());
        assert!(!adopted(dir.path()));
    }

    #[test]
    fn a_missing_data_folder_is_fresh() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(decide(&dir.path().join("absent"), true), Prepared::Fresh);
    }

    #[test]
    fn an_oversized_document_is_refused_before_it_is_read() {
        let dir = react_native_folder();
        crate::sparse_files::grow(
            &std::fs::File::create(dir.path().join("sync-state.nns")).unwrap(),
            1 << 40,
        )
        .unwrap();
        let started = std::time::Instant::now();
        let Prepared::Needed(adoption) = decide(dir.path(), true) else {
            panic!("no adoption needed");
        };
        let refused = adoption.take(&RealFs, dir.path());
        assert!(
            refused.as_ref().is_err_and(|refusal| refusal.reason
                == Reason::TooLarge {
                    path: dir.path().join("sync-state.nns"),
                    size: 1 << 40,
                    limit: MAX_DOCUMENT,
                    whole_copy: false,
                }),
            "{refused:?}"
        );
        assert!(
            started.elapsed() < std::time::Duration::from_secs(30),
            "a terabyte was read before it was refused"
        );
        assert_eq!(backups_kept(dir.path()), 0);
        assert!(!dir.path().join(ADOPTED_FILE).exists());
    }

    #[test]
    fn a_copy_over_its_total_is_refused() {
        let dir = react_native_folder();
        let Prepared::Needed(adoption) = decide(dir.path(), true) else {
            panic!("no adoption needed");
        };
        let limits = Limits {
            document: 1024,
            total: 40,
        };
        let refused = adoption.take_within(&RealFs, dir.path(), limits);
        assert!(
            refused.as_ref().is_err_and(|refusal| matches!(
                refusal.reason,
                Reason::TooLarge {
                    whole_copy: true,
                    limit: 40,
                    ..
                }
            )),
            "{refused:?}"
        );
        assert!(!dir.path().join(BACKUPS_DIR).exists());
        assert!(!dir.path().join(ADOPTED_FILE).exists());
        let roomy = Limits {
            document: 1024,
            total: 4096,
        };
        assert!(
            Adoption::at(3)
                .take_within(&RealFs, dir.path(), roomy)
                .is_ok()
        );
    }

    struct GrowsOnFirstFsync {
        grows: PathBuf,
        done: std::sync::atomic::AtomicBool,
    }

    impl Durable for GrowsOnFirstFsync {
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
            if !self.done.swap(true, std::sync::atomic::Ordering::SeqCst) {
                use std::io::Write;
                std::fs::OpenOptions::new()
                    .append(true)
                    .open(&self.grows)?
                    .write_all(&[b'x'; 64])?;
            }
            RealFs.fsync(path)
        }
        fn rename(&self, from: &Path, to: &Path) -> std::io::Result<()> {
            RealFs.rename(from, to)
        }
        fn fsync_dir(&self, dir: &Path) -> std::io::Result<()> {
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

    #[test]
    fn a_document_that_grows_after_it_was_listed_is_refused_at_the_copy() {
        let dir = react_native_folder();
        let Prepared::Needed(adoption) = decide(dir.path(), true) else {
            panic!("no adoption needed");
        };
        let fs = GrowsOnFirstFsync {
            grows: dir.path().join("sync-state.nns"),
            done: std::sync::atomic::AtomicBool::new(false),
        };
        let limits = Limits {
            document: 32,
            total: 4096,
        };
        let refused = adoption.take_within(&fs, dir.path(), limits);
        assert!(
            refused.as_ref().is_err_and(|refusal| refusal.reason
                == Reason::TooLarge {
                    path: dir.path().join("sync-state.nns"),
                    size: 69,
                    limit: 32,
                    whole_copy: false,
                }
                && refusal.cleanup.is_none()),
            "{refused:?}"
        );
        assert!(
            !dir.path().join(BACKUPS_DIR).exists(),
            "the partial copy and the Backups folder this start made are removed"
        );
        assert!(!dir.path().join(ADOPTED_FILE).exists());
    }

    #[test]
    fn a_stream_stops_at_its_allowance_when_the_file_grows_after_it_was_measured() {
        use std::io::Write;
        let dir = folder_with(&[("sync-state.nns", "state")]);
        let (file, declared) = open_regular(dir.path(), "sync-state.nns").unwrap();
        assert_eq!(declared, 5);
        std::fs::OpenOptions::new()
            .append(true)
            .open(dir.path().join("sync-state.nns"))
            .unwrap()
            .write_all(&[b'x'; 100])
            .unwrap();
        let mut budget = Budget::new(Limits {
            document: 16,
            total: 1024,
        });
        let mut sink = Vec::new();
        let streamed = budget.stream_open(
            file,
            declared,
            &dir.path().join("sync-state.nns"),
            &mut sink,
        );
        assert!(streamed.is_err_and(|problem| reason_of(&problem)
            == Some(Reason::Grew {
                path: dir.path().join("sync-state.nns"),
                limit: 16,
            })));
        assert_eq!(sink.len(), 16, "nothing past the limit is read");
    }

    struct FailsDirSync {
        dir: PathBuf,
    }

    impl Durable for FailsDirSync {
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
            RealFs.fsync(path)
        }
        fn rename(&self, from: &Path, to: &Path) -> std::io::Result<()> {
            RealFs.rename(from, to)
        }
        fn fsync_dir(&self, dir: &Path) -> std::io::Result<()> {
            if dir == self.dir {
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

    fn snapshot(dir: &Path) -> Vec<(String, Vec<u8>)> {
        let mut found = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(at) = stack.pop() {
            for entry in std::fs::read_dir(&at).unwrap() {
                let path = entry.unwrap().path();
                let relative = path
                    .strip_prefix(dir)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                if relative == BACKUPS_DIR || relative == ADOPTED_FILE {
                    continue;
                }
                if path.is_dir() {
                    stack.push(path);
                } else {
                    let size = std::fs::symlink_metadata(&path).unwrap().len();
                    let body = if size > 1 << 20 {
                        size.to_le_bytes().to_vec()
                    } else {
                        std::fs::read(&path).unwrap_or_default()
                    };
                    found.push((relative, body));
                }
            }
        }
        found.sort();
        found
    }

    #[test]
    fn a_marker_whose_final_sync_failed_is_removed_with_the_backup_it_names() {
        let dir = react_native_folder();
        let before = snapshot(dir.path());
        let Prepared::Needed(adoption) = decide(dir.path(), true) else {
            panic!("no adoption needed");
        };
        let fs = FailsDirSync {
            dir: dir.path().to_path_buf(),
        };
        let refused = adoption.take(&fs, dir.path());
        let Err(refusal) = refused else {
            panic!("the marker's sync failed but the start went on");
        };
        assert!(matches!(refusal.reason, Reason::NotSaved { .. }));
        assert!(
            refusal
                .cleanup
                .as_deref()
                .is_some_and(|cleanup| cleanup.contains("syncing")),
            "the cleanup's own sync failure is reported: {refusal:?}"
        );
        assert!(!dir.path().join(ADOPTED_FILE).exists());
        assert!(!dir.path().join(BACKUPS_DIR).exists());
        assert_eq!(snapshot(dir.path()), before);
        assert!(matches!(decide(dir.path(), true), Prepared::Needed(_)));
    }

    #[test]
    fn a_backups_sync_failure_after_the_copy_is_named_leaves_nothing_behind() {
        let dir = react_native_folder();
        let before = snapshot(dir.path());
        let Prepared::Needed(adoption) = decide(dir.path(), true) else {
            panic!("no adoption needed");
        };
        let fs = FailsDirSync {
            dir: dir.path().join(BACKUPS_DIR),
        };
        let refused = adoption.take(&fs, dir.path());
        assert!(
            refused
                .as_ref()
                .is_err_and(|refusal| refusal.cleanup.is_none()),
            "{refused:?}"
        );
        assert!(!dir.path().join(ADOPTED_FILE).exists());
        assert!(!dir.path().join(BACKUPS_DIR).exists());
        assert_eq!(snapshot(dir.path()), before);
    }

    #[test]
    fn a_failed_start_keeps_the_backups_that_were_already_there() {
        let dir = react_native_folder();
        let older = dir.path().join(BACKUPS_DIR).join("react-native-1");
        std::fs::create_dir_all(&older).unwrap();
        std::fs::write(older.join("note.txt"), "an older copy").unwrap();
        let Prepared::Needed(adoption) = decide(dir.path(), true) else {
            panic!("no adoption needed");
        };
        let fs = GrowsOnFirstFsync {
            grows: dir.path().join("sync-state.nns"),
            done: std::sync::atomic::AtomicBool::new(false),
        };
        let limits = Limits {
            document: 32,
            total: 4096,
        };
        assert!(adoption.take_within(&fs, dir.path(), limits).is_err());
        assert_eq!(
            read_dir_names(&dir.path().join(BACKUPS_DIR)),
            ["react-native-1"]
        );
        assert_eq!(
            std::fs::read_to_string(older.join("note.txt")).unwrap(),
            "an older copy"
        );
    }

    #[test]
    fn candidates_whose_listing_differs_are_never_hashed() {
        let dir = react_native_folder();
        let first = Adoption::at(5).take(&RealFs, dir.path()).unwrap();
        std::fs::remove_file(dir.path().join(ADOPTED_FILE)).unwrap();
        let backups = dir.path().join(BACKUPS_DIR);
        for n in 0..MAX_CANDIDATES {
            copy_tree(
                &first.backup,
                &backups.join(format!("{PARTIAL_PREFIX}react-native-9{n}")),
            );
        }
        std::fs::write(dir.path().join("session.json"), "{\"version\":12}").unwrap();
        let sources = kept_sources(dir.path()).unwrap();
        let now = source_listing(dir.path(), &sources, LIMITS).unwrap();
        let mut budget = Budget::new(LIMITS);
        assert_eq!(reusable_within(&backups, &now, &mut budget).unwrap(), None);
        assert_eq!(
            budget.used, 0,
            "no payload was read for a listing that differs"
        );
    }

    #[test]
    fn candidate_checks_share_one_read_budget() {
        let dir = react_native_folder();
        let first = Adoption::at(5).take(&RealFs, dir.path()).unwrap();
        std::fs::remove_file(dir.path().join(ADOPTED_FILE)).unwrap();
        let backups = dir.path().join(BACKUPS_DIR);
        let one_copy: u64 = first_listing(&first.backup)
            .iter()
            .map(|file| file.size)
            .sum();
        for n in 0..MAX_CANDIDATES {
            let candidate = backups.join(format!("{PARTIAL_PREFIX}react-native-9{n}"));
            copy_tree(&first.backup, &candidate);
            std::fs::write(candidate.join("sync-state.nns"), "STATE").unwrap();
        }
        std::fs::write(first.backup.join("sync-state.nns"), "STATE").unwrap();
        let sources = kept_sources(dir.path()).unwrap();
        let now = source_listing(dir.path(), &sources, LIMITS).unwrap();
        let mut budget = Budget::new(Limits {
            document: 1024,
            total: one_copy * 2,
        });
        assert_eq!(reusable_within(&backups, &now, &mut budget).unwrap(), None);
        assert!(
            budget.used <= one_copy * 2,
            "{} bytes read across {} candidates whose payload doesn't match",
            budget.used,
            MAX_CANDIDATES + 1
        );
        assert!(budget.used > 0);
    }

    fn first_listing(backup: &Path) -> Vec<Listed> {
        read_manifest(backup).unwrap().0
    }

    fn copy_tree(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let target = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_tree(&entry.path(), &target);
            } else {
                std::fs::copy(entry.path(), target).unwrap();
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

    fn sharing_on(dir: &Path, epoch: &str) {
        std::fs::write(
            dir.join("telemetry.json"),
            serde_json::json!({
                "version": 2,
                "sharing": true,
                "installId": "11111111-2222-4333-8444-555555555555",
                "decidedAt": 1,
                "askDoneAt": 1,
                "epoch": epoch
            })
            .to_string(),
        )
        .unwrap();
    }

    fn oversized_folder() -> tempfile::TempDir {
        let dir = react_native_folder();
        crate::sparse_files::grow(
            &std::fs::File::create(dir.path().join("sync-state.nns")).unwrap(),
            1 << 40,
        )
        .unwrap();
        sharing_on(dir.path(), "e1");
        dir
    }

    fn needed(dir: &Path, cache: &Path) -> Adoption {
        let startup = Startup {
            cache: Some(cache.to_path_buf()),
        };
        let Prepared::Needed(adoption) = decide_with(dir, true, startup) else {
            panic!("no adoption needed");
        };
        adoption
    }

    fn refused_folder() -> (tempfile::TempDir, Refusal) {
        let dir = oversized_folder();
        let Prepared::Needed(adoption) = decide(dir.path(), true) else {
            panic!("no adoption needed");
        };
        let refusal = adoption.take(&RealFs, dir.path()).unwrap_err();
        (dir, refusal)
    }

    fn counts_in(cache: &Path, dir: &Path) -> PendingCounts {
        PendingCounts::under(cache, dir).expect("sharing is on")
    }

    fn start_with(
        dir: &Path,
        cache: &Path,
        host: Option<&mut dyn RefusalHost>,
    ) -> Result<Option<Adopted>, Refusal> {
        let pending = PendingCounts::under(cache, dir);
        take_or_ask(needed(dir, cache), &RealFs, dir, host, pending.as_ref())
    }

    fn every_file(dir: &Path) -> Vec<String> {
        let mut found = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(at) = stack.pop() {
            for entry in std::fs::read_dir(&at).unwrap() {
                let path = entry.unwrap().path();
                found.push(
                    path.strip_prefix(dir)
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                );
                if path.is_dir() {
                    stack.push(path);
                }
            }
        }
        found.sort();
        found
    }

    type Heard = std::rc::Rc<std::cell::RefCell<Vec<(Answer, bool)>>>;

    fn ask_drawn(cx: &mut gpui::TestAppContext) -> (Heard, gpui::VisualTestContext) {
        let (_dir, refusal) = refused_folder();
        let heard: Heard = Default::default();
        let recorded = heard.clone();
        cx.update(|cx| {
            ask_in_window(cx, refusal, None, move |answer, _, cx| {
                let dialog_readable = cx
                    .windows()
                    .into_iter()
                    .filter_map(|window| window.downcast::<ardia_ui::alert::AlertView>())
                    .all(|window| window.read_with(cx, |view, _| view.answered()).is_ok());
                recorded.borrow_mut().push((answer, dialog_readable));
            })
        });
        cx.run_until_parked();
        let window = cx
            .update(|cx| cx.windows().into_iter().next())
            .expect("the dialog opened");
        let visual = gpui::VisualTestContext::from_window(window, cx);
        (heard, visual)
    }

    #[gpui::test]
    fn the_drawn_dialog_quits_after_as_many_copies_as_the_mac_asks(cx: &mut gpui::TestAppContext) {
        let (heard, mut visual) = ask_drawn(cx);
        visual.simulate_keystrokes("tab tab");
        for _ in 0..MAX_ASKS - 1 {
            visual.simulate_keystrokes("space");
        }
        visual.run_until_parked();
        assert!(heard.borrow().is_empty(), "Copy Details keeps asking");
        visual.simulate_keystrokes("space");
        visual.run_until_parked();
        assert_eq!(*heard.borrow(), vec![(Answer::Quit, true)]);
    }

    #[gpui::test]
    fn the_drawn_dialog_continues_and_closes(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.set_quit_mode(gpui::QuitMode::LastWindowClosed));
        let (heard, mut visual) = ask_drawn(cx);
        assert_eq!(
            cx.update(|cx| cx.quit_mode()),
            gpui::QuitMode::Explicit,
            "closing the dialog can't end the app"
        );
        visual.simulate_keystrokes("tab space");
        visual.run_until_parked();
        assert_eq!(*heard.borrow(), vec![(Answer::ContinueWithoutBackup, true)]);
        assert!(cx.update(|cx| cx.windows().is_empty()), "the dialog closed");
        assert_eq!(
            cx.update(|cx| cx.quit_mode()),
            gpui::QuitMode::LastWindowClosed,
            "the app's own quit policy is back once answered"
        );
    }

    #[gpui::test]
    fn the_quit_mode_holds_until_a_closed_dialog_is_gone(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.set_quit_mode(gpui::QuitMode::LastWindowClosed));
        let (heard, mut visual) = ask_drawn(cx);
        assert!(
            visual.simulate_close(),
            "the close button closes the dialog"
        );
        visual.run_until_parked();
        assert_eq!(*heard.borrow(), vec![(Answer::Quit, true)]);
        assert_eq!(
            cx.update(|cx| cx.quit_mode()),
            gpui::QuitMode::Explicit,
            "answered from the close button, the dialog is still there"
        );
        visual.update(|window, _| window.remove_window());
        visual.run_until_parked();
        assert_eq!(
            cx.update(|cx| cx.quit_mode()),
            gpui::QuitMode::LastWindowClosed
        );
    }

    #[gpui::test]
    fn a_dialog_removed_without_an_answer_quits(cx: &mut gpui::TestAppContext) {
        let (heard, mut visual) = ask_drawn(cx);
        visual.update(|window, _| window.remove_window());
        visual.run_until_parked();
        assert_eq!(*heard.borrow(), vec![(Answer::Quit, true)]);
    }

    #[test]
    fn the_drawn_dialog_keeps_the_mac_choices_copy_and_keys() {
        use ardia_ui::primitives::controls::ButtonKind;
        let (_dir, refusal) = refused_folder();
        let dialog = refusal_dialog(&refusal);
        let spec = refusal_alert(&dialog);
        assert_eq!(spec.title.as_ref(), SKIP_TITLE);
        assert_eq!(spec.detail.as_ref(), dialog.detail);
        let paragraphs = spec.paragraphs();
        assert_eq!(paragraphs.len(), 3);
        assert_eq!(paragraphs[0].as_ref(), refusal.reason.plain());
        assert_eq!(paragraphs[1].as_ref(), SKIP_DETAIL);
        assert_eq!(paragraphs[2].as_ref(), SKIP_WARNING);
        let buttons: Vec<(&str, ButtonKind)> = spec
            .buttons
            .iter()
            .map(|button| (button.label.as_ref(), button.kind))
            .collect();
        assert_eq!(
            buttons,
            [
                (QUIT_BUTTON, ButtonKind::Primary),
                (CONTINUE_BUTTON, ButtonKind::Destructive),
                (COPY_BUTTON, ButtonKind::Plain),
            ]
        );
        assert_eq!((spec.default, spec.cancel), (0, 0), "Enter and Escape quit");
        assert_eq!(
            start_failure_line(SKIP_TITLE, SKIP_DETAIL),
            format!("{SKIP_TITLE}\n\n{SKIP_DETAIL}")
        );
    }

    #[test]
    fn the_dialog_names_the_reason_and_the_file_in_plain_words() {
        let (dir, refusal) = refused_folder();
        let dialog = refusal_dialog(&refusal);
        assert_eq!(dialog.title, SKIP_TITLE);
        assert!(
            dialog.detail.starts_with(&format!(
                "\u{201C}{}\u{201D} is 1099.5 GB, larger than the 250 MB Ardia can copy from one file.",
                dir.path().join("sync-state.nns").display()
            )),
            "{}",
            dialog.detail
        );
        assert!(dialog.detail.ends_with(SKIP_WARNING));
        assert_eq!(
            dialog.buttons,
            [
                (QUIT_BUTTON, Choice::Quit),
                (CONTINUE_BUTTON, Choice::ContinueWithoutBackup),
                (COPY_BUTTON, Choice::CopyDetails),
            ]
        );
        let many = Reason::TooMany {
            folder: PathBuf::from("/x/Chromium"),
            limit: MAX_SCAN,
        };
        assert_eq!(
            many.plain(),
            "\u{201C}/x/Chromium\u{201D} holds more than 16384 items, too many for Ardia to look through."
        );
        let unreadable = Reason::Unreadable {
            path: PathBuf::from("/x/session.json"),
            problem: "Permission denied".into(),
        };
        assert_eq!(
            unreadable.plain(),
            "Ardia couldn't read \u{201C}/x/session.json\u{201D}: Permission denied."
        );
        let whole = Reason::TooLarge {
            path: PathBuf::from("/x/a.json"),
            size: 5,
            limit: MAX_BACKUP,
            whole_copy: true,
        };
        assert_eq!(
            whole.plain(),
            "Your tabs and settings take up more than the 1 GB Ardia can copy. It reached that limit at \u{201C}/x/a.json\u{201D}."
        );
        assert!(!dialog.detail.to_lowercase().contains("mac"));
    }

    #[test]
    fn quit_refuses_and_leaves_the_profile_as_it_was() {
        let dir = oversized_folder();
        let before = snapshot(dir.path());
        let cache = tempfile::tempdir().unwrap();
        let mut host = FakeHost {
            answers: vec![Choice::Quit],
            ..FakeHost::default()
        };
        let started = start_with(dir.path(), cache.path(), Some(&mut host));
        let Err(refusal) = started else {
            panic!("Quit started anyway: {started:?}");
        };
        assert_eq!(refuse_without_backup(&refusal), 4);
        assert_eq!(host.asked.len(), 1);
        assert!(!dir.path().join(ADOPTED_FILE).exists());
        assert!(!dir.path().join(BACKUPS_DIR).exists());
        assert_eq!(snapshot(dir.path()), before);
        let counts = take_pending(&pending_path(cache.path(), dir.path()), Some("e1"));
        assert_eq!(counts[ADOPTION_FAILURES], 1);
        assert_eq!(counts[INCOMPLETE_READS], 1);
        assert!(counts.get(SKIPPED_BACKUPS).is_none());
    }

    #[test]
    fn continue_starts_this_time_without_a_backup_and_persists_no_skip() {
        let dir = oversized_folder();
        let before = snapshot(dir.path());
        let files_before = every_file(dir.path());
        let cache = tempfile::tempdir().unwrap();
        let mut host = FakeHost {
            answers: vec![Choice::ContinueWithoutBackup],
            ..FakeHost::default()
        };
        let started = start_with(dir.path(), cache.path(), Some(&mut host));
        assert!(
            matches!(started, Ok(None)),
            "Continue goes on in this start, with no backup: {started:?}"
        );
        assert_eq!(snapshot(dir.path()), before);
        assert_eq!(
            every_file(dir.path()),
            files_before,
            "no marker, no Backups, no skip record in the profile"
        );
        assert_eq!(
            every_file(cache.path()),
            [pending_path(cache.path(), dir.path())
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()],
            "only the counts wait in the cache folder"
        );
        assert_eq!(
            take_pending(&pending_path(cache.path(), dir.path()), Some("e1"))[SKIPPED_BACKUPS],
            1
        );
        assert!(
            matches!(decide(dir.path(), true), Prepared::Needed(_)),
            "the next start asks again"
        );
        let mut next = FakeHost::default();
        assert!(start_with(dir.path(), cache.path(), Some(&mut next)).is_err());
        assert_eq!(next.asked.len(), 1, "and it is asked again");
    }

    #[test]
    fn copy_details_copies_the_reason_and_asks_again() {
        let dir = oversized_folder();
        let cache = tempfile::tempdir().unwrap();
        let mut host = FakeHost {
            answers: vec![Choice::CopyDetails, Choice::Quit],
            ..FakeHost::default()
        };
        assert!(start_with(dir.path(), cache.path(), Some(&mut host)).is_err());
        assert_eq!(host.asked.len(), 2);
        assert_eq!(host.copied.len(), 1);
        let copied = &host.copied[0];
        assert!(copied.contains("Kind: document_too_large"), "{copied}");
        assert!(copied.contains(&format!("Data folder: {}", dir.path().display())));
        assert!(copied.contains("sync-state.nns"));
        assert!(!dir.path().join(ADOPTED_FILE).exists());
    }

    #[test]
    fn a_hidden_start_never_asks_and_refuses() {
        let dir = oversized_folder();
        let cache = tempfile::tempdir().unwrap();
        let started = start_with(dir.path(), cache.path(), None);
        assert!(started.is_err(), "{started:?}");
        assert!(!dir.path().join(ADOPTED_FILE).exists());
        std::fs::remove_file(dir.path().join("telemetry.json")).unwrap();
        let hidden = crate::cli::parse(
            [
                "ardia".into(),
                "--data-dir".into(),
                dir.path().as_os_str().to_owned(),
                "--background".into(),
            ],
            &|_| None,
        );
        let crate::cli::CliOutcome::Run(config) = hidden else {
            panic!("no launch config");
        };
        let Prepared::Needed(adoption) = decide(dir.path(), true) else {
            panic!("no adoption needed");
        };
        let refused = crate::boot::take_adoption(adoption, &config);
        assert!(
            refused
                .as_ref()
                .is_err_and(|refusal| refusal.data_dir == dir.path()
                    && refusal.reason.kind() == "document_too_large"),
            "a hidden start refuses, and take_adoption carries the refusal itself: {refused:?}"
        );
    }

    #[test]
    fn only_a_test_build_on_a_scratch_folder_answers_for_the_person() {
        let asked = |answer: &'static str| {
            move |name: &str| (name == TEST_REFUSAL_ANSWER_ENV).then(|| answer.to_owned())
        };
        assert_eq!(
            test_refusal_answer(true, &asked("continue")),
            Some(Choice::ContinueWithoutBackup)
        );
        assert_eq!(
            test_refusal_answer(true, &asked("quit")),
            Some(Choice::Quit)
        );
        assert_eq!(test_refusal_answer(true, &asked("maybe")), None);
        assert_eq!(test_refusal_answer(false, &asked("continue")), None);
        assert_eq!(test_refusal_answer(true, &|_| None), None);
        assert_eq!(
            test_refusal_answer_in(false, true, &asked("continue")),
            None,
            "a build without the test-build feature never honours it, whatever its bundle id"
        );
        assert!(
            crate::cli::test_hooks_allowed_for(true, false, Some(crate::cli::DEV_BUNDLE_ID)),
            "a signed dev copy on a scratch folder has test hooks, so the feature is what keeps it out"
        );
    }

    #[test]
    fn an_early_refusal_clears_every_partial_it_can_and_reports_the_rest() {
        let dir = react_native_folder();
        let backups = dir.path().join(BACKUPS_DIR);
        let stuck = backups.join(format!("{PARTIAL_PREFIX}react-native-1"));
        let loose = backups.join(format!("{PARTIAL_PREFIX}react-native-2"));
        let kept = backups.join("react-native-0");
        for folder in [&stuck, &loose, &kept] {
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(folder.join("session.json"), "half").unwrap();
        }
        crate::sparse_files::grow(
            &std::fs::File::create(dir.path().join("sync-state.nns")).unwrap(),
            1 << 40,
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&stuck, std::fs::Permissions::from_mode(0o500)).unwrap();
        }
        let Prepared::Needed(adoption) = decide(dir.path(), true) else {
            panic!("no adoption needed");
        };
        let refused = adoption.take(&RealFs, dir.path());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&stuck, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let Err(refusal) = refused else {
            panic!("an oversized folder was adopted");
        };
        assert!(matches!(refusal.reason, Reason::TooLarge { .. }));
        assert!(!loose.exists(), "a partial that could go went");
        assert!(kept.exists(), "a finished copy stays");
        #[cfg(unix)]
        assert!(
            refusal
                .cleanup
                .as_deref()
                .is_some_and(|cleanup| cleanup.contains("react-native-1")),
            "the partial that couldn't go is reported: {refusal:?}"
        );
    }

    #[test]
    fn a_partial_scan_cut_short_says_what_it_left_unchecked() {
        let dir = tempfile::tempdir().unwrap();
        for n in 0..4 {
            std::fs::create_dir(dir.path().join(format!("{PARTIAL_PREFIX}react-native-{n}")))
                .unwrap();
        }
        let cleared = clear_partials_within(dir.path(), 2);
        assert!(
            cleared
                .as_ref()
                .is_err_and(|problem| problem.contains("after 2 entries")
                    && problem.contains("weren't checked")),
            "{cleared:?}"
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    #[cfg(unix)]
    fn a_backups_folder_that_cant_be_looked_up_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let not_a_folder = dir.path().join("profile");
        std::fs::write(&not_a_folder, "a file where the profile should be").unwrap();
        let undone = Made::default().undo(&RealFs, &not_a_folder);
        assert!(
            undone
                .as_ref()
                .is_err_and(|problem| problem.contains(&format!(
                    "looking for {}",
                    not_a_folder.join(BACKUPS_DIR).display()
                ))),
            "{undone:?}"
        );
    }

    #[test]
    fn every_byte_read_is_charged_even_when_the_read_fails() {
        use std::io::Write;
        let dir = folder_with(&[("sync-state.nns", "state")]);
        let (file, declared) = open_regular(dir.path(), "sync-state.nns").unwrap();
        std::fs::OpenOptions::new()
            .append(true)
            .open(dir.path().join("sync-state.nns"))
            .unwrap()
            .write_all(&[b'x'; 100])
            .unwrap();
        let mut budget = Budget::new(Limits {
            document: 16,
            total: 1024,
        });
        let mut sink = Vec::new();
        assert!(
            budget
                .stream_open(
                    file,
                    declared,
                    &dir.path().join("sync-state.nns"),
                    &mut sink
                )
                .is_err()
        );
        assert_eq!(
            budget.used, 17,
            "the 16 bytes read and the byte that showed it grew"
        );
        assert_eq!(budget.allowance(), 16);
    }

    #[test]
    fn a_successful_adoption_is_counted_for_the_next_send() {
        let dir = react_native_folder();
        sharing_on(dir.path(), "period-a");
        let cache = tempfile::tempdir().unwrap();
        assert!(
            needed(dir.path(), cache.path())
                .take(&RealFs, dir.path())
                .is_ok()
        );
        let counts = take_pending(&pending_path(cache.path(), dir.path()), Some("period-a"));
        assert_eq!(counts[ADOPTIONS], 1);
        assert!(counts.get(REUSES).is_none());
    }

    #[test]
    fn start_counts_wait_outside_the_profile_until_a_start_may_send_them() {
        let dir = react_native_folder();
        sharing_on(dir.path(), "e1");
        let cache = tempfile::tempdir().unwrap();
        let pending = counts_in(cache.path(), dir.path());
        assert!(pending.path.starts_with(cache.path()));
        assert_ne!(
            pending.path,
            pending_path(cache.path(), &dir.path().join("other"))
        );
        assert!(pending.record(INCOMPLETE_READS).unwrap());
        assert!(pending.record(INCOMPLETE_READS).unwrap());
        assert!(pending.record(ADOPTION_FAILURES).unwrap());
        assert!(pending.record("made_up_field").is_err());
        assert!(take_pending(&pending.path, None).is_empty());
        assert!(
            pending.path.exists(),
            "a take without consent, like the drop when the period opens, keeps them"
        );
        let counts = take_pending(&pending.path, Some("e1"));
        assert_eq!(counts[INCOMPLETE_READS], 2);
        assert_eq!(counts[ADOPTION_FAILURES], 1);
        assert!(!pending.path.exists(), "sent once");
        assert!(take_pending(&pending.path, Some("e1")).is_empty());
        assert!(pending.record(INCOMPLETE_READS).unwrap());
        assert!(take_pending(&pending.path, Some("e2")).is_empty());
        assert!(
            !pending.path.exists(),
            "counts from another sharing period are dropped, never sent"
        );
        assert!(pending.record(INCOMPLETE_READS).unwrap());
        sharing_on(dir.path(), "e2");
        let later = counts_in(cache.path(), dir.path());
        assert!(later.record(ADOPTION_FAILURES).unwrap());
        let counts = take_pending(&pending.path, Some("e2"));
        assert_eq!(counts.len(), 1, "a new period starts its own counts");
        assert_eq!(counts[ADOPTION_FAILURES], 1);
        let write = |version: u64| {
            std::fs::write(
                &pending.path,
                serde_json::to_vec(&serde_json::json!({
                    "version": version,
                    "epoch": "e1",
                    "counts": { INCOMPLETE_READS: 1u64 << 40, "page_url": 3 }
                }))
                .unwrap(),
            )
            .unwrap();
        };
        write(PENDING_VERSION + 1);
        assert!(
            take_pending(&pending.path, Some("e1")).is_empty(),
            "another schema version isn't read"
        );
        write(PENDING_VERSION);
        let counts = take_pending(&pending.path, Some("e1"));
        assert_eq!(counts.len(), 1);
        assert_eq!(counts[INCOMPLETE_READS], MAX_PENDING);
    }

    #[test]
    fn a_count_is_kept_only_if_sharing_is_still_on_in_the_same_period_when_it_is_written() {
        let dir = react_native_folder();
        let cache = tempfile::tempdir().unwrap();
        sharing_on(dir.path(), "e1");
        let pending = counts_in(cache.path(), dir.path());
        std::fs::write(
            dir.path().join("telemetry.json"),
            serde_json::json!({"version": 2, "sharing": false, "epoch": "e1"}).to_string(),
        )
        .unwrap();
        assert!(
            !pending.record(ADOPTION_FAILURES).unwrap(),
            "sharing turned off"
        );
        sharing_on(dir.path(), "e2");
        assert!(!pending.record(ADOPTION_FAILURES).unwrap(), "a new period");
        let now = now_ms() as i64;
        let ending = serde_json::json!({
            "version": 2,
            "sharing": true,
            "installId": "11111111-2222-4333-8444-555555555555",
            "decidedAt": 1,
            "askDoneAt": 1,
            "epoch": "e1",
            "watchReport": "FB-1",
            "watchStartedAt": now - 2_000,
            "watchUntil": now - 1,
            "sharingUntil": now - 1,
            "watchCountedMs": 0,
            "watchCheckedAt": now - 2_000
        });
        std::fs::write(dir.path().join("telemetry.json"), ending.to_string()).unwrap();
        assert!(
            !pending.record(ADOPTION_FAILURES).unwrap(),
            "a report's sharing days ended between the snapshot and the write"
        );
        assert!(!pending.path.exists());
        sharing_on(dir.path(), "e1");
        assert!(pending.record(ADOPTION_FAILURES).unwrap());
    }

    #[test]
    fn counts_are_kept_only_while_sharing_and_the_profile_is_only_read() {
        let dir = react_native_folder();
        assert_eq!(sharing_epoch(dir.path()), None, "no choice saved yet");
        sharing_on(dir.path(), "period-a");
        let before = snapshot(dir.path());
        assert_eq!(sharing_epoch(dir.path()).as_deref(), Some("period-a"));
        assert_eq!(snapshot(dir.path()), before);
        let now = now_ms() as i64;
        let temporary = |until: i64, started: i64| {
            serde_json::json!({
                "version": 2,
                "sharing": true,
                "installId": "11111111-2222-4333-8444-555555555555",
                "decidedAt": 1,
                "askDoneAt": 1,
                "epoch": "period-w",
                "watchReport": "FB-1",
                "watchStartedAt": started,
                "watchUntil": until,
                "sharingUntil": until,
                "watchCountedMs": 0,
                "watchCheckedAt": started
            })
            .to_string()
        };
        std::fs::write(dir.path().join("telemetry.json"), temporary(2_000, 1_000)).unwrap();
        assert_eq!(
            sharing_epoch(dir.path()),
            None,
            "sharing that was on only for a report's days that have ended"
        );
        std::fs::write(
            dir.path().join("telemetry.json"),
            temporary(now + 86_400_000, now - 1_000),
        )
        .unwrap();
        assert_eq!(sharing_epoch(dir.path()).as_deref(), Some("period-w"));
        std::fs::write(
            dir.path().join("telemetry.json"),
            serde_json::json!({"version": 2, "sharing": false, "epoch": "period-a"}).to_string(),
        )
        .unwrap();
        assert_eq!(sharing_epoch(dir.path()), None);
    }
}
