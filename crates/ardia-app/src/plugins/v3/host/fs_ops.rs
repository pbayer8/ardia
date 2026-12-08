use std::collections::BTreeMap;
#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;
use std::time::SystemTime;
#[cfg(unix)]
use std::time::{Duration, UNIX_EPOCH};

#[cfg(unix)]
use serde_json::{Value, json};

#[cfg(unix)]
use super::fs::{MAX_LISTED, MAX_WATCHED_ENTRIES};
#[cfg(unix)]
use super::fs_guard::{self, ProtectedRoots};

#[cfg(windows)]
pub use super::fs_ops_windows::{
    WatchHandle, exists_validated, list_validated, mkdir_validated, open_watch, snapshot_handle,
    stat_validated,
};

pub type Snapshot = BTreeMap<PathBuf, (u64, Option<SystemTime>)>;

#[cfg(unix)]
fn unix_stat_time(secs: i128, nsecs: i128) -> Option<SystemTime> {
    let secs = u64::try_from(secs).ok()?;
    let nsecs = u32::try_from(nsecs).ok()?;
    UNIX_EPOCH.checked_add(Duration::new(secs, nsecs))
}

#[cfg(target_os = "linux")]
fn statx_json(stx: &libc::statx) -> Value {
    let mode = libc::mode_t::from(stx.stx_mode);
    let kind = match mode & libc::S_IFMT {
        libc::S_IFLNK => "symlink",
        libc::S_IFDIR => "directory",
        libc::S_IFREG => "file",
        _ => "other",
    };
    let modified = if (stx.stx_mask & libc::STATX_MTIME) != 0 {
        unix_stat_time(
            i128::from(stx.stx_mtime.tv_sec),
            i128::from(stx.stx_mtime.tv_nsec),
        )
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(Value::Null, |d| json!(d.as_millis() as u64))
    } else {
        Value::Null
    };
    let created = if (stx.stx_mask & libc::STATX_BTIME) != 0 {
        unix_stat_time(
            i128::from(stx.stx_btime.tv_sec),
            i128::from(stx.stx_btime.tv_nsec),
        )
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(Value::Null, |d| json!(d.as_millis() as u64))
    } else {
        Value::Null
    };
    let readonly = (stx.stx_mode & 0o222) == 0;
    json!({
        "kind": kind,
        "size": stx.stx_size,
        "modified": modified,
        "created": created,
        "readonly": readonly,
    })
}

#[cfg(target_os = "linux")]
fn try_statx(
    dir_fd: std::os::fd::RawFd,
    name: &std::ffi::CStr,
    flags: libc::c_int,
) -> Result<Option<Value>, std::io::Error> {
    let mut stx: libc::statx = unsafe { std::mem::zeroed() };
    let rc = unsafe {
        libc::statx(
            dir_fd,
            name.as_ptr(),
            flags,
            libc::STATX_BASIC_STATS | libc::STATX_BTIME,
            &raw mut stx,
        )
    };
    if rc == 0 {
        return Ok(Some(statx_json(&stx)));
    }
    let err = std::io::Error::last_os_error();
    if matches!(err.raw_os_error(), Some(libc::ENOSYS | libc::EPERM)) {
        return Ok(None);
    }
    Err(err)
}

#[cfg(unix)]
fn stat_json(st: &libc::stat) -> Value {
    let kind = match st.st_mode & libc::S_IFMT {
        libc::S_IFLNK => "symlink",
        libc::S_IFDIR => "directory",
        libc::S_IFREG => "file",
        _ => "other",
    };
    let size = u64::try_from(st.st_size).unwrap_or(0);
    let modified = unix_stat_time(i128::from(st.st_mtime), i128::from(st.st_mtime_nsec))
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(Value::Null, |d| json!(d.as_millis() as u64));
    #[cfg(target_os = "macos")]
    let created = unix_stat_time(
        i128::from(st.st_birthtime),
        i128::from(st.st_birthtime_nsec),
    )
    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
    .map_or(Value::Null, |d| json!(d.as_millis() as u64));
    #[cfg(not(target_os = "macos"))]
    let created = Value::Null;
    let readonly = (st.st_mode & 0o222) == 0;
    json!({
        "kind": kind,
        "size": size,
        "modified": modified,
        "created": created,
        "readonly": readonly,
    })
}

#[cfg(unix)]
pub fn stat_validated(entry: &Path, roots: &ProtectedRoots<'_>) -> Result<Value, String> {
    use std::os::fd::AsRawFd as _;
    let entry = fs_guard::entry_refusal(entry, roots, false)?;
    if entry.parent().is_none() {
        let (dir, _) = fs_guard::open_validated_dir(&entry, roots, false)?;
        #[cfg(target_os = "linux")]
        if let Some(value) = try_statx(dir.as_raw_fd(), c"", libc::AT_EMPTY_PATH)
            .map_err(|error| format!("{}: {error}", entry.display()))?
        {
            return Ok(value);
        }
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstat(dir.as_raw_fd(), &raw mut st) } < 0 {
            return Err(format!(
                "{}: {}",
                entry.display(),
                std::io::Error::last_os_error()
            ));
        }
        return Ok(stat_json(&st));
    }
    let parent = fs_guard::open_validated_parent(&entry, roots, false)?;
    #[cfg(target_os = "linux")]
    if let Some(value) = try_statx(
        parent.dir.as_raw_fd(),
        &parent.name,
        libc::AT_SYMLINK_NOFOLLOW,
    )
    .map_err(|error| format!("{}: {error}", entry.display()))?
    {
        return Ok(value);
    }
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe {
        libc::fstatat(
            parent.dir.as_raw_fd(),
            parent.name.as_ptr(),
            &raw mut st,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } < 0
    {
        return Err(format!(
            "{}: {}",
            entry.display(),
            std::io::Error::last_os_error()
        ));
    }
    Ok(stat_json(&st))
}

#[cfg(unix)]
pub fn exists_validated(entry: &Path, roots: &ProtectedRoots<'_>) -> Result<bool, String> {
    use std::os::fd::AsRawFd as _;
    let entry = fs_guard::entry_refusal(entry, roots, false)?;
    if entry.parent().is_none() {
        return Ok(fs_guard::open_validated_dir(&entry, roots, false).is_ok());
    }
    let Some(parent) = fs_guard::open_validated_parent_optional(&entry, roots, false)? else {
        return Ok(false);
    };
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe {
        libc::fstatat(
            parent.dir.as_raw_fd(),
            parent.name.as_ptr(),
            &raw mut st,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } < 0
    {
        let err = std::io::Error::last_os_error();
        if err.kind() == std::io::ErrorKind::NotFound {
            return Ok(false);
        }
        return Err(format!("{}: {err}", entry.display()));
    }
    Ok(true)
}

#[cfg(unix)]
fn open_dir_stream(dir_fd: std::os::fd::RawFd) -> std::io::Result<*mut libc::DIR> {
    let fresh = unsafe {
        libc::openat(
            dir_fd,
            c".".as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if fresh < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let dirp = unsafe { libc::fdopendir(fresh) };
    if dirp.is_null() {
        let err = std::io::Error::last_os_error();
        unsafe {
            libc::close(fresh);
        }
        return Err(err);
    }
    Ok(dirp)
}

#[cfg(unix)]
pub fn list_validated(target: &Path, roots: &ProtectedRoots<'_>) -> Result<Value, String> {
    use std::ffi::{CStr, CString};
    use std::os::fd::AsRawFd as _;

    let target = fs_guard::path_refusal(target, roots)?;
    let (dir, _) = fs_guard::open_validated_dir(&target, roots, false)?;
    let dirp = open_dir_stream(dir.as_raw_fd())
        .map_err(|error| format!("{}: {error}", target.display()))?;
    let mut out = Vec::new();
    while out.len() < MAX_LISTED {
        let entry = unsafe { libc::readdir(dirp) };
        if entry.is_null() {
            break;
        }
        let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
        if name.to_bytes() == b"." || name.to_bytes() == b".." {
            continue;
        }
        let c_name = CString::from(name);
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        let kind = if unsafe {
            libc::fstatat(
                dir.as_raw_fd(),
                c_name.as_ptr(),
                &raw mut st,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } == 0
        {
            match st.st_mode & libc::S_IFMT {
                libc::S_IFLNK => "symlink",
                libc::S_IFDIR => "directory",
                libc::S_IFREG => "file",
                _ => "other",
            }
        } else {
            "other"
        };
        out.push(json!({ "name": name.to_string_lossy(), "kind": kind }));
    }
    unsafe {
        libc::closedir(dirp);
    }
    out.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    Ok(Value::Array(out))
}

#[cfg(unix)]
pub fn mkdir_validated(
    target: &Path,
    recursive: bool,
    roots: &ProtectedRoots<'_>,
) -> Result<(), String> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
    use std::os::unix::ffi::OsStrExt as _;

    let target = fs_guard::path_refusal(target, roots)?;
    let mut missing = Vec::new();
    let mut probe = target.as_path();
    while !probe.exists() {
        let Some(name) = probe.file_name() else {
            break;
        };
        missing.push(name.to_os_string());
        let Some(parent) = probe.parent() else {
            break;
        };
        probe = parent;
    }
    if missing.is_empty() {
        if recursive {
            let _ = fs_guard::open_validated_dir(&target, roots, false)?;
            return Ok(());
        }
        return Err(format!("{}: already exists", target.display()));
    }
    if !recursive && missing.len() > 1 {
        return Err(format!("{}: parent folder doesn't exist", target.display()));
    }
    let (mut cur, _) = fs_guard::open_validated_dir(probe, roots, false)?;
    for name in missing.into_iter().rev() {
        let c_name =
            CString::new(name.as_bytes()).map_err(|_| "path holds a null byte".to_owned())?;
        if unsafe { libc::mkdirat(cur.as_raw_fd(), c_name.as_ptr(), 0o777) } < 0 {
            let err = std::io::Error::last_os_error();
            if !(recursive && err.kind() == std::io::ErrorKind::AlreadyExists) {
                return Err(format!("{}: {err}", target.display()));
            }
        }
        let next_raw = unsafe {
            libc::openat(
                cur.as_raw_fd(),
                c_name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if next_raw < 0 {
            return Err(format!(
                "{}: {}",
                target.display(),
                std::io::Error::last_os_error()
            ));
        }
        let next = std::fs::File::from(unsafe { OwnedFd::from_raw_fd(next_raw) });
        let next_path = fs_guard::fd_canonical_path(next.as_raw_fd())?;
        fs_guard::check_resolved(&next_path, roots, false)?;
        cur = next;
    }
    Ok(())
}

#[cfg(unix)]
pub enum WatchHandle {
    Dir {
        dir: std::fs::File,
        base: PathBuf,
    },
    Entry {
        parent: std::fs::File,
        name: std::ffi::CString,
        path: PathBuf,
    },
}

#[cfg(unix)]
pub fn open_watch(target: &Path, roots: &ProtectedRoots<'_>) -> Result<WatchHandle, String> {
    let real = fs_guard::path_refusal(target, roots)?;
    if let Ok((dir, base)) = fs_guard::open_validated_dir(&real, roots, false) {
        return Ok(WatchHandle::Dir { dir, base });
    }
    let parent = fs_guard::open_validated_parent(&real, roots, false)?;
    Ok(WatchHandle::Entry {
        parent: parent.dir,
        name: parent.name,
        path: real,
    })
}

#[cfg(unix)]
pub fn snapshot_handle(handle: &WatchHandle) -> Snapshot {
    use std::ffi::{CStr, CString, OsStr};
    use std::os::fd::AsRawFd as _;
    use std::os::unix::ffi::OsStrExt as _;

    let mut seen = Snapshot::new();
    let stamp = |st: &libc::stat| {
        (
            u64::try_from(st.st_size).unwrap_or(0),
            unix_stat_time(i128::from(st.st_mtime), i128::from(st.st_mtime_nsec)),
        )
    };
    match handle {
        WatchHandle::Entry { parent, name, path } => {
            let mut st: libc::stat = unsafe { std::mem::zeroed() };
            if unsafe {
                libc::fstatat(
                    parent.as_raw_fd(),
                    name.as_ptr(),
                    &raw mut st,
                    libc::AT_SYMLINK_NOFOLLOW,
                )
            } == 0
            {
                seen.insert(path.clone(), stamp(&st));
            }
        }
        WatchHandle::Dir { dir, base } => {
            if let Ok(meta) = dir.metadata() {
                seen.insert(base.clone(), (meta.len(), meta.modified().ok()));
            }
            let Ok(dirp) = open_dir_stream(dir.as_raw_fd()) else {
                return seen;
            };
            let mut count = 0usize;
            while count < MAX_WATCHED_ENTRIES {
                let entry = unsafe { libc::readdir(dirp) };
                if entry.is_null() {
                    break;
                }
                let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
                if name.to_bytes() == b"." || name.to_bytes() == b".." {
                    continue;
                }
                count += 1;
                let c_name = CString::from(name);
                let mut st: libc::stat = unsafe { std::mem::zeroed() };
                if unsafe {
                    libc::fstatat(
                        dir.as_raw_fd(),
                        c_name.as_ptr(),
                        &raw mut st,
                        libc::AT_SYMLINK_NOFOLLOW,
                    )
                } == 0
                {
                    seen.insert(base.join(OsStr::from_bytes(name.to_bytes())), stamp(&st));
                }
            }
            unsafe {
                libc::closedir(dirp);
            }
        }
    }
    seen
}

#[cfg(test)]
mod tests {
    use super::super::fs_guard::ProtectedRoots;
    use super::*;
    #[cfg(unix)]
    use std::path::Path;

    #[test]
    fn watch_handle_returns_stable_consecutive_snapshots_and_detects_new_files() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let storage = data.join("PluginStorage").join("mine");
        let plugin = data.join("Plugins").join("mine");
        let config = dir.path().join("config");
        let watched = dir.path().join("watched");
        for path in [&storage, &plugin, &config, &watched] {
            std::fs::create_dir_all(path).unwrap();
        }
        std::fs::write(watched.join("a.txt"), "one").unwrap();
        let roots = ProtectedRoots {
            storage_dir: &storage,
            plugin_dir: &plugin,
            config_dir: &config,
        };
        let handle = open_watch(&watched, &roots).unwrap();
        let s1 = snapshot_handle(&handle);
        let s2 = snapshot_handle(&handle);
        let s3 = snapshot_handle(&handle);
        assert!(s1.keys().any(|p| p.ends_with("a.txt")));
        assert_eq!(s1, s2, "second watch poll must not lose directory entries");
        assert_eq!(s2, s3, "third watch poll must stay identical");
        assert!(super::super::fs::changes(&s1, &s2).is_empty());

        std::fs::write(watched.join("b.txt"), "two").unwrap();
        let s4 = snapshot_handle(&handle);
        assert!(
            super::super::fs::changes(&s3, &s4)
                .iter()
                .any(|(path, kind)| path.ends_with("b.txt") && *kind == "created")
        );

        assert_eq!(
            exists_validated(&watched.join("a.txt").join("child"), &roots),
            Ok(false)
        );
        assert_eq!(
            exists_validated(&watched.join("missing").join("child"), &roots),
            Ok(false)
        );

        #[cfg(unix)]
        {
            assert_eq!(
                stat_validated(Path::new("/"), &roots).unwrap()["kind"],
                "directory"
            );
            assert_eq!(exists_validated(Path::new("/"), &roots), Ok(true));
        }
    }
}
