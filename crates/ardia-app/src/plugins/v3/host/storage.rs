use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ardia_shell::{HostModule, Signature};
use parking_lot::Mutex;
use serde_json::Value;

use super::{PluginCtx, text_arg};

pub const STORAGE_FOLDER: &str = "PluginStorage";
pub const STORAGE_FILE: &str = "kv.json";
pub const MAX_KEY_BYTES: usize = 256;
pub const MAX_STORE_BYTES: usize = 4 * 1024 * 1024;

pub fn storage_dir(data_dir: &Path, id: &str) -> PathBuf {
    data_dir.join(STORAGE_FOLDER).join(id)
}

pub struct KvStore {
    path: PathBuf,
    entries: Mutex<Option<BTreeMap<String, Value>>>,
}

impl KvStore {
    pub fn new(dir: &Path) -> Self {
        KvStore {
            path: dir.join(STORAGE_FILE),
            entries: Mutex::new(None),
        }
    }

    fn loaded<R>(&self, use_it: impl FnOnce(&mut BTreeMap<String, Value>) -> R) -> R {
        let mut entries = self.entries.lock();
        let entries = entries.get_or_insert_with(|| {
            crate::plugins::folders::read_regular_capped(&self.path, MAX_STORE_BYTES as u64)
                .ok()
                .and_then(|text| serde_json::from_str(&text).ok())
                .unwrap_or_default()
        });
        use_it(entries)
    }

    fn save(&self, entries: &BTreeMap<String, Value>) -> Result<(), String> {
        let bytes = serde_json::to_vec(entries).map_err(|error| error.to_string())?;
        if bytes.len() > MAX_STORE_BYTES {
            return Err(format!(
                "plugin storage is limited to {} MB",
                MAX_STORE_BYTES / 1024 / 1024
            ));
        }
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let staged = self.path.with_extension("json.tmp");
        std::fs::write(&staged, bytes)
            .and_then(|()| std::fs::rename(&staged, &self.path))
            .map_err(|error| error.to_string())
    }

    pub fn get(&self, key: &str) -> Value {
        self.loaded(|entries| entries.get(key).cloned().unwrap_or(Value::Null))
    }

    pub fn set(&self, key: &str, value: Value) -> Result<(), String> {
        if key.is_empty() || key.len() > MAX_KEY_BYTES {
            return Err(format!("a storage key is 1 to {MAX_KEY_BYTES} bytes"));
        }
        self.loaded(|entries| {
            let previous = entries.insert(key.to_owned(), value);
            let saved = self.save(entries);
            if saved.is_err() {
                match previous {
                    Some(previous) => entries.insert(key.to_owned(), previous),
                    None => entries.remove(key),
                };
            }
            saved
        })
    }

    pub fn delete(&self, key: &str) -> Result<bool, String> {
        self.loaded(|entries| {
            let removed = entries.remove(key).is_some();
            if removed {
                self.save(entries)?;
            }
            Ok(removed)
        })
    }

    pub fn keys(&self) -> Vec<String> {
        self.loaded(|entries| entries.keys().cloned().collect())
    }

    pub fn clear(&self) -> Result<(), String> {
        self.loaded(|entries| {
            entries.clear();
            self.save(entries)
        })
    }
}

pub fn module(ctx: &Arc<PluginCtx>) -> HostModule {
    let store = Arc::new(KvStore::new(&ctx.storage_dir));
    let get_store = Arc::clone(&store);
    let get_ctx = Arc::clone(ctx);
    let set_store = Arc::clone(&store);
    let set_ctx = Arc::clone(ctx);
    let delete_store = Arc::clone(&store);
    let delete_ctx = Arc::clone(ctx);
    let keys_store = Arc::clone(&store);
    let keys_ctx = Arc::clone(ctx);
    let clear_ctx = Arc::clone(ctx);
    HostModule::new("ardia/storage")
        .doc("A persistent key-value store kept for this plugin alone.")
        .async_fn(
            "get",
            Signature::new().param("key", "string").returns("unknown"),
            move |args, responder| {
                let store = Arc::clone(&get_store);
                get_ctx.io(responder, move |_| {
                    Ok(store.get(&text_arg(&args, 0, "key")?))
                });
            },
        )
        .async_fn(
            "set",
            Signature::new()
                .param("key", "string")
                .param("value", "unknown")
                .returns("void"),
            move |args, responder| {
                let store = Arc::clone(&set_store);
                set_ctx.io(responder, move |_| {
                    let key = text_arg(&args, 0, "key")?;
                    store.set(&key, args.get(1).cloned().unwrap_or(Value::Null))?;
                    Ok(Value::Null)
                });
            },
        )
        .async_fn(
            "remove",
            Signature::new().param("key", "string").returns("boolean"),
            move |args, responder| {
                let store = Arc::clone(&delete_store);
                delete_ctx.io(responder, move |_| {
                    Ok(Value::Bool(store.delete(&text_arg(&args, 0, "key")?)?))
                });
            },
        )
        .async_fn(
            "keys",
            Signature::new().returns("string[]"),
            move |_, responder| {
                let store = Arc::clone(&keys_store);
                keys_ctx.io(responder, move |_| {
                    Ok(Value::Array(
                        store.keys().into_iter().map(Value::String).collect(),
                    ))
                });
            },
        )
        .async_fn(
            "clear",
            Signature::new().returns("void"),
            move |_, responder| {
                let store = Arc::clone(&store);
                clear_ctx.io(responder, move |_| store.clear().map(|()| Value::Null));
            },
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_persist_across_stores_and_bad_keys_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let store = KvStore::new(dir.path());
        assert_eq!(store.get("missing"), Value::Null);
        store
            .set("command", serde_json::json!(["mock", "--json"]))
            .unwrap();
        store.set("n", serde_json::json!(3)).unwrap();
        assert!(store.set("", Value::Null).is_err());
        assert!(
            store
                .set(&"k".repeat(MAX_KEY_BYTES + 1), Value::Null)
                .is_err()
        );
        let again = KvStore::new(dir.path());
        assert_eq!(again.get("command"), serde_json::json!(["mock", "--json"]));
        assert_eq!(again.keys(), vec!["command".to_owned(), "n".to_owned()]);
        assert!(again.delete("n").unwrap());
        assert!(!again.delete("n").unwrap());
        again.clear().unwrap();
        assert!(KvStore::new(dir.path()).keys().is_empty());
    }

    #[test]
    fn a_write_over_the_cap_is_refused_and_rolled_back() {
        let dir = tempfile::tempdir().unwrap();
        let store = KvStore::new(dir.path());
        store.set("small", Value::Bool(true)).unwrap();
        let huge = Value::String("x".repeat(MAX_STORE_BYTES));
        assert!(store.set("huge", huge).is_err());
        assert_eq!(store.get("huge"), Value::Null);
        assert_eq!(KvStore::new(dir.path()).keys(), vec!["small".to_owned()]);
    }
}
