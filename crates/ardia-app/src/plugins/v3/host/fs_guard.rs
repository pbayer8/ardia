use std::path::{Component, Path, PathBuf};

const MAX_SYMLINK_DEPTH: usize = 40;

pub struct ProtectedRoots<'a> {
    pub storage_dir: &'a Path,
    pub plugin_dir: &'a Path,
    pub config_dir: &'a Path,
}

#[cfg(windows)]
fn strip_verbatim(path: &Path) -> &Path {
    path.to_str()
        .and_then(|s| s.strip_prefix(r"\\?\"))
        .map(Path::new)
        .unwrap_or(path)
}

fn path_starts_with(path: &Path, prefix: &Path) -> bool {
    #[cfg(any(target_os = "macos", windows))]
    {
        #[cfg(windows)]
        let (path, prefix) = (strip_verbatim(path), strip_verbatim(prefix));
        let mut p = path.components();
        for want in prefix.components() {
            let Some(have) = p.next() else {
                return false;
            };
            if !have
                .as_os_str()
                .to_string_lossy()
                .eq_ignore_ascii_case(&want.as_os_str().to_string_lossy())
            {
                return false;
            }
        }
        true
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        path.starts_with(prefix)
    }
}

fn resolve_real_inner(path: &Path, depth: usize, follow_final: bool) -> Result<PathBuf, String> {
    if depth > MAX_SYMLINK_DEPTH {
        return Err("too many symbolic links in path".into());
    }
    let components: Vec<Component<'_>> = path.components().collect();
    let last_index = components.len().saturating_sub(1);
    let mut current = PathBuf::new();
    for (index, component) in components.into_iter().enumerate() {
        let is_final = index == last_index;
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if let Ok(real) = std::fs::canonicalize(&current) {
                    current = real;
                }
                if !current.pop() && !current.has_root() {
                    current.push(component);
                }
            }
            other => {
                current.push(other);
                if is_final && !follow_final {
                    continue;
                }
                if let Ok(real) = std::fs::canonicalize(&current) {
                    current = real;
                } else if let Ok(target) = std::fs::read_link(&current) {
                    let linked = if target.is_absolute() {
                        target
                    } else {
                        current.parent().unwrap_or(Path::new("")).join(target)
                    };
                    current = resolve_real_inner(&linked, depth + 1, true)?;
                }
            }
        }
    }
    Ok(current)
}

pub fn resolve_real(path: &Path) -> Result<PathBuf, String> {
    resolve_real_inner(path, 0, true)
}

pub fn resolve_entry(path: &Path) -> Result<PathBuf, String> {
    resolve_real_inner(path, 0, false)
}

pub(super) fn check_resolved(
    real: &Path,
    roots: &ProtectedRoots<'_>,
    for_mutation: bool,
) -> Result<(), String> {
    let storage_real = resolve_real(roots.storage_dir)?;
    let plugin_real = resolve_real(roots.plugin_dir)?;
    let config_real = resolve_real(roots.config_dir)?;
    if path_starts_with(real, &plugin_real) {
        return Err("plugins can't access plugin installation folders".into());
    }
    if path_starts_with(real, &config_real) && !path_starts_with(real, &storage_real) {
        return Err("plugins can't access Ardia's config folder".into());
    }
    if for_mutation && path_starts_with(&plugin_real, real) {
        return Err("plugins can't modify folders containing plugin installations".into());
    }
    if for_mutation && path_starts_with(&config_real, real) {
        return Err("plugins can't modify folders containing Ardia's config".into());
    }
    if let Some(data_dir) = roots.storage_dir.parent().and_then(Path::parent) {
        let data_real = resolve_real(data_dir)?;
        if path_starts_with(real, &data_real) && !path_starts_with(real, &storage_real) {
            return Err("plugins can't access Ardia's internal data folder".into());
        }
        if for_mutation && path_starts_with(&data_real, real) {
            return Err("plugins can't modify folders containing Ardia's internal data".into());
        }
    }
    Ok(())
}

#[cfg(unix)]
fn check_entry_identity(
    dir_fd: std::os::fd::RawFd,
    name: &std::ffi::CStr,
    roots: &ProtectedRoots<'_>,
    for_mutation: bool,
) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt as _;

    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe {
        libc::fstatat(
            dir_fd,
            name.as_ptr(),
            &raw mut st,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } < 0
    {
        return Ok(());
    }
    if (st.st_mode & libc::S_IFMT) == libc::S_IFLNK {
        return Ok(());
    }
    let entry_dev = i128::from(st.st_dev);
    let entry_ino = i128::from(st.st_ino);
    let matches_path = |path: &Path| {
        std::fs::metadata(path).is_ok_and(|meta| {
            i128::from(meta.dev()) == entry_dev && i128::from(meta.ino()) == entry_ino
        })
    };
    let mut protected = vec![
        roots.plugin_dir.to_path_buf(),
        roots.config_dir.to_path_buf(),
    ];
    if let Some(data_dir) = roots.storage_dir.parent().and_then(Path::parent) {
        protected.push(data_dir.to_path_buf());
    }
    for root in protected {
        if matches_path(&root) {
            return Err("plugins can't access Ardia's protected folders".into());
        }
        if for_mutation {
            let mut ancestor = root.parent();
            while let Some(dir) = ancestor {
                if matches_path(dir) {
                    return Err(
                        "plugins can't modify folders containing Ardia's protected data".into(),
                    );
                }
                ancestor = dir.parent();
            }
        }
    }
    Ok(())
}

pub fn path_refusal(candidate: &Path, roots: &ProtectedRoots<'_>) -> Result<PathBuf, String> {
    let real = resolve_real(candidate)?;
    check_resolved(&real, roots, false)?;
    Ok(real)
}

pub fn entry_refusal(
    candidate: &Path,
    roots: &ProtectedRoots<'_>,
    for_mutation: bool,
) -> Result<PathBuf, String> {
    let real = resolve_entry(candidate)?;
    check_resolved(&real, roots, for_mutation)?;
    Ok(real)
}

#[cfg(unix)]
pub(super) struct ValidatedParent {
    pub dir: std::fs::File,
    pub name: std::ffi::CString,
}

#[cfg(target_os = "macos")]
pub(super) fn fd_canonical_path(fd: std::os::fd::RawFd) -> Result<PathBuf, String> {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt as _;
    let mut buf = vec![0u8; libc::PATH_MAX as usize];
    if unsafe { libc::fcntl(fd, libc::F_GETPATH, buf.as_mut_ptr()) } < 0 {
        return Err(format!(
            "couldn't verify folder path ({})",
            std::io::Error::last_os_error()
        ));
    }
    let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    Ok(PathBuf::from(OsStr::from_bytes(&buf[..len])))
}

#[cfg(all(unix, not(target_os = "macos")))]
pub(super) fn fd_canonical_path(fd: std::os::fd::RawFd) -> Result<PathBuf, String> {
    std::fs::read_link(format!("/proc/self/fd/{fd}"))
        .map_err(|error| format!("couldn't verify folder path ({error})"))
}

#[cfg(unix)]
pub(super) fn open_validated_dir(
    resolved: &Path,
    roots: &ProtectedRoots<'_>,
    for_mutation: bool,
) -> Result<(std::fs::File, PathBuf), String> {
    use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
    use std::os::unix::ffi::OsStrExt as _;

    let path_c = std::ffi::CString::new(resolved.as_os_str().as_bytes())
        .map_err(|_| "path holds a null byte".to_owned())?;
    let raw_dir = unsafe {
        libc::open(
            path_c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
        )
    };
    if raw_dir < 0 {
        return Err(format!(
            "{}: {}",
            resolved.display(),
            std::io::Error::last_os_error()
        ));
    }
    let dir = std::fs::File::from(unsafe { OwnedFd::from_raw_fd(raw_dir) });
    let real = fd_canonical_path(dir.as_raw_fd())?;
    check_resolved(&real, roots, for_mutation)?;
    Ok((dir, real))
}

#[cfg(unix)]
pub(super) fn open_validated_parent_optional(
    resolved: &Path,
    roots: &ProtectedRoots<'_>,
    for_mutation: bool,
) -> Result<Option<ValidatedParent>, String> {
    use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
    use std::os::unix::ffi::OsStrExt as _;

    let parent = resolved
        .parent()
        .ok_or_else(|| format!("{} has no parent folder", resolved.display()))?;
    let file_name = resolved
        .file_name()
        .ok_or_else(|| format!("{} has no file name", resolved.display()))?;
    let parent_c = std::ffi::CString::new(parent.as_os_str().as_bytes())
        .map_err(|_| "path holds a null byte".to_owned())?;
    let name_c = std::ffi::CString::new(file_name.as_bytes())
        .map_err(|_| "path holds a null byte".to_owned())?;
    let raw_dir = unsafe {
        libc::open(
            parent_c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
        )
    };
    if raw_dir < 0 {
        let err = std::io::Error::last_os_error();
        if matches!(
            err.kind(),
            std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
        ) {
            return Ok(None);
        }
        return Err(format!("{}: {err}", parent.display()));
    }
    let dir = std::fs::File::from(unsafe { OwnedFd::from_raw_fd(raw_dir) });
    let handle_parent = fd_canonical_path(dir.as_raw_fd())?;
    check_resolved(&handle_parent.join(file_name), roots, for_mutation)?;
    check_entry_identity(dir.as_raw_fd(), &name_c, roots, for_mutation)?;
    Ok(Some(ValidatedParent { dir, name: name_c }))
}

#[cfg(unix)]
pub(super) fn open_validated_parent(
    resolved: &Path,
    roots: &ProtectedRoots<'_>,
    for_mutation: bool,
) -> Result<ValidatedParent, String> {
    open_validated_parent_optional(resolved, roots, for_mutation)?.ok_or_else(|| {
        let parent = resolved.parent().unwrap_or(resolved);
        format!("{}: parent folder not found", parent.display())
    })
}

#[cfg(unix)]
pub fn open_read(real: &Path, roots: &ProtectedRoots<'_>) -> Result<std::fs::File, String> {
    use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
    let parent = open_validated_parent(real, roots, false)?;
    let raw = unsafe {
        libc::openat(
            parent.dir.as_raw_fd(),
            parent.name.as_ptr(),
            libc::O_RDONLY | libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if raw < 0 {
        return Err(format!(
            "{}: {}",
            real.display(),
            std::io::Error::last_os_error()
        ));
    }
    Ok(std::fs::File::from(unsafe { OwnedFd::from_raw_fd(raw) }))
}

#[cfg(not(unix))]
pub fn open_read(real: &Path, roots: &ProtectedRoots<'_>) -> Result<std::fs::File, String> {
    use crate::fs_modes::OpenFlags as _;
    let real = path_refusal(real, roots)?;
    let meta =
        std::fs::symlink_metadata(&real).map_err(|error| format!("{}: {error}", real.display()))?;
    if meta.file_type().is_symlink() {
        return Err(format!("{} changed while opening", real.display()));
    }
    std::fs::OpenOptions::new()
        .read(true)
        .open_flags(crate::fs_modes::NO_WAIT)
        .open(&real)
        .map_err(|error| format!("{}: {error}", real.display()))
}

#[cfg(unix)]
pub fn open_write(
    real: &Path,
    roots: &ProtectedRoots<'_>,
    append: bool,
) -> Result<std::fs::File, String> {
    use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
    let parent = open_validated_parent(real, roots, false)?;
    let mode_flag = if append {
        libc::O_APPEND
    } else {
        libc::O_TRUNC
    };
    let raw = unsafe {
        libc::openat(
            parent.dir.as_raw_fd(),
            parent.name.as_ptr(),
            libc::O_WRONLY | libc::O_CREAT | mode_flag | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o666 as libc::c_uint,
        )
    };
    if raw < 0 {
        return Err(format!(
            "{}: {}",
            real.display(),
            std::io::Error::last_os_error()
        ));
    }
    Ok(std::fs::File::from(unsafe { OwnedFd::from_raw_fd(raw) }))
}

#[cfg(not(unix))]
pub fn open_write(
    real: &Path,
    roots: &ProtectedRoots<'_>,
    append: bool,
) -> Result<std::fs::File, String> {
    let real = path_refusal(real, roots)?;
    if let Ok(meta) = std::fs::symlink_metadata(&real)
        && meta.file_type().is_symlink()
    {
        return Err(format!("{} changed while opening", real.display()));
    }
    std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .append(append)
        .truncate(!append)
        .open(&real)
        .map_err(|error| format!("{}: {error}", real.display()))
}

#[cfg(unix)]
pub fn rename_validated(from: &Path, to: &Path, roots: &ProtectedRoots<'_>) -> Result<(), String> {
    use std::os::fd::AsRawFd as _;
    let from = entry_refusal(from, roots, true)?;
    let to = entry_refusal(to, roots, true)?;
    let from_parent = open_validated_parent(&from, roots, true)?;
    let to_parent = open_validated_parent(&to, roots, true)?;
    let rc = unsafe {
        libc::renameat(
            from_parent.dir.as_raw_fd(),
            from_parent.name.as_ptr(),
            to_parent.dir.as_raw_fd(),
            to_parent.name.as_ptr(),
        )
    };
    if rc < 0 {
        return Err(format!(
            "{}: {}",
            from.display(),
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}

#[cfg(not(unix))]
pub fn rename_validated(from: &Path, to: &Path, roots: &ProtectedRoots<'_>) -> Result<(), String> {
    let from = entry_refusal(from, roots, true)?;
    let to = entry_refusal(to, roots, true)?;
    std::fs::rename(&from, &to).map_err(|error| format!("{}: {error}", from.display()))
}

#[cfg(unix)]
fn remove_dir_contents_at(
    dir_fd: std::os::fd::RawFd,
    roots: &ProtectedRoots<'_>,
) -> Result<(), String> {
    use std::ffi::{CStr, CString};
    use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};

    let dup_fd = unsafe { libc::fcntl(dir_fd, libc::F_DUPFD_CLOEXEC, 0) };
    if dup_fd < 0 {
        return Err(format!(
            "couldn't read folder ({})",
            std::io::Error::last_os_error()
        ));
    }
    let dirp = unsafe { libc::fdopendir(dup_fd) };
    if dirp.is_null() {
        unsafe {
            libc::close(dup_fd);
        }
        return Err(format!(
            "couldn't read folder ({})",
            std::io::Error::last_os_error()
        ));
    }
    let mut entries = Vec::new();
    loop {
        let entry = unsafe { libc::readdir(dirp) };
        if entry.is_null() {
            break;
        }
        let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
        if name.to_bytes() == b"." || name.to_bytes() == b".." {
            continue;
        }
        entries.push(CString::from(name));
    }
    unsafe {
        libc::closedir(dirp);
    }

    for name in entries {
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe {
            libc::fstatat(
                dir_fd,
                name.as_ptr(),
                &raw mut st,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } < 0
        {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::NotFound {
                continue;
            }
            return Err(format!("couldn't inspect entry ({err})"));
        }
        if (st.st_mode & libc::S_IFMT) == libc::S_IFDIR {
            let sub_raw = unsafe {
                libc::openat(
                    dir_fd,
                    name.as_ptr(),
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                )
            };
            if sub_raw < 0 {
                return Err(format!(
                    "couldn't open subfolder ({})",
                    std::io::Error::last_os_error()
                ));
            }
            let sub = std::fs::File::from(unsafe { OwnedFd::from_raw_fd(sub_raw) });
            let sub_path = fd_canonical_path(sub.as_raw_fd())?;
            check_resolved(&sub_path, roots, true)?;
            remove_dir_contents_at(sub.as_raw_fd(), roots)?;
            drop(sub);
            if unsafe { libc::unlinkat(dir_fd, name.as_ptr(), libc::AT_REMOVEDIR) } < 0 {
                return Err(format!(
                    "couldn't remove subfolder ({})",
                    std::io::Error::last_os_error()
                ));
            }
        } else if unsafe { libc::unlinkat(dir_fd, name.as_ptr(), 0) } < 0 {
            return Err(format!(
                "couldn't remove file ({})",
                std::io::Error::last_os_error()
            ));
        }
    }
    Ok(())
}

#[cfg(unix)]
pub fn remove_validated(
    target: &Path,
    recursive: bool,
    roots: &ProtectedRoots<'_>,
) -> Result<(), String> {
    use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
    let entry = entry_refusal(target, roots, true)?;
    let parent = open_validated_parent(&entry, roots, true)?;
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
    let is_dir = (st.st_mode & libc::S_IFMT) == libc::S_IFDIR;
    if is_dir && recursive {
        let dir_raw = unsafe {
            libc::openat(
                parent.dir.as_raw_fd(),
                parent.name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if dir_raw < 0 {
            return Err(format!(
                "{}: {}",
                entry.display(),
                std::io::Error::last_os_error()
            ));
        }
        let dir = std::fs::File::from(unsafe { OwnedFd::from_raw_fd(dir_raw) });
        let dir_path = fd_canonical_path(dir.as_raw_fd())?;
        check_resolved(&dir_path, roots, true)?;
        remove_dir_contents_at(dir.as_raw_fd(), roots)?;
        drop(dir);
    }
    let flags = if is_dir { libc::AT_REMOVEDIR } else { 0 };
    if unsafe { libc::unlinkat(parent.dir.as_raw_fd(), parent.name.as_ptr(), flags) } < 0 {
        return Err(format!(
            "{}: {}",
            entry.display(),
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}

#[cfg(not(unix))]
pub fn remove_validated(
    target: &Path,
    recursive: bool,
    roots: &ProtectedRoots<'_>,
) -> Result<(), String> {
    let entry = entry_refusal(target, roots, true)?;
    let meta = std::fs::symlink_metadata(&entry)
        .map_err(|error| format!("{}: {error}", entry.display()))?;
    let removed = match (meta.is_dir(), recursive) {
        (true, true) => std::fs::remove_dir_all(&entry),
        (true, false) => std::fs::remove_dir(&entry),
        (false, _) => std::fs::remove_file(&entry),
    };
    removed.map_err(|error| format!("{}: {error}", entry.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guard_blocks_data_config_symlinks_case_variants_ancestors_and_preserves_symlink_targets() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let config_dir = dir.path().join("config");
        let config_victim = config_dir.join("plugins").join("victim");
        let grants_dir = data_dir.join("PluginsV3");
        let other_plugin = data_dir.join("Plugins").join("victim");
        let own_plugin = data_dir.join("Plugins").join("mine");
        let own_storage = data_dir.join("PluginStorage").join("mine");
        let other_storage = data_dir.join("PluginStorage").join("victim");
        let outside = dir.path().join("workspace");
        for path in [
            &grants_dir,
            &config_victim,
            &other_plugin,
            &own_plugin,
            &own_storage,
            &other_storage,
            &outside,
        ] {
            std::fs::create_dir_all(path).unwrap();
        }
        let roots = ProtectedRoots {
            storage_dir: &own_storage,
            plugin_dir: &own_plugin,
            config_dir: &config_dir,
        };
        let grants_file = grants_dir.join("grants.json");
        std::fs::write(&grants_file, "{}").unwrap();
        assert!(path_refusal(&grants_file, &roots).is_err());
        assert!(path_refusal(&grants_dir.join("grants.json.tmp"), &roots).is_err());
        assert!(path_refusal(&other_plugin.join("main.ts"), &roots).is_err());
        assert!(path_refusal(&own_plugin.join("main.ts"), &roots).is_err());
        assert!(path_refusal(&config_victim.join("main.ts"), &roots).is_err());
        assert!(path_refusal(&other_storage.join("kv.json"), &roots).is_err());
        assert!(path_refusal(&own_storage.join("../../PluginsV3/grants.json"), &roots).is_err());
        assert!(entry_refusal(dir.path(), &roots, true).is_err());
        assert!(entry_refusal(&data_dir, &roots, true).is_err());
        assert!(entry_refusal(&config_dir, &roots, true).is_err());
        #[cfg(any(target_os = "macos", windows))]
        {
            assert!(
                entry_refusal(&dir.path().join("DATA"), &roots, true).is_err(),
                "differently cased protected root must be refused on case-insensitive filesystems"
            );
            assert!(
                entry_refusal(&dir.path().join("CONFIG"), &roots, true).is_err(),
                "differently cased config root must be refused"
            );
            assert!(
                rename_validated(
                    &dir.path().join("DATA"),
                    &outside.join("moved-data"),
                    &roots
                )
                .is_err(),
                "case-folded rename of protected data root must be refused"
            );
        }
        #[cfg(unix)]
        {
            let link_to_grants_dir = outside.join("hop");
            std::os::unix::fs::symlink(&grants_dir, &link_to_grants_dir).unwrap();
            assert!(
                path_refusal(
                    &link_to_grants_dir.join("../Plugins/victim/main.ts"),
                    &roots
                )
                .is_err()
            );
            let dangling = outside.join("dangling");
            std::os::unix::fs::symlink(grants_dir.join("grants.json.tmp"), &dangling).unwrap();
            assert!(path_refusal(&dangling, &roots).is_err());
            let inner_link = own_storage.join("escape");
            std::os::unix::fs::symlink(&grants_dir, &inner_link).unwrap();
            assert!(path_refusal(&inner_link.join("grants.json"), &roots).is_err());

            let kept_dir = outside.join("kept");
            std::fs::create_dir_all(&kept_dir).unwrap();
            std::fs::write(kept_dir.join("safe.txt"), "ok").unwrap();
            let link_to_kept = outside.join("kept-link");
            std::os::unix::fs::symlink(&kept_dir, &link_to_kept).unwrap();
            remove_validated(&link_to_kept, true, &roots).unwrap();
            assert!(std::fs::symlink_metadata(&link_to_kept).is_err());
            assert!(kept_dir.join("safe.txt").exists());
        }
        assert!(path_refusal(&own_storage.join("notes.txt"), &roots).is_ok());
        assert!(entry_refusal(&own_storage.join("notes.txt"), &roots, true).is_ok());
        assert!(path_refusal(&outside.join("readme.md"), &roots).is_ok());
        assert!(entry_refusal(&outside, &roots, true).is_ok());
    }
}
