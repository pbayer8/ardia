use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use parking_lot::RwLock;

pub const PROBE_EXTENSIONS: &[&str] = &["tsx", "ts", "jsx", "js", "mjs"];

pub trait ModuleSource: Send + Sync {
    fn read(&self, path: &str) -> Option<String>;

    fn exists(&self, path: &str) -> bool {
        self.read(path).is_some()
    }
}

#[derive(Default)]
pub struct MemorySource {
    files: RwLock<HashMap<String, String>>,
}

impl MemorySource {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with(self, path: impl Into<String>, source: impl Into<String>) -> Self {
        self.insert(path, source);
        self
    }

    pub fn insert(&self, path: impl Into<String>, source: impl Into<String>) {
        self.files.write().insert(path.into(), source.into());
    }
}

impl ModuleSource for MemorySource {
    fn read(&self, path: &str) -> Option<String> {
        self.files.read().get(path).cloned()
    }

    fn exists(&self, path: &str) -> bool {
        self.files.read().contains_key(path)
    }
}

pub const MAX_MODULE_BYTES: u64 = 4 * 1024 * 1024;
pub const RELOAD_MARK: &str = "?ardia-reload=";

pub fn split_revision(name: &str) -> (&str, &str) {
    match name.find(RELOAD_MARK) {
        Some(at) => name.split_at(at),
        None => (name, ""),
    }
}

pub fn with_revision(path: &str, revision: u64) -> String {
    if revision == 0 {
        path.to_owned()
    } else {
        format!("{path}{RELOAD_MARK}{revision}")
    }
}

pub struct DirectorySource {
    #[cfg(windows)]
    root_handle: Option<File>,
    #[cfg(unix)]
    root_fd: Option<std::os::fd::OwnedFd>,
    #[cfg(not(any(unix, windows)))]
    root: PathBuf,
}

impl DirectorySource {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        #[cfg(unix)]
        {
            Self {
                root_fd: open_root_dir(&root),
            }
        }
        #[cfg(windows)]
        {
            Self {
                root_handle: open_root_dir(&root),
            }
        }
        #[cfg(not(any(unix, windows)))]
        {
            Self { root }
        }
    }

    fn components(path: &str) -> Option<Vec<&str>> {
        let parts: Vec<&str> = path.split('/').collect();
        parts
            .iter()
            .all(|part| is_safe_component(part))
            .then_some(parts)
    }

    fn open_contained(&self, path: &str) -> Option<File> {
        let parts = Self::components(path)?;
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            let root_fd = self.root_fd.as_ref()?;
            open_beneath_fd(root_fd.as_raw_fd(), &parts)
        }
        #[cfg(windows)]
        {
            let root_handle = self.root_handle.as_ref()?;
            open_beneath(root_handle, &parts)
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (&self.root, parts);
            None
        }
    }
}

#[cfg(unix)]
fn open_root_dir(root: &Path) -> Option<std::os::fd::OwnedFd> {
    use std::ffi::CString;
    use std::os::fd::FromRawFd;
    use std::os::unix::ffi::OsStrExt;

    let root_name = CString::new(root.as_os_str().as_bytes()).ok()?;
    let descriptor = unsafe {
        libc::open(
            root_name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    (descriptor >= 0).then(|| unsafe { std::os::fd::OwnedFd::from_raw_fd(descriptor) })
}

#[cfg(unix)]
fn open_beneath_fd(root_fd: std::os::fd::RawFd, parts: &[&str]) -> Option<File> {
    use std::ffi::{CStr, CString};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};

    fn open_at(directory: RawFd, name: &CStr, flags: libc::c_int) -> Option<OwnedFd> {
        let descriptor = unsafe { libc::openat(directory, name.as_ptr(), flags) };
        (descriptor >= 0).then(|| unsafe { OwnedFd::from_raw_fd(descriptor) })
    }

    let (last, walk) = parts.split_last()?;
    let mut owned: Option<OwnedFd> = None;
    for part in walk {
        let name = CString::new(*part).ok()?;
        let parent = owned.as_ref().map_or(root_fd, AsRawFd::as_raw_fd);
        owned = Some(open_at(
            parent,
            &name,
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )?);
    }
    let name = CString::new(*last).ok()?;
    let parent = owned.as_ref().map_or(root_fd, AsRawFd::as_raw_fd);
    let file = File::from(open_at(
        parent,
        &name,
        libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY | libc::O_CLOEXEC,
    )?);
    file.metadata().ok()?.is_file().then_some(file)
}

#[cfg(windows)]
fn open_root_dir(root: &Path) -> Option<File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;

    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(root)
        .ok()?;
    file.metadata().ok()?.is_dir().then_some(file)
}

#[cfg(windows)]
fn open_beneath(root_handle: &File, parts: &[&str]) -> Option<File> {
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_NAME_NORMALIZED, GetFinalPathNameByHandleW, VOLUME_NAME_DOS,
    };

    fn final_path(file: &File) -> Option<PathBuf> {
        let mut buffer = vec![0u16; 512];
        loop {
            let capacity = u32::try_from(buffer.len()).ok()?;
            let written = unsafe {
                GetFinalPathNameByHandleW(
                    file.as_raw_handle(),
                    buffer.as_mut_ptr(),
                    capacity,
                    FILE_NAME_NORMALIZED | VOLUME_NAME_DOS,
                )
            } as usize;
            if written == 0 {
                return None;
            }
            if written < buffer.len() {
                buffer.truncate(written);
                return Some(PathBuf::from(std::ffi::OsString::from_wide(&buffer)));
            }
            buffer.resize(written + 1, 0);
        }
    }

    let opens_cleanly = |path: &Path, directory: bool| -> Option<File> {
        let flags = FILE_FLAG_OPEN_REPARSE_POINT
            | if directory {
                FILE_FLAG_BACKUP_SEMANTICS
            } else {
                0
            };
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(flags)
            .open(path)
            .ok()?;
        let metadata = file.metadata().ok()?;
        let kind_matches = if directory {
            metadata.is_dir()
        } else {
            metadata.is_file()
        };
        (kind_matches && metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0)
            .then_some(file)
    };

    let root = final_path(root_handle)?;
    let (last, walk) = parts.split_last()?;
    let mut located = root.clone();
    for part in walk {
        located.push(part);
        opens_cleanly(&located, true)?;
    }
    located.push(last);
    let file = opens_cleanly(&located, false)?;
    let resolved = final_path(&file)?;
    (resolved != root && resolved.starts_with(&root)).then_some(file)
}

impl ModuleSource for DirectorySource {
    fn read(&self, path: &str) -> Option<String> {
        let file = self.open_contained(path)?;
        let mut text = String::new();
        file.take(MAX_MODULE_BYTES + 1)
            .read_to_string(&mut text)
            .ok()?;
        (text.len() as u64 <= MAX_MODULE_BYTES).then_some(text)
    }

    fn exists(&self, path: &str) -> bool {
        self.open_contained(path).is_some()
    }
}

fn is_safe_component(part: &str) -> bool {
    !part.is_empty()
        && part != "."
        && part != ".."
        && !part.contains(['\\', ':', '\0', '?'])
        && !part.chars().any(char::is_control)
        && !part.starts_with('~')
}

pub fn normalize(base: &str, name: &str) -> Option<String> {
    if name.is_empty()
        || name.contains(['\\', '\0', '?'])
        || name.chars().any(char::is_control)
        || name.len() > 1024
    {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    let relative = name.starts_with("./") || name.starts_with("../");
    if relative && let Some((directory, _)) = base.rsplit_once('/') {
        parts.extend(directory.split('/').filter(|part| !part.is_empty()));
    }
    for part in name.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => {
                if other.contains(':') {
                    return None;
                }
                parts.push(other);
            }
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

pub fn probe(source: &dyn ModuleSource, path: &str) -> Option<String> {
    if source.exists(path) {
        return Some(path.to_owned());
    }
    for extension in PROBE_EXTENSIONS {
        let candidate = format!("{path}.{extension}");
        if source.exists(&candidate) {
            return Some(candidate);
        }
    }
    for extension in PROBE_EXTENSIONS {
        let candidate = format!("{path}/index.{extension}");
        if source.exists(&candidate) {
            return Some(candidate);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_paths_resolve_against_the_importer() {
        assert_eq!(normalize("ui/a.tsx", "./b").as_deref(), Some("ui/b"));
        assert_eq!(
            normalize("ui/deep/a.tsx", "../b.ts").as_deref(),
            Some("ui/b.ts")
        );
        assert_eq!(normalize("a.tsx", "./b").as_deref(), Some("b"));
        assert_eq!(
            normalize("<ardia>", "main.tsx").as_deref(),
            Some("main.tsx")
        );
        assert_eq!(normalize("a.tsx", "../escape"), None);
        assert_eq!(normalize("a.tsx", "c:/windows"), None);
        assert_eq!(normalize("a.tsx", "a\\b"), None);
    }

    #[test]
    fn probing_finds_extensions_and_index_files() {
        let source = MemorySource::new()
            .with("a.tsx", "")
            .with("lib/index.ts", "");
        assert_eq!(probe(&source, "a").as_deref(), Some("a.tsx"));
        assert_eq!(probe(&source, "lib").as_deref(), Some("lib/index.ts"));
        assert_eq!(probe(&source, "missing"), None);
    }

    #[test]
    fn directory_source_refuses_escapes() {
        assert!(DirectorySource::components("../etc/passwd").is_none());
        assert!(DirectorySource::components("a/./b").is_none());
        assert!(DirectorySource::components("a//b").is_none());
        assert!(DirectorySource::components("a/\u{7}b").is_none());
        assert_eq!(
            DirectorySource::components("ok/file.ts"),
            Some(vec!["ok", "file.ts"])
        );
        assert!(DirectorySource::components("ok/file.ts?ardia-reload=1").is_none());
    }

    fn scratch(label: &str) -> PathBuf {
        let unique = format!(
            "ardia-shell-loader-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or_default()
        );
        let dir = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn directory_source_reads_real_files_under_the_root() {
        let base = scratch("plain");
        let root = base.join("plugin");
        std::fs::create_dir_all(root.join("ui")).unwrap();
        std::fs::write(root.join("ui/main.tsx"), "export default 1;").unwrap();
        std::fs::write(base.join("secret.ts"), "secret").unwrap();
        let source = DirectorySource::new(&root);
        assert_eq!(
            source.read("ui/main.tsx").as_deref(),
            Some("export default 1;")
        );
        assert!(source.exists("ui/main.tsx"));
        assert!(!source.exists("ui"));
        assert!(source.read("ui").is_none());
        assert!(source.read("ui/main.tsx/x").is_none());
        assert!(!source.exists("ui/main.tsx/x"));
        assert!(source.read("../secret.ts").is_none());
        assert!(source.read("missing.ts").is_none());
        std::fs::write(
            root.join("huge.js"),
            vec![b' '; MAX_MODULE_BYTES as usize + 1],
        )
        .unwrap();
        assert!(source.read("huge.js").is_none());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn directory_source_refuses_every_symlink_and_special_file_under_the_root() {
        let base = scratch("symlink");
        let root = base.join("plugin");
        std::fs::create_dir_all(root.join("lib")).unwrap();
        let outside = base.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret.ts"), "export const secret = 1;").unwrap();
        std::fs::write(root.join("lib/inside.ts"), "export const inside = 1;").unwrap();
        std::os::unix::fs::symlink(outside.join("secret.ts"), root.join("escape.ts")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("outdir")).unwrap();
        std::os::unix::fs::symlink(root.join("lib/inside.ts"), root.join("alias.ts")).unwrap();
        let source = DirectorySource::new(&root);
        assert!(source.read("escape.ts").is_none());
        assert!(!source.exists("escape.ts"));
        assert!(source.read("outdir/secret.ts").is_none());
        assert!(!source.exists("outdir/secret.ts"));
        assert_eq!(probe(&source, "escape"), None);
        assert!(source.read("alias.ts").is_none());
        assert!(!source.exists("alias.ts"));
        std::os::unix::fs::symlink(root.join("lib"), root.join("libalias")).unwrap();
        assert!(source.read("libalias/inside.ts").is_none());
        assert!(source.read("lib/inside.ts").is_some());
        let fifo = std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(
            root.join("pipe.ts").as_os_str(),
        ))
        .unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        assert!(source.read("pipe.ts").is_none());
        assert!(!source.exists("pipe.ts"));
        let linked_root = base.join("linked-plugin");
        std::os::unix::fs::symlink(&root, &linked_root).unwrap();
        let through_link = DirectorySource::new(&linked_root);
        assert!(through_link.read("lib/inside.ts").is_some());
        assert!(through_link.read("escape.ts").is_none());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn revisions_round_trip_and_user_specifiers_cannot_forge_them() {
        assert_eq!(with_revision("main.tsx", 0), "main.tsx");
        let named = with_revision("ui/main.tsx", 3);
        assert_eq!(split_revision(&named), ("ui/main.tsx", "?ardia-reload=3"));
        assert_eq!(split_revision("ui/main.tsx"), ("ui/main.tsx", ""));
        assert_eq!(normalize("a.tsx", "./b?ardia-reload=9"), None);
    }
}
