use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use ardia_shell::{HostModule, Signature};
use base64::Engine as _;
use parking_lot::Mutex;
use serde_json::{Value, json};

use super::fs_guard;
use super::fs_ops::{self, Snapshot};
use super::{PluginCtx, STOPPED, number_arg, options_arg, text_arg};

pub const MODULE: &str = "ardia/fs";
pub const MAX_READ_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_LISTED: usize = 10_000;
pub const MAX_WATCHES: usize = 32;
pub const WATCH_EVERY: Duration = Duration::from_millis(400);
pub const MAX_WATCHED_ENTRIES: usize = 4096;

fn roots(ctx: &PluginCtx) -> fs_guard::ProtectedRoots<'_> {
    fs_guard::ProtectedRoots {
        storage_dir: &ctx.storage_dir,
        plugin_dir: &ctx.dir,
        config_dir: &ctx.config_dir,
    }
}

fn expand_path(ctx: &PluginCtx, raw: &str) -> Result<PathBuf, String> {
    if raw.is_empty() || raw.len() > 4096 || raw.contains('\0') {
        return Err("a path must be 1 to 4096 bytes".into());
    }
    if raw == "~" || raw.starts_with("~/") {
        let home = crate::plugins::folders::home_dir().ok_or("there's no home folder")?;
        Ok(home.join(raw.trim_start_matches('~').trim_start_matches('/')))
    } else {
        let given = PathBuf::from(raw);
        if given.is_absolute() {
            Ok(given)
        } else {
            Ok(ctx.storage_dir.join(given))
        }
    }
}

pub fn resolve(ctx: &PluginCtx, raw: &str) -> Result<PathBuf, String> {
    let path = expand_path(ctx, raw)?;
    fs_guard::path_refusal(&path, &roots(ctx))
}

fn resolve_entry(ctx: &PluginCtx, raw: &str, for_mutation: bool) -> Result<PathBuf, String> {
    let path = expand_path(ctx, raw)?;
    fs_guard::entry_refusal(&path, &roots(ctx), for_mutation)
}

fn io_error(path: &Path, error: std::io::Error) -> String {
    format!("{}: {error}", path.display())
}

fn millis(time: std::io::Result<SystemTime>) -> Value {
    time.ok()
        .and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map_or(Value::Null, |since| json!(since.as_millis() as u64))
}

pub fn stat(path: &Path) -> Result<Value, String> {
    let meta = std::fs::symlink_metadata(path).map_err(|error| io_error(path, error))?;
    let kind = if meta.is_symlink() {
        "symlink"
    } else if meta.is_dir() {
        "directory"
    } else if meta.is_file() {
        "file"
    } else {
        "other"
    };
    Ok(json!({
        "kind": kind,
        "size": meta.len(),
        "modified": millis(meta.modified()),
        "created": millis(meta.created()),
        "readonly": meta.permissions().readonly(),
    }))
}

fn read_file(file: std::fs::File, path: &Path, encoding: &str, cap: u64) -> Result<Value, String> {
    use std::io::Read as _;
    let too_big = || {
        format!(
            "{} is over {} MB",
            path.display(),
            cap.div_ceil(1024 * 1024)
        )
    };
    let meta = file.metadata().map_err(|error| io_error(path, error))?;
    if !meta.is_file() {
        return Err(format!("{} isn't a regular file", path.display()));
    }
    if meta.len() > cap {
        return Err(too_big());
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(cap + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| io_error(path, error))?;
    if bytes.len() as u64 > cap {
        return Err(too_big());
    }
    match encoding {
        "base64" => Ok(Value::String(
            base64::engine::general_purpose::STANDARD.encode(bytes),
        )),
        _ => Ok(Value::String(String::from_utf8_lossy(&bytes).into_owned())),
    }
}

#[cfg(test)]
pub fn read(path: &Path, encoding: &str) -> Result<Value, String> {
    read_capped(path, encoding, MAX_READ_BYTES)
}

#[cfg(test)]
fn read_capped(path: &Path, encoding: &str, cap: u64) -> Result<Value, String> {
    use crate::fs_modes::OpenFlags as _;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .open_flags(crate::fs_modes::NO_WAIT)
        .open(path)
        .map_err(|error| io_error(path, error))?;
    read_file(file, path, encoding, cap)
}

fn decode_write_bytes(data: &str, encoding: &str) -> Result<Vec<u8>, String> {
    match encoding {
        "base64" => base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|_| "data isn't base64".to_owned()),
        _ => Ok(data.as_bytes().to_vec()),
    }
}

fn write_bytes(mut file: std::fs::File, path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write as _;
    file.write_all(bytes).map_err(|error| io_error(path, error))
}

fn write_guarded(
    path: &Path,
    data: &str,
    encoding: &str,
    append: bool,
    roots: &fs_guard::ProtectedRoots<'_>,
) -> Result<(), String> {
    let bytes = decode_write_bytes(data, encoding)?;
    let file = fs_guard::open_write(path, roots, append)?;
    write_bytes(file, path, &bytes)
}

#[cfg(test)]
pub fn write(path: &Path, data: &str, encoding: &str, append: bool) -> Result<(), String> {
    let bytes = decode_write_bytes(data, encoding)?;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .append(append)
        .truncate(!append)
        .open(path)
        .map_err(|error| io_error(path, error))?;
    write_bytes(file, path, &bytes)
}

pub fn list(path: &Path) -> Result<Value, String> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(path).map_err(|error| io_error(path, error))? {
        if out.len() >= MAX_LISTED {
            break;
        }
        let Ok(entry) = entry else {
            continue;
        };
        let kind = match entry.file_type() {
            Ok(kind) if kind.is_symlink() => "symlink",
            Ok(kind) if kind.is_dir() => "directory",
            Ok(kind) if kind.is_file() => "file",
            _ => "other",
        };
        out.push(json!({ "name": entry.file_name().to_string_lossy(), "kind": kind }));
    }
    out.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    Ok(Value::Array(out))
}

#[cfg(test)]
fn snapshot(path: &Path) -> Snapshot {
    let mut seen = Snapshot::new();
    let mut note = |path: PathBuf| {
        if let Ok(meta) = std::fs::symlink_metadata(&path) {
            seen.insert(path, (meta.len(), meta.modified().ok()));
        }
    };
    note(path.to_path_buf());
    if let Ok(entries) = std::fs::read_dir(path) {
        for entry in entries.flatten().take(MAX_WATCHED_ENTRIES) {
            note(entry.path());
        }
    }
    seen
}

pub fn changes(before: &Snapshot, after: &Snapshot) -> Vec<(PathBuf, &'static str)> {
    let mut out = Vec::new();
    for (path, stamp) in after {
        match before.get(path) {
            None => out.push((path.clone(), "created")),
            Some(old) if old != stamp => out.push((path.clone(), "modified")),
            Some(_) => {}
        }
    }
    for path in before.keys() {
        if !after.contains_key(path) {
            out.push((path.clone(), "removed"));
        }
    }
    out
}

#[derive(Default)]
struct Watches {
    next: AtomicU64,
    live: Mutex<BTreeMap<u64, Arc<AtomicBool>>>,
}

fn watch(
    ctx: &Arc<PluginCtx>,
    watches: &Arc<Watches>,
    handle: fs_ops::WatchHandle,
) -> Result<Value, String> {
    let mut live = watches.live.lock();
    if live.len() >= MAX_WATCHES {
        return Err(format!("a plugin watches at most {MAX_WATCHES} paths"));
    }
    let id = watches.next.fetch_add(1, Ordering::Relaxed) + 1;
    let stop = Arc::new(AtomicBool::new(false));
    live.insert(id, Arc::clone(&stop));
    drop(live);
    let started = ctx.spawn_thread("fs-watch", move |ctx| {
        let mut before = fs_ops::snapshot_handle(&handle);
        while !stop.load(Ordering::Acquire) && ctx.alive() {
            std::thread::sleep(WATCH_EVERY);
            let after = fs_ops::snapshot_handle(&handle);
            for (changed, kind) in changes(&before, &after) {
                ctx.emit(
                    MODULE,
                    "changed",
                    &json!({ "id": id, "path": changed.to_string_lossy(), "kind": kind }),
                );
            }
            before = after;
        }
    });
    if !started {
        watches.live.lock().remove(&id);
        return Err(STOPPED.into());
    }
    Ok(json!(id))
}

pub fn module(ctx: &Arc<PluginCtx>) -> HostModule {
    let watches = Arc::new(Watches::default());
    {
        let watches = Arc::clone(&watches);
        ctx.teardown.on_close(Box::new(move || {
            for (_, stop) in std::mem::take(&mut *watches.live.lock()) {
                stop.store(true, Ordering::Release);
            }
        }));
    }
    let path_call =
        |ctx: &Arc<PluginCtx>, run: fn(&PluginCtx, PathBuf, &[Value]) -> Result<Value, String>| {
            let ctx = Arc::clone(ctx);
            move |args: Vec<Value>, responder: ardia_shell::Responder| {
                ctx.io(responder, move |ctx| {
                    let path = resolve(ctx, &text_arg(&args, 0, "path")?)?;
                    run(ctx, path, &args)
                });
            }
        };
    let entry_call =
        |ctx: &Arc<PluginCtx>,
         for_mutation: bool,
         run: fn(&PluginCtx, PathBuf, &[Value]) -> Result<Value, String>| {
            let ctx = Arc::clone(ctx);
            move |args: Vec<Value>, responder: ardia_shell::Responder| {
                ctx.io(responder, move |ctx| {
                    let path = resolve_entry(ctx, &text_arg(&args, 0, "path")?, for_mutation)?;
                    run(ctx, path, &args)
                });
            }
        };
    let watch_ctx = Arc::clone(ctx);
    let watch_set = Arc::clone(&watches);
    let unwatch_set = Arc::clone(&watches);
    HostModule::new(MODULE)
        .doc("Reads and writes files with your account's access.")
        .async_fn(
            "readText",
            Signature::new().param("path", "string").returns("string"),
            path_call(ctx, |ctx, path, _| {
                let file = fs_guard::open_read(&path, &roots(ctx))?;
                read_file(file, &path, "utf8", MAX_READ_BYTES)
            }),
        )
        .async_fn(
            "readBase64",
            Signature::new().param("path", "string").returns("string"),
            path_call(ctx, |ctx, path, _| {
                let file = fs_guard::open_read(&path, &roots(ctx))?;
                read_file(file, &path, "base64", MAX_READ_BYTES)
            }),
        )
        .async_fn(
            "writeText",
            Signature::new()
                .param("path", "string")
                .param("text", "string")
                .param("options", "{ append?: boolean }")
                .returns("void"),
            path_call(ctx, |ctx, path, args| {
                let append = options_arg(args, 2)
                    .get("append")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let text = text_arg(args, 1, "text")?;
                write_guarded(&path, &text, "utf8", append, &roots(ctx)).map(|()| Value::Null)
            }),
        )
        .async_fn(
            "writeBase64",
            Signature::new()
                .param("path", "string")
                .param("data", "string")
                .returns("void"),
            path_call(ctx, |ctx, path, args| {
                let data = text_arg(args, 1, "data")?;
                write_guarded(&path, &data, "base64", false, &roots(ctx)).map(|()| Value::Null)
            }),
        )
        .async_fn(
            "stat",
            Signature::new().param("path", "string").returns(
                "{ kind: string; size: number; modified: number | null; created: number | null; readonly: boolean }",
            ),
            entry_call(ctx, false, |ctx, path, _| {
                fs_ops::stat_validated(&path, &roots(ctx))
            }),
        )
        .async_fn(
            "exists",
            Signature::new().param("path", "string").returns("boolean"),
            entry_call(ctx, false, |ctx, path, _| {
                fs_ops::exists_validated(&path, &roots(ctx)).map(Value::Bool)
            }),
        )
        .async_fn(
            "readDir",
            Signature::new()
                .param("path", "string")
                .returns("{ name: string; kind: string }[]"),
            path_call(ctx, |ctx, path, _| {
                fs_ops::list_validated(&path, &roots(ctx))
            }),
        )
        .async_fn(
            "mkdir",
            Signature::new()
                .param("path", "string")
                .param("options", "{ recursive?: boolean }")
                .returns("void"),
            path_call(ctx, |ctx, path, args| {
                let recursive = options_arg(args, 1)
                    .get("recursive")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                fs_ops::mkdir_validated(&path, recursive, &roots(ctx)).map(|()| Value::Null)
            }),
        )
        .async_fn(
            "remove",
            Signature::new()
                .param("path", "string")
                .param("options", "{ recursive?: boolean }")
                .returns("void"),
            entry_call(ctx, true, |ctx, path, args| {
                let recursive = options_arg(args, 1)
                    .get("recursive")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                fs_guard::remove_validated(&path, recursive, &roots(ctx)).map(|()| Value::Null)
            }),
        )
        .async_fn(
            "rename",
            Signature::new()
                .param("from", "string")
                .param("to", "string")
                .returns("void"),
            entry_call(ctx, true, |ctx, from, args| {
                let to = resolve_entry(ctx, &text_arg(args, 1, "to")?, true)?;
                fs_guard::rename_validated(&from, &to, &roots(ctx)).map(|()| Value::Null)
            }),
        )
        .async_fn(
            "watch",
            Signature::new().param("path", "string").returns("number"),
            move |args, responder| {
                let watches = Arc::clone(&watch_set);
                watch_ctx.io(responder, move |ctx| {
                    let path = resolve(ctx, &text_arg(&args, 0, "path")?)?;
                    let handle = fs_ops::open_watch(&path, &roots(ctx))?;
                    watch(ctx, &watches, handle)
                });
            },
        )
        .sync_fn(
            "unwatch",
            Signature::new().param("id", "number").returns("boolean"),
            move |args| {
                let id = number_arg(&args, 0, "id")?;
                let stop = unwatch_set.live.lock().remove(&id);
                if let Some(stop) = stop.as_ref() {
                    stop.store(true, Ordering::Release);
                }
                Ok(Value::Bool(stop.is_some()))
            },
        )
        .event(
            "changed",
            "{ id: number; path: string; kind: \"created\" | \"modified\" | \"removed\" }",
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_writes_and_listings_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        write(&file, "hello", "utf8", false).unwrap();
        write(&file, " world", "utf8", true).unwrap();
        assert_eq!(read(&file, "utf8").unwrap(), json!("hello world"));
        assert_eq!(read(&file, "base64").unwrap(), json!("aGVsbG8gd29ybGQ="));
        write(&dir.path().join("b.bin"), "AAEC", "base64", false).unwrap();
        assert_eq!(
            std::fs::read(dir.path().join("b.bin")).unwrap(),
            vec![0, 1, 2]
        );
        let data = dir.path().join("data");
        let storage = data.join("PluginStorage").join("mine");
        let plugin = data.join("Plugins").join("mine");
        let config = dir.path().join("config");
        for path in [&storage, &plugin, &config] {
            std::fs::create_dir_all(path).unwrap();
        }
        let guard_roots = fs_guard::ProtectedRoots {
            storage_dir: &storage,
            plugin_dir: &plugin,
            config_dir: &config,
        };
        let guarded_bin = storage.join("guarded.bin");
        write_guarded(&guarded_bin, "AAEC", "base64", false, &guard_roots).unwrap();
        assert!(
            write_guarded(&guarded_bin, "not base64!!!", "base64", false, &guard_roots).is_err()
        );
        assert_eq!(
            std::fs::read(&guarded_bin).unwrap(),
            vec![0, 1, 2],
            "invalid base64 must not truncate an existing file"
        );
        assert!(
            write_guarded(
                &storage.join("never.bin"),
                "not base64!!!",
                "base64",
                false,
                &guard_roots
            )
            .is_err()
        );
        assert!(
            !storage.join("never.bin").exists(),
            "invalid base64 must not create a new file"
        );
        let listed = list(dir.path()).unwrap();
        assert_eq!(listed[0]["name"], "a.txt");
        assert_eq!(stat(&file).unwrap()["kind"], "file");
        assert!(stat(&dir.path().join("missing")).is_err());
    }

    #[test]
    fn reads_stop_at_the_cap_and_refuse_anything_but_a_regular_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("big.txt");
        std::fs::write(&file, vec![b'a'; 64]).unwrap();
        assert_eq!(
            read_capped(&file, "utf8", 64).unwrap(),
            json!("a".repeat(64))
        );
        let refused = read_capped(&file, "utf8", 63).unwrap_err();
        assert!(refused.contains("is over"), "{refused}");
        assert!(read(dir.path(), "utf8").is_err());
        #[cfg(unix)]
        {
            let folder = read(dir.path(), "utf8").unwrap_err();
            assert!(folder.contains("isn't a regular file"), "{folder}");
            let endless = read(Path::new("/dev/zero"), "utf8").unwrap_err();
            assert!(endless.contains("isn't a regular file"), "{endless}");
            let fifo = dir.path().join("pipe");
            let name = std::ffi::CString::new(fifo.to_string_lossy().as_bytes()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
            let piped = read(&fifo, "utf8").unwrap_err();
            assert!(piped.contains("isn't a regular file"), "{piped}");
        }
    }

    #[test]
    fn snapshots_report_created_modified_and_removed_entries() {
        let dir = tempfile::tempdir().unwrap();
        let before = snapshot(dir.path());
        std::fs::write(dir.path().join("x"), "1").unwrap();
        let after = snapshot(dir.path());
        let found = changes(&before, &after);
        assert!(
            found
                .iter()
                .any(|(path, kind)| path.ends_with("x") && *kind == "created")
        );
        std::fs::remove_file(dir.path().join("x")).unwrap();
        let gone = snapshot(dir.path());
        assert!(
            changes(&after, &gone)
                .iter()
                .any(|(path, kind)| path.ends_with("x") && *kind == "removed")
        );
    }
}
