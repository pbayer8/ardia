use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use super::fs::{MAX_LISTED, MAX_WATCHED_ENTRIES};
use super::fs_guard::{self, ProtectedRoots};
use super::fs_ops::Snapshot;

fn millis(time: std::io::Result<SystemTime>) -> Value {
    time.ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(Value::Null, |d| json!(d.as_millis() as u64))
}

fn win_meta_json(meta: &std::fs::Metadata) -> Value {
    let kind = if meta.is_symlink() {
        "symlink"
    } else if meta.is_dir() {
        "directory"
    } else if meta.is_file() {
        "file"
    } else {
        "other"
    };
    json!({
        "kind": kind,
        "size": meta.len(),
        "modified": millis(meta.modified()),
        "created": millis(meta.created()),
        "readonly": meta.permissions().readonly(),
    })
}

fn open_win_dir(
    resolved: &Path,
    roots: &ProtectedRoots<'_>,
) -> Result<(crate::plugins::beneath::Folder, PathBuf), String> {
    let folder = crate::plugins::beneath::Folder::open_read_only(resolved)
        .map_err(|error| format!("{}: {error}", resolved.display()))?;
    let real = folder
        .path()
        .map_err(|error| format!("{}: {error}", resolved.display()))?;
    fs_guard::check_resolved(&real, roots, false)?;
    Ok((folder, real))
}

fn open_win_parent(
    resolved: &Path,
    roots: &ProtectedRoots<'_>,
) -> Result<(crate::plugins::beneath::Folder, String), String> {
    let parent = resolved
        .parent()
        .ok_or_else(|| format!("{} has no parent folder", resolved.display()))?;
    let name = resolved
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| format!("{} has no file name", resolved.display()))?
        .to_owned();
    let folder = crate::plugins::beneath::Folder::open_read_only(parent)
        .map_err(|error| format!("{}: {error}", parent.display()))?;
    let handle_parent = folder
        .path()
        .map_err(|error| format!("{}: {error}", parent.display()))?;
    fs_guard::check_resolved(&handle_parent.join(&name), roots, false)?;
    Ok((folder, name))
}

pub fn stat_validated(entry: &Path, roots: &ProtectedRoots<'_>) -> Result<Value, String> {
    let entry = fs_guard::entry_refusal(entry, roots, false)?;
    if entry.parent().is_none() {
        let (folder, _) = open_win_dir(&entry, roots)?;
        let file = folder
            .pinned()
            .map_err(|error| format!("{}: {error}", entry.display()))?;
        let meta = file
            .metadata()
            .map_err(|error| format!("{}: {error}", entry.display()))?;
        return Ok(win_meta_json(&meta));
    }
    let (parent, name) = open_win_parent(&entry, roots)?;
    match parent.symlink_metadata_at(&name) {
        Ok(Some(meta)) => Ok(win_meta_json(&meta)),
        Ok(None) => Err(format!("{}: not found", entry.display())),
        Err(error) => Err(format!("{}: {error}", entry.display())),
    }
}

fn open_win_parent_optional(
    resolved: &Path,
    roots: &ProtectedRoots<'_>,
) -> Result<Option<(crate::plugins::beneath::Folder, String)>, String> {
    let parent = resolved
        .parent()
        .ok_or_else(|| format!("{} has no parent folder", resolved.display()))?;
    let name = resolved
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| format!("{} has no file name", resolved.display()))?
        .to_owned();
    let folder = match crate::plugins::beneath::Folder::open_read_only(parent) {
        Ok(folder) => folder,
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(format!("{}: {error}", parent.display())),
    };
    let handle_parent = folder
        .path()
        .map_err(|error| format!("{}: {error}", parent.display()))?;
    fs_guard::check_resolved(&handle_parent.join(&name), roots, false)?;
    Ok(Some((folder, name)))
}

pub fn exists_validated(entry: &Path, roots: &ProtectedRoots<'_>) -> Result<bool, String> {
    let entry = fs_guard::entry_refusal(entry, roots, false)?;
    if entry.parent().is_none() {
        return Ok(open_win_dir(&entry, roots).is_ok());
    }
    let Some((parent, name)) = open_win_parent_optional(&entry, roots)? else {
        return Ok(false);
    };
    match parent.symlink_metadata_at(&name) {
        Ok(Some(_)) => Ok(true),
        Ok(None) => Ok(false),
        Err(error) => Err(format!("{}: {error}", entry.display())),
    }
}

pub fn list_validated(target: &Path, roots: &ProtectedRoots<'_>) -> Result<Value, String> {
    let target = fs_guard::path_refusal(target, roots)?;
    let (folder, _) = open_win_dir(&target, roots)?;
    let names = folder
        .limited_names(MAX_LISTED)
        .map_err(|error| format!("{}: {error}", target.display()))?;
    let mut out = Vec::with_capacity(names.len());
    for name in names {
        let kind = match folder.symlink_metadata_at(&name) {
            Ok(Some(meta)) if meta.is_symlink() => "symlink",
            Ok(Some(meta)) if meta.is_dir() => "directory",
            Ok(Some(meta)) if meta.is_file() => "file",
            _ => "other",
        };
        out.push(json!({ "name": name, "kind": kind }));
    }
    out.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    Ok(Value::Array(out))
}

pub fn mkdir_validated(
    target: &Path,
    recursive: bool,
    roots: &ProtectedRoots<'_>,
) -> Result<(), String> {
    let target = fs_guard::path_refusal(target, roots)?;
    let mut missing = Vec::new();
    let mut probe = target.as_path();
    while !probe.exists() {
        let Some(name) = probe.file_name().and_then(|n| n.to_str()) else {
            break;
        };
        missing.push(name.to_owned());
        let Some(parent) = probe.parent() else {
            break;
        };
        probe = parent;
    }
    if missing.is_empty() {
        if recursive {
            let _ = open_win_dir(&target, roots)?;
            return Ok(());
        }
        return Err(format!("{}: already exists", target.display()));
    }
    if !recursive && missing.len() > 1 {
        return Err(format!("{}: parent folder doesn't exist", target.display()));
    }
    let (mut cur, _) = open_win_dir(probe, roots)?;
    for name in missing.into_iter().rev() {
        let next = if recursive {
            cur.create_folder(&name)
                .map_err(|error| format!("{}: {error}", target.display()))?;
            cur.folder_at(&name)
                .map_err(|error| format!("{}: {error}", target.display()))?
        } else {
            cur.create_folder_new(&name)
                .map_err(|error| format!("{}: {error}", target.display()))?
        };
        let next_path = next
            .path()
            .map_err(|error| format!("{}: {error}", target.display()))?;
        fs_guard::check_resolved(&next_path, roots, false)?;
        cur = next;
    }
    Ok(())
}

pub enum WatchHandle {
    Dir {
        folder: crate::plugins::beneath::Folder,
        base: PathBuf,
    },
    Entry {
        parent: crate::plugins::beneath::Folder,
        name: String,
        path: PathBuf,
    },
}

pub fn open_watch(target: &Path, roots: &ProtectedRoots<'_>) -> Result<WatchHandle, String> {
    let real = fs_guard::path_refusal(target, roots)?;
    if let Ok((folder, base)) = open_win_dir(&real, roots) {
        return Ok(WatchHandle::Dir { folder, base });
    }
    let (parent, name) = open_win_parent(&real, roots)?;
    Ok(WatchHandle::Entry {
        parent,
        name,
        path: real,
    })
}

pub fn snapshot_handle(handle: &WatchHandle) -> Snapshot {
    let mut seen = Snapshot::new();
    match handle {
        WatchHandle::Entry { parent, name, path } => {
            if let Ok(Some(meta)) = parent.symlink_metadata_at(name) {
                seen.insert(path.clone(), (meta.len(), meta.modified().ok()));
            }
        }
        WatchHandle::Dir { folder, base } => {
            if let Ok(file) = folder.pinned()
                && let Ok(meta) = file.metadata()
            {
                seen.insert(base.clone(), (meta.len(), meta.modified().ok()));
            }
            if let Ok(names) = folder.limited_names(MAX_WATCHED_ENTRIES) {
                for name in names {
                    if let Ok(Some(meta)) = folder.symlink_metadata_at(&name) {
                        seen.insert(base.join(&name), (meta.len(), meta.modified().ok()));
                    }
                }
            }
        }
    }
    seen
}
