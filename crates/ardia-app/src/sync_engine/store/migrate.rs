use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ardia_state::sync::{DOCUMENT_VERSION, SyncDoc};
use ardia_state::sync_engine::scope::{LogFile, ScopeState, start_rebase};
use ardia_state::sync_engine::sync_core::SyncKeys;
use ardia_state::sync_engine::{Clock, IndexMap, apply_batches, restore_journal};
use ardia_telemetry::{Consent, counts};
use base64::Engine;
use serde_json::{Map, Value, json};

use super::durable::{Barrier, Durable, MAX_READ, flush_dir_barrier, write_atomic};
use super::model::{
    CommitError, Effect, Generation, HeadId, OpenError, Scopes, Txn, new_setup, new_sgen,
};
use super::writer::store_root;
use super::{StoreHandle, SyncStore, shared};

pub const LEGACY_DOC: &str = "sync.json";
pub const LEGACY_STATE: &str = "sync-state.nns";
pub const LEGACY_JOURNAL: &str = "sync-journal.nns";
pub const MOVED_TO: &str = "movedTo";
pub const MIGRATIONS: &str = "sync_store_migrations";
pub const MIGRATION_FAILURES: &str = "sync_store_migration_failures";
pub const MIGRATION_OVERSIZED: &str = "sync_store_migration_oversized";
pub const MAX_LEGACY_JOURNAL: u64 = 1_000_000_000;
const APP_SCOPE: &str = "app";
const LOCAL_FILE_ID: &str = "state";
const CHECKPOINT_VERSION: u64 = 1;
const PART_VERSION: u64 = 1;
const SCOPE_GEN: &str = "scopeGen";
const REBASE_SCOPES: &str = "rebaseScopes";
const SEQS: &str = "seqs";
pub const LEGACY_INPUT: &str = "legacyInput";
pub const LEGACY_STOPPED: &str = "legacyStopped";
pub const KEYS_HELD: &str = "KEYS-HELD";
pub const FOLDED: &str = "FOLDED";
const MAX_FOLDED: u64 = 1024 * 1024;
pub const LEGACY_KEYS_HELD: &str = "sync_store_legacy_keys_held";
pub const LEGACY_PARTS_LEFT: &str = "sync_store_legacy_parts_left";
pub const LEGACY_DISCARDS: &str = "sync_store_legacy_discards";
pub const STOPS_UNRECORDED_BESIDE_OLD_FILES: &str = "sync_store_stops_unrecorded_beside_old_files";
const KEPT_COPY: &str = "sync-legacy-";
pub const MARKER: &str = "LEGACY";

pub type InputSet = BTreeMap<String, String>;

pub type KeyFor<'a> = &'a dyn Fn(&str) -> Option<Arc<SyncKeys>>;

fn legacy_part(n: usize) -> String {
    format!("sync-journal-{n}.nns")
}

fn is_legacy_part(name: &str) -> bool {
    name.strip_prefix("sync-journal-")
        .and_then(|rest| rest.strip_suffix(".nns"))
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

pub fn stub_bytes() -> Vec<u8> {
    format!(
        "{{\"v\":{},\"{MOVED_TO}\":\"sync/\"}}",
        DOCUMENT_VERSION + 1
    )
    .into_bytes()
}

pub fn legacy_aside(data_dir: &Path, generation: u64) -> PathBuf {
    store_root(data_dir).join(format!("legacy-g{generation}"))
}

#[derive(Clone, Debug, PartialEq)]
pub enum LegacyDoc {
    Missing,
    Stub,
    Unreadable,
    Unsupported,
    Doc(Box<SyncDoc>),
}

fn parse_legacy_doc(bytes: &[u8]) -> LegacyDoc {
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return LegacyDoc::Missing;
    }
    let Ok(Value::Object(map)) = serde_json::from_slice::<Value>(bytes) else {
        return LegacyDoc::Unreadable;
    };
    let version = match map.get("v") {
        None => 0,
        Some(v) => match v.as_u64() {
            Some(v) => v,
            None => return LegacyDoc::Unreadable,
        },
    };
    if let Some(path) = map.get(MOVED_TO) {
        return if version == DOCUMENT_VERSION + 1
            && map.len() == 2
            && path.as_str() == Some("sync/")
        {
            LegacyDoc::Stub
        } else {
            LegacyDoc::Unreadable
        };
    }
    if version > DOCUMENT_VERSION {
        return LegacyDoc::Unsupported;
    }
    LegacyDoc::Doc(Box::new(SyncDoc::from_legacy_value(&Value::Object(map))))
}

pub fn read_legacy_doc(fs: &dyn Durable, data_dir: &Path) -> io::Result<LegacyDoc> {
    Ok(match fs.read(&data_dir.join(LEGACY_DOC))? {
        None => LegacyDoc::Missing,
        Some(bytes) => parse_legacy_doc(&bytes),
    })
}

pub fn legacy_doc(fs: &dyn Durable, data_dir: &Path) -> Option<SyncDoc> {
    match read_legacy_doc(fs, data_dir) {
        Ok(LegacyDoc::Doc(doc)) => Some(*doc),
        _ => None,
    }
}

pub fn deferred(fs: &dyn Durable, data_dir: &Path) -> bool {
    still_deferred(fs, data_dir).unwrap_or(false)
}

pub fn still_deferred(fs: &dyn Durable, data_dir: &Path) -> io::Result<bool> {
    let Some(bytes) = fs.read(&data_dir.join(LEGACY_DOC))? else {
        return Ok(false);
    };
    let legacy = parse_legacy_doc(&bytes);
    match &legacy {
        LegacyDoc::Doc(_) => {}
        LegacyDoc::Unsupported => {
            return Err(io::Error::other(
                "sync.json is from a newer version of Ardia",
            ));
        }
        LegacyDoc::Unreadable => {
            return Err(io::Error::other("sync.json is unreadable"));
        }
        LegacyDoc::Missing | LegacyDoc::Stub => return Ok(false),
    }
    let head = super::read_head_doc(fs, data_dir)
        .map_err(|problem| io::Error::other(problem.to_string()))?;
    Ok(!consumed(fs, data_dir, &legacy, &bytes, head.as_ref())?)
}

fn object_subset(raw: &Value, decoded: &Value) -> bool {
    match (raw, decoded) {
        (Value::Object(raw_map), Value::Object(dec_map)) => raw_map
            .iter()
            .all(|(k, v)| dec_map.get(k).is_some_and(|dv| object_subset(v, dv))),
        _ => raw == decoded,
    }
}

fn legacy_preserved(raw: &Value, decoded: &Value) -> bool {
    let (Some(raw_map), Some(dec_map)) = (raw.as_object(), decoded.as_object()) else {
        return false;
    };
    raw_map.iter().all(|(name, raw_val)| match name.as_str() {
        "v" => true,
        "lastSyncedAt" | "setupAt" => {
            if raw_val.is_null() {
                dec_map.get(name).is_none_or(Value::is_null)
            } else {
                ardia_state::json::as_millis(raw_val).is_some()
                    && ardia_state::json::as_millis(raw_val)
                        == dec_map.get(name).and_then(Value::as_i64)
            }
        }
        "types" => match (raw_val, dec_map.get(name)) {
            (Value::Null, _) => true,
            (Value::Object(rm), Some(Value::Object(dm))) => {
                rm.iter().all(|(k, v)| dm.get(k) == Some(v))
            }
            _ => false,
        },
        "profiles" => match (raw_val, dec_map.get(name)) {
            (Value::Object(rm), Some(Value::Object(dm))) => rm
                .iter()
                .all(|(k, rv)| dm.get(k).is_some_and(|dv| object_subset(rv, dv))),
            _ => false,
        },
        _ => dec_map.get(name) == Some(raw_val),
    })
}

fn patch_value(
    raw: &mut Map<String, Value>,
    before: &Map<String, Value>,
    after: &Map<String, Value>,
    path: &mut Vec<String>,
) -> Result<(), String> {
    for key in before
        .keys()
        .chain(after.keys().filter(|key| !before.contains_key(*key)))
    {
        let (was, next) = (before.get(key), after.get(key));
        if was == next {
            continue;
        }
        path.push(key.clone());
        let problem = |why| format!("sync.json {} {why}", path.join("."));
        let remove_queue = path.len() == 1 && key == "tabCloses" && next.is_none();
        let empty_queue = Map::new();
        let updated_object = next
            .and_then(Value::as_object)
            .or_else(|| remove_queue.then_some(&empty_queue));
        if path.len() == 2
            && path[0] == "tabCloses"
            && was.is_none_or(Value::is_array)
            && next.is_none_or(Value::is_array)
        {
            let previous = was.and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
            let updated = next
                .and_then(Value::as_array)
                .map_or(&[][..], Vec::as_slice);
            let saved = raw
                .entry(key.clone())
                .or_insert_with(|| Value::Array(Vec::new()));
            let list = saved
                .as_array_mut()
                .ok_or_else(|| problem("isn't an array"))?;
            list.retain(|value| !previous.contains(value) || updated.contains(value));
            for value in updated.iter().filter(|value| !previous.contains(value)) {
                if !list.contains(value) {
                    list.push(value.clone());
                }
            }
            if list.is_empty() && next.is_none() {
                raw.remove(key);
            }
        } else if let Some(updated) = updated_object
            && was.is_none_or(Value::is_object)
        {
            let previous = was.and_then(Value::as_object).cloned().unwrap_or_default();
            let saved = raw
                .entry(key.clone())
                .or_insert_with(|| Value::Object(Map::new()));
            if path.len() == 1 && key == "types" && saved.is_null() {
                *saved = Value::Object(Map::new());
            }
            let saved = saved
                .as_object_mut()
                .ok_or_else(|| problem("isn't an object"))?;
            if path.len() == 2
                && path[0] == "profiles"
                && saved.get("syncId") != previous.get("syncId")
            {
                return Err(problem("was linked again by another writer"));
            }
            patch_value(saved, &previous, updated, path)?;
            if remove_queue && saved.is_empty() {
                raw.remove(key);
            }
        } else {
            let saved = raw.get(key);
            let same = saved == was
                || (saved.is_none()
                    && was.is_some_and(|value| {
                        value.is_null()
                            || value == &Value::Bool(false)
                            || (path.len() == 2
                                && path[0] == "types"
                                && value == &Value::Bool(true))
                    }))
                || (path.len() == 2
                    && path[0] == "profiles"
                    && matches!((saved, was), (Some(saved), Some(was))
                        if saved.get("syncId").is_some() && saved.get("syncId") == was.get("syncId")
                        && legacy_preserved_profile(saved, was)));
            if !same && saved != next {
                return Err(problem("changed before this edit could be saved"));
            }
            if let Some(value) = next {
                raw.insert(key.clone(), value.clone());
            } else {
                raw.remove(key);
            }
        }
        path.pop();
    }
    Ok(())
}

fn legacy_preserved_profile(saved: &Value, was: &Value) -> bool {
    object_subset(saved, was) && object_subset(was, saved)
        || (saved.get("enabled").is_none()
            && was.get("enabled") == Some(&Value::Bool(false))
            && saved
                .as_object()
                .zip(was.as_object())
                .is_some_and(|(saved, was)| {
                    was.len() == saved.len() + 1
                        && saved.iter().all(|(key, val)| was.get(key) == Some(val))
                }))
}

pub fn replay_tab_closes(
    baseline: &SyncDoc,
    local: &SyncDoc,
    migrated: &SyncDoc,
) -> Result<Option<Value>, String> {
    let queue = |doc: &SyncDoc| {
        doc.extra.get("tabCloses").map_or_else(Map::new, |value| {
            Map::from_iter([("tabCloses".to_owned(), value.clone())])
        })
    };
    let mut result = queue(migrated);
    patch_value(
        &mut result,
        &queue(baseline),
        &queue(local),
        &mut Vec::new(),
    )?;
    Ok(result.shift_remove("tabCloses"))
}

pub fn waiting_legacy_doc(fs: &dyn Durable, data_dir: &Path) -> Result<SyncDoc, String> {
    match read_legacy_doc(fs, data_dir) {
        Ok(LegacyDoc::Doc(doc)) => Ok(*doc),
        Ok(_) => Err("sync.json isn't waiting to move anymore".into()),
        Err(problem) => Err(format!("sync.json couldn't be read: {problem}")),
    }
}

pub fn check_absent_legacy_profile(
    fs: &dyn Durable,
    data_dir: &Path,
    profile: &str,
) -> Result<(), String> {
    let bytes = fs
        .read(&data_dir.join(LEGACY_DOC))
        .map_err(|problem| format!("sync.json couldn't be read: {problem}"))?
        .ok_or_else(|| "sync.json is gone".to_owned())?;
    if !matches!(parse_legacy_doc(&bytes), LegacyDoc::Doc(_)) {
        return Err("sync.json isn't waiting to move anymore".into());
    }
    let raw: Value = serde_json::from_slice(&bytes)
        .map_err(|problem| format!("sync.json couldn't be read: {problem}"))?;
    if raw.get("profiles").is_some_and(|profiles| {
        profiles
            .as_object()
            .is_none_or(|profiles| profiles.contains_key(profile))
    }) {
        return Err("the profile link in sync.json couldn't be read".into());
    }
    Ok(())
}

pub fn patch_legacy_doc(
    fs: &dyn Durable,
    data_dir: &Path,
    before: &SyncDoc,
    after: &SyncDoc,
) -> Result<(), String> {
    let bytes = fs
        .read(&data_dir.join(LEGACY_DOC))
        .map_err(|problem| format!("sync.json couldn't be read: {problem}"))?
        .ok_or_else(|| "sync.json is gone".to_owned())?;
    if !matches!(parse_legacy_doc(&bytes), LegacyDoc::Doc(_)) {
        return Err("sync.json isn't waiting to move anymore".into());
    }
    let mut raw: Map<String, Value> = serde_json::from_slice(&bytes)
        .map_err(|problem| format!("sync.json couldn't be read: {problem}"))?;
    let before = before.to_value();
    let after = after.to_value();
    patch_value(
        &mut raw,
        before.as_object().expect("sync doc is an object"),
        after.as_object().expect("sync doc is an object"),
        &mut Vec::new(),
    )?;
    let next = serde_json::to_vec(&raw).map_err(|problem| problem.to_string())?;
    if next != bytes {
        write_atomic(fs, data_dir, LEGACY_DOC, &next).map_err(|problem| problem.to_string())?;
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Checkpoint {
    Absent,
    Accepted,
    Discarded,
}

pub struct Migration {
    pub generation: Generation,
    pub checkpoint: Checkpoint,
    pub folded: HashSet<String>,
}

pub enum Plan {
    Current,
    RepairStub,
    Locked,
    Migrate(Box<Migration>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Current,
    Deferred,
    Migrated(Checkpoint),
}

fn hlc_device(h: &str) -> &str {
    h.splitn(3, '.').nth(2).unwrap_or("")
}

fn names_device(scopes: &Scopes, device: &str) -> bool {
    scopes.values().any(|scope| {
        scope
            .journal
            .iter()
            .flatten()
            .any(|file| file.device == device)
            || scope.outbox.iter().any(|op| hlc_device(&op.h) == device)
    })
}

fn checkpoint_belongs(checkpoint: &Map<String, Value>, scopes: &Scopes, device: &str) -> bool {
    if let Some(owner) = checkpoint.get("device").and_then(Value::as_str) {
        return owner == device;
    }
    let suffix = checkpoint
        .get("clock")
        .and_then(Value::as_str)
        .map_or("", hlc_device);
    if !suffix.is_empty() {
        return suffix == device;
    }
    names_device(scopes, device)
}

fn upgraded(value: Value, field: &str, version: u64) -> Option<Map<String, Value>> {
    let Value::Object(map) = value else {
        return None;
    };
    let at = match map.get(field) {
        None => 0,
        Some(v) => v.as_u64()?,
    };
    (at <= version).then_some(map)
}

fn read_text(fs: &dyn Durable, dir: &Path, name: &str) -> Result<Option<String>, String> {
    match fs.read_regular(&dir.join(name)) {
        Ok(bytes) => Ok(bytes
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .filter(|t| !t.is_empty())),
        Err(problem) => Err(format!("{name} couldn't be read: {problem}")),
    }
}

fn open_sealed(keys: &SyncKeys, sealed: Option<&str>) -> Result<Option<String>, String> {
    let Some(sealed) = sealed else {
        return Ok(None);
    };
    let Ok(data) = base64::engine::general_purpose::STANDARD.decode(sealed.trim()) else {
        return Ok(None);
    };
    let Ok(plain) = keys.open_local(&data, LOCAL_FILE_ID) else {
        return Ok(None);
    };
    crate::sync_engine::vault::hide_legacy_passwords(&plain, keys)
        .map(Some)
        .ok_or_else(|| "a legacy sync file couldn't be read safely".to_owned())
}

fn over_journal(bytes: u64) -> String {
    format!("the old sync journal is {bytes} bytes, over the {MAX_LEGACY_JOURNAL} Ardia reads")
}

fn each_part(
    fs: &dyn Durable,
    dir: &Path,
    keys: &SyncKeys,
    mut fold: impl FnMut(&Map<String, Value>),
) -> Result<HashSet<String>, String> {
    let listed = journal_bytes(fs, dir);
    if listed > MAX_LEGACY_JOURNAL {
        return Err(over_journal(listed));
    }
    let mut read = 0u64;
    let mut decrypted = HashSet::new();
    let mut take = |name: &str, first: bool| -> Result<bool, String> {
        let ahead = read.saturating_add(size_on_disk(&dir.join(name)));
        if ahead > MAX_LEGACY_JOURNAL {
            return Err(over_journal(ahead));
        }
        let sealed = read_text(fs, dir, name)?;
        if sealed.is_none() && !first {
            return Ok(false);
        }
        read = read.saturating_add(sealed.as_ref().map_or(0, |sealed| sealed.len() as u64));
        if read > MAX_LEGACY_JOURNAL {
            return Err(over_journal(read));
        }
        let opened = open_sealed(keys, sealed.as_deref())?
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|v| upgraded(v, "version", PART_VERSION));
        if opened.is_some() {
            decrypted.insert(name.to_owned());
        }
        fold(&opened.unwrap_or_default());
        Ok(true)
    };
    take(LEGACY_JOURNAL, true)?;
    let mut n = 1;
    while take(&legacy_part(n), false)? {
        n += 1;
    }
    Ok(decrypted)
}

fn profile_scope(sync_id: &str) -> String {
    format!("p:{sync_id}")
}

fn live_scopes(doc: &SyncDoc) -> HashSet<String> {
    std::iter::once(APP_SCOPE.to_owned())
        .chain(doc.profiles.values().map(|l| profile_scope(&l.sync_id)))
        .collect()
}

pub fn fold_legacy(
    fs: &dyn Durable,
    dir: &Path,
    doc: &mut SyncDoc,
    keys: &SyncKeys,
) -> Result<(Scopes, Checkpoint, HashSet<String>), String> {
    let device = doc.device_id.clone().unwrap_or_default();
    let sealed = read_text(fs, dir, LEGACY_STATE)?;
    let on_disk = sealed.is_some();
    let opened = open_sealed(keys, sealed.as_deref())?
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| upgraded(v, "version", CHECKPOINT_VERSION))
        .map(|mut map| {
            if !map.get("covers").is_some_and(Value::is_number) {
                let scopes = Value::Object(map.clone());
                map = Map::new();
                map.insert("covers".into(), json!(-1));
                map.insert("scopes".into(), scopes);
            }
            map
        });
    let read_scopes = |checkpoint: &Map<String, Value>| -> Scopes {
        checkpoint
            .get("scopes")
            .and_then(Value::as_object)
            .map(|all| {
                all.iter()
                    .filter_map(|(name, scope)| {
                        ScopeState::from_value(scope).map(|s| (name.clone(), s))
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    let (checkpoint, mut scopes, verdict) = match opened {
        None if on_disk => (Map::new(), Scopes::new(), Checkpoint::Discarded),
        None => (Map::new(), Scopes::new(), Checkpoint::Absent),
        Some(map) => {
            let scopes = read_scopes(&map);
            if checkpoint_belongs(&map, &scopes, &device) {
                (map, scopes, Checkpoint::Accepted)
            } else {
                (Map::new(), Scopes::new(), Checkpoint::Discarded)
            }
        }
    };
    let covers = checkpoint
        .get("covers")
        .and_then(Value::as_i64)
        .unwrap_or(-1);
    let live = live_scopes(doc);
    let mut clock = Clock::new(&device, doc.clock.as_deref());
    if let Some(saved) = checkpoint.get("clock").and_then(Value::as_str) {
        clock.observe(saved);
    }
    let mut batches: BTreeMap<String, Vec<LogFile>> = BTreeMap::new();
    let mut added: HashMap<String, HashSet<String>> = HashMap::new();
    let mut assembly = apply_batches::Assembly::default();
    let mut folded = each_part(fs, dir, keys, |part| {
        let id = part.get("id").and_then(Value::as_i64).unwrap_or(0);
        if id <= covers {
            return;
        }
        if let Some(journal) = part.get("journal").and_then(Value::as_object) {
            for (scope, files) in journal {
                let list = batches.entry(scope.clone()).or_default();
                let ids = added.entry(scope.clone()).or_default();
                for file in files.as_array().into_iter().flatten() {
                    let Ok(file) = serde_json::from_value::<LogFile>(file.clone()) else {
                        continue;
                    };
                    if ids.insert(format!("{}:{}", file.device, file.seq)) {
                        list.push(file);
                    }
                }
            }
        }
        if (part.get("changes").is_none() && part.get("applying").is_none())
            || part.get("device").and_then(Value::as_str) != doc.device_id.as_deref()
        {
            return;
        }
        if let Some(c) = part.get("clock").and_then(Value::as_str) {
            clock.observe(c);
        }
        if let Some(changes) = part.get("changes").and_then(Value::as_object) {
            replay_changes(&mut scopes, changes, &live);
        }
        if let Some(applying) = part.get("applying") {
            apply_batches::replay_applying(&mut scopes, applying, &live, &mut assembly);
        }
    })?;
    let batches: BTreeMap<String, Vec<LogFile>> = batches
        .into_iter()
        .filter_map(|(scope, files)| {
            let mine: Vec<LogFile> = files
                .into_iter()
                .filter(|f| Some(&f.device) == doc.device_id.as_ref())
                .collect();
            (!mine.is_empty()).then_some((scope, mine))
        })
        .collect();
    let seqs: BTreeMap<String, u64> = doc
        .extra
        .get(SEQS)
        .and_then(Value::as_object)
        .map(|m| {
            m.iter()
                .filter_map(|(k, v)| v.as_u64().map(|n| (k.clone(), n)))
                .collect()
        })
        .unwrap_or_default();
    let names: std::collections::BTreeSet<String> =
        seqs.keys().chain(batches.keys()).cloned().collect();
    for scope in names {
        let state = scopes.entry(scope.clone()).or_default();
        let files = batches.get(&scope).cloned().unwrap_or_default();
        restore_journal(
            state,
            &files,
            &mut clock,
            seqs.get(&scope).copied().unwrap_or(0),
        );
    }
    for scoped in scopes.values() {
        for record in scoped.records.values() {
            clock.observe(&record.h);
        }
    }
    if doc.device_id.is_some() {
        doc.clock = Some(clock.last());
    }
    if verdict == Checkpoint::Accepted {
        folded.insert(LEGACY_STATE.to_owned());
    }
    Ok((scopes, verdict, folded))
}

fn replay_changes(scopes: &mut Scopes, changes: &Map<String, Value>, live: &HashSet<String>) {
    for (scope, change) in changes {
        if !live.contains(scope) {
            continue;
        }
        let replaced = change.get("replace") == Some(&Value::Bool(true));
        let before = scopes.shift_remove(scope).unwrap_or_default();
        let (mut records, mut base) = if replaced {
            (IndexMap::new(), IndexMap::new())
        } else {
            (before.records.clone(), before.base.clone())
        };
        for (key, record) in change
            .get("records")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
        {
            match serde_json::from_value(record.clone()) {
                Ok(parsed) if !record.is_null() => {
                    records.insert(key.clone(), parsed);
                }
                _ => {
                    records.shift_remove(key);
                }
            }
        }
        for (key, json) in change
            .get("base")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
        {
            match json.as_str() {
                Some(text) => {
                    base.insert(key.clone(), text.to_owned());
                }
                None => {
                    base.shift_remove(key);
                }
            }
        }
        let mut rest = change
            .get("rest")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let applying = apply_batches::batches_from_rest(&rest, before.applying.as_ref());
        rest.shift_remove("applying");
        rest.shift_remove("applyingIds");
        rest.shift_remove("applyingTrimmed");
        rest.insert("records".into(), json!({}));
        rest.insert("base".into(), json!({}));
        let mut scoped = ScopeState::from_value(&Value::Object(rest)).unwrap_or_default();
        scoped.records = records;
        scoped.base = base;
        scoped.applying = applying;
        scopes.insert(scope.clone(), scoped);
    }
}

fn disabled_generation(doc: SyncDoc, effects: Vec<Effect>, input: Option<&InputSet>) -> Generation {
    let mut doc = doc;
    doc.enabled = false;
    mark_input(&mut doc, input);
    doc.extra.shift_remove(SEQS);
    doc.extra.shift_remove(REBASE_SCOPES);
    Generation {
        setup: None,
        device: None,
        doc,
        scopes: Scopes::new(),
        sgens: BTreeMap::new(),
        clock: None,
        effects,
        carry_effects: false,
        keys: None,
    }
}

pub fn enabled_generation(
    mut doc: SyncDoc,
    mut scopes: Scopes,
    keys: Arc<SyncKeys>,
    input: Option<&InputSet>,
) -> Generation {
    let device = doc.device_id.clone().unwrap_or_default();
    doc.extra.shift_remove(SEQS);
    mark_input(&mut doc, input);
    let live = live_scopes(&doc);
    scopes.retain(|name, _| live.contains(name));
    if !scopes.contains_key(APP_SCOPE) {
        scopes.insert(APP_SCOPE.to_owned(), ScopeState::default());
    }
    for link in doc.profiles.values() {
        let name = profile_scope(&link.sync_id);
        if !scopes.contains_key(&name) {
            let fresh = crate::sync_engine::links::fresh_scope_after(None, &device);
            scopes.insert(name, fresh);
        }
    }
    let recovery = format!("rb-{}", uuid::Uuid::new_v4().simple());
    let mut sgens = BTreeMap::new();
    let names: Vec<String> = scopes.keys().cloned().collect();
    for name in &names {
        let link = doc
            .profiles
            .values_mut()
            .find(|link| profile_scope(&link.sync_id) == *name);
        let sgen = match link {
            Some(link) => {
                let named = link
                    .extra
                    .get(SCOPE_GEN)
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let sgen = named.clone().unwrap_or_else(new_sgen);
                link.extra
                    .insert(SCOPE_GEN.to_owned(), Value::String(sgen.clone()));
                let scope = scopes.get_mut(name);
                let stale = scope.as_ref().is_some_and(|scope| {
                    named.is_some()
                        && scope.other.get(SCOPE_GEN).and_then(Value::as_str) != named.as_deref()
                });
                if stale {
                    let before = scopes.shift_remove(name);
                    let fresh = crate::sync_engine::links::fresh_scope_after(before, &device);
                    scopes.insert(name.clone(), fresh);
                }
                if let Some(scope) = scopes.get_mut(name) {
                    scope
                        .other
                        .insert(SCOPE_GEN.to_owned(), Value::String(sgen.clone()));
                }
                sgen
            }
            None => new_sgen(),
        };
        sgens.insert(name.clone(), sgen);
    }
    for scope in scopes.values_mut() {
        start_rebase(scope, Some(recovery.clone()));
    }
    if scopes.is_empty() {
        doc.extra.shift_remove(REBASE_SCOPES);
    } else {
        let owed: Map<String, Value> = scopes
            .keys()
            .map(|name| (name.clone(), Value::String(recovery.clone())))
            .collect();
        doc.extra
            .insert(REBASE_SCOPES.to_owned(), Value::Object(owed));
    }
    Generation {
        setup: Some(new_setup()),
        device: Some(device),
        clock: doc.clock.clone(),
        doc,
        scopes,
        sgens,
        effects: Vec::new(),
        carry_effects: false,
        keys: Some(keys),
    }
}

fn mark_input(doc: &mut SyncDoc, input: Option<&InputSet>) {
    match input {
        Some(set) => {
            doc.extra.insert(LEGACY_INPUT.to_owned(), input_value(set));
        }
        None => {
            doc.extra.shift_remove(LEGACY_INPUT);
        }
    }
}

fn is_kept_copy(name: &str) -> bool {
    name.starts_with(KEPT_COPY) && name.ends_with(".json")
}

fn unread_identity(path: &Path) -> Option<String> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    let changed = meta
        .modified()
        .ok()
        .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |since| since.as_nanos());
    Some(format!("unread:{}:{changed}", meta.len()))
}

fn legacy_input(fs: &dyn Durable, data_dir: &Path, doc: &[u8]) -> io::Result<InputSet> {
    let mut set = InputSet::new();
    set.insert(LEGACY_DOC.to_owned(), super::codec::hash_hex(doc));
    let unread = oversized_legacy(fs, data_dir).is_some();
    for name in fs.list(data_dir)? {
        if name != LEGACY_STATE && name != LEGACY_JOURNAL && !is_legacy_part(&name) {
            continue;
        }
        let path = data_dir.join(&name);
        let identity = if unread {
            unread_identity(&path)
        } else {
            fs.read_regular(&path)?
                .map(|bytes| super::codec::hash_hex(&bytes))
        };
        if let Some(identity) = identity {
            set.insert(name, identity);
        }
    }
    Ok(set)
}

fn input_value(set: &InputSet) -> Value {
    Value::Object(
        set.iter()
            .map(|(name, hash)| (name.clone(), Value::String(hash.clone())))
            .collect(),
    )
}

fn input_of(value: Option<&Value>) -> Option<InputSet> {
    value?.as_object().map(|set| {
        set.iter()
            .filter_map(|(name, hash)| Some((name.clone(), hash.as_str()?.to_owned())))
            .collect()
    })
}

#[derive(Default)]
struct Marks {
    inputs: Vec<InputSet>,
    stopped: Vec<String>,
}

fn add_marks(found: &mut Marks, fields: &Map<String, Value>) {
    found.inputs.extend(input_of(fields.get(LEGACY_INPUT)));
    if let Some(device) = fields.get(LEGACY_STOPPED).and_then(Value::as_str) {
        found.stopped.push(device.to_owned());
    }
}

fn consumed(
    fs: &dyn Durable,
    data_dir: &Path,
    legacy: &LegacyDoc,
    bytes: &[u8],
    head: Option<&SyncDoc>,
) -> io::Result<bool> {
    let mut marks = Marks::default();
    if let Some(head) = head {
        add_marks(&mut marks, &head.extra);
    }
    if legacy_consumed(fs, data_dir, legacy, bytes, &marks)? {
        return Ok(true);
    }
    match committed_marker(fs, data_dir)? {
        Some(marks) => legacy_consumed(fs, data_dir, legacy, bytes, &marks),
        None => Ok(false),
    }
}

fn committed_marker(fs: &dyn Durable, data_dir: &Path) -> io::Result<Option<Marks>> {
    let root = store_root(data_dir);
    let Some(marker) = fs.read(&root.join(MARKER))? else {
        return Ok(None);
    };
    let marker: Map<String, Value> = serde_json::from_slice(&marker).map_err(io::Error::other)?;
    if marker.get("v").and_then(Value::as_u64) != Some(1) {
        return Err(io::Error::other("LEGACY marker has an unsupported version"));
    }
    let generation = marker
        .get("generation")
        .and_then(Value::as_u64)
        .ok_or_else(|| io::Error::other("LEGACY marker has no generation"))?;
    if marker
        .get(LEGACY_STOPPED)
        .is_some_and(|device| device.as_str().is_none_or(str::is_empty))
        || marker.get(LEGACY_INPUT).is_some_and(|input| {
            input.as_object().is_none_or(|input| {
                input
                    .values()
                    .any(|hash| hash.as_str().is_none_or(str::is_empty))
            })
        })
    {
        return Err(io::Error::other(
            "LEGACY marker has invalid input or device",
        ));
    }
    if current_generation(fs, data_dir)?.is_some_and(|current| current >= generation) {
        let mut marks = Marks::default();
        add_marks(&mut marks, &marker);
        Ok(Some(marks))
    } else {
        Ok(None)
    }
}

fn current_generation(fs: &dyn Durable, data_dir: &Path) -> io::Result<Option<u64>> {
    super::writer::current_bytes(fs, &store_root(data_dir))?
        .as_deref()
        .map(|bytes| {
            super::codec::decode_current(bytes)
                .ok_or_else(|| io::Error::other("CURRENT has an invalid generation"))
        })
        .transpose()
}

fn verified_torn_stub(
    fs: &dyn Durable,
    data_dir: &Path,
    bytes: &[u8],
    head: &SyncDoc,
) -> io::Result<bool> {
    let stub = stub_bytes();
    let prefix = format!("{{\"v\":{},\"move", DOCUMENT_VERSION + 1);
    if !bytes.starts_with(prefix.as_bytes()) || !stub.starts_with(bytes) {
        return Ok(false);
    }
    let Some(current) = current_generation(fs, data_dir)? else {
        return Ok(false);
    };
    let mut head_marks = Marks::default();
    add_marks(&mut head_marks, &head.extra);
    let head_proof = archived_input_matches(fs, data_dir, current, &head_marks.inputs);
    if matches!(head_proof, Ok(true)) {
        return Ok(true);
    }
    let marker_proof = committed_marker(fs, data_dir).and_then(|marks| match marks {
        Some(marks) => archived_input_matches(fs, data_dir, current, &marks.inputs),
        None => Ok(false),
    });
    match marker_proof {
        Ok(true) => Ok(true),
        result => head_proof.and(result),
    }
}

fn archived_input_matches(
    fs: &dyn Durable,
    data_dir: &Path,
    current: u64,
    inputs: &[InputSet],
) -> io::Result<bool> {
    if inputs.is_empty() {
        return Ok(false);
    }
    let root = store_root(data_dir);
    let (names, mut failure) = match fs.list(&root) {
        Ok(names) => (names, None),
        Err(problem) => (Vec::new(), Some(problem)),
    };
    let mut archives: Vec<PathBuf> = names
        .into_iter()
        .filter(|name| legacy_copy_generation(name).is_some_and(|generation| generation <= current))
        .map(|name| root.join(name))
        .collect();
    archives.sort();
    let mut copies = Vec::new();
    let mut archived_fallbacks = Vec::new();
    for input in inputs {
        let Some(hash) = input
            .get(LEGACY_DOC)
            .and_then(|hash| hash.get(..12))
            .filter(|hash| hash.bytes().all(|b| b.is_ascii_hexdigit()))
        else {
            continue;
        };
        let name = format!("{KEPT_COPY}{hash}.json");
        copies.push(data_dir.join(&name));
        let hash_named = format!("{LEGACY_DOC}.{hash}");
        for dir in &archives {
            archived_fallbacks.push(dir.join(&hash_named));
            archived_fallbacks.push(dir.join(&name));
        }
    }
    copies.extend(archives.iter().map(|dir| dir.join(LEGACY_DOC)));
    copies.extend(archived_fallbacks);
    for path in copies {
        let archived = match fs.read_regular(&path) {
            Ok(Some(archived)) => archived,
            Ok(None) => continue,
            Err(problem) => {
                failure.get_or_insert(problem);
                continue;
            }
        };
        if matches!(parse_legacy_doc(&archived), LegacyDoc::Doc(_))
            && matches_recorded_inputs(fs, data_dir, &archived, inputs)?
        {
            return Ok(true);
        }
    }
    failure.map_or(Ok(false), Err)
}

fn write_marker(
    fs: &dyn Durable,
    data_dir: &Path,
    generation: u64,
    input: Option<&InputSet>,
    stopped: Option<&str>,
) -> io::Result<()> {
    let mut marker = Map::new();
    marker.insert("v".into(), json!(1));
    marker.insert("generation".into(), json!(generation));
    if let Some(input) = input {
        marker.insert(LEGACY_INPUT.into(), input_value(input));
    }
    if let Some(device) = stopped {
        marker.insert(LEGACY_STOPPED.into(), json!(device));
    }
    let bytes = serde_json::to_vec(&Value::Object(marker)).map_err(io::Error::other)?;
    write_atomic(fs, &store_root(data_dir), MARKER, &bytes)
}

fn legacy_consumed(
    fs: &dyn Durable,
    data_dir: &Path,
    legacy: &LegacyDoc,
    doc: &[u8],
    marks: &Marks,
) -> io::Result<bool> {
    if let LegacyDoc::Doc(legacy) = legacy
        && let Some(device) = &legacy.device_id
        && marks.stopped.contains(device)
    {
        return Ok(true);
    }
    matches_recorded_inputs(fs, data_dir, doc, &marks.inputs)
}

fn matches_recorded_inputs(
    fs: &dyn Durable,
    data_dir: &Path,
    doc: &[u8],
    inputs: &[InputSet],
) -> io::Result<bool> {
    if inputs.is_empty() {
        return Ok(false);
    }
    let present = legacy_input(fs, data_dir, doc)?;
    Ok(inputs.iter().any(|recorded| {
        present
            .iter()
            .all(|(name, hash)| recorded.get(name) == Some(hash))
    }))
}

pub fn plan(
    fs: &dyn Durable,
    data_dir: &Path,
    head: Option<&SyncDoc>,
    key_for: KeyFor<'_>,
) -> Result<Plan, String> {
    let bytes = fs
        .read(&data_dir.join(LEGACY_DOC))
        .map_err(|e| format!("sync.json couldn't be read: {e}"))?;
    let initialized = head.is_some();
    let legacy = bytes
        .as_deref()
        .map_or(LegacyDoc::Missing, parse_legacy_doc);
    if let Some(raw) = bytes.as_deref()
        && matches!(legacy, LegacyDoc::Doc(_))
        && consumed(fs, data_dir, &legacy, raw, head)
            .map_err(|e| format!("the legacy sync files couldn't be checked: {e}"))?
    {
        return Ok(Plan::Current);
    }
    let input = match bytes.as_deref() {
        Some(doc) => Some(
            legacy_input(fs, data_dir, doc)
                .map_err(|e| format!("the legacy sync files couldn't be read: {e}"))?,
        ),
        None => None,
    };
    let doc = match legacy {
        LegacyDoc::Unsupported => {
            return Err("sync.json is from a newer version of Ardia".into());
        }
        LegacyDoc::Unreadable => {
            if let (Some(head), Some(bytes)) = (head, bytes.as_deref())
                && verified_torn_stub(fs, data_dir, bytes, head)
                    .map_err(|e| format!("the migration stub couldn't be checked: {e}"))?
            {
                return Ok(Plan::RepairStub);
            }
            return Err("sync.json couldn't be decoded".into());
        }
        LegacyDoc::Stub | LegacyDoc::Missing if initialized => {
            return Ok(Plan::Current);
        }
        LegacyDoc::Stub | LegacyDoc::Missing => SyncDoc::default(),
        LegacyDoc::Doc(doc) => *doc,
    };
    if let Some(raw) = bytes
        .as_deref()
        .and_then(|bytes| serde_json::from_slice::<Value>(bytes).ok())
        && matches!(
            parse_legacy_doc(bytes.as_deref().unwrap_or_default()),
            LegacyDoc::Doc(_)
        )
        && !legacy_preserved(&raw, &doc.to_value())
    {
        return Ok(Plan::Locked);
    }
    let device = doc.device_id.clone().filter(|_| doc.enabled);
    let Some(device) = device else {
        return Ok(Plan::Migrate(Box::new(Migration {
            generation: disabled_generation(doc, Vec::new(), input.as_ref()),
            checkpoint: Checkpoint::Absent,
            folded: HashSet::new(),
        })));
    };
    let Some(keys) = key_for(&device) else {
        return Ok(Plan::Locked);
    };
    let mut doc = doc;
    let (scopes, checkpoint, folded) = fold_legacy(fs, data_dir, &mut doc, &keys)?;
    Ok(Plan::Migrate(Box::new(Migration {
        generation: enabled_generation(doc, scopes, keys, input.as_ref()),
        checkpoint,
        folded,
    })))
}

fn is_stub(bytes: &[u8]) -> bool {
    parse_legacy_doc(bytes) == LegacyDoc::Stub
}

fn keep_aside(fs: &dyn Durable, aside: &Path, name: &str, bytes: &[u8]) -> io::Result<String> {
    let name = match fs.read(&aside.join(name))? {
        None => name.to_owned(),
        Some(earlier) if earlier == bytes => return Ok(name.to_owned()),
        Some(_) => format!("{name}.{}", &super::codec::hash_hex(bytes)[..12]),
    };
    if fs.read(&aside.join(&name))?.as_deref() == Some(bytes) {
        return Ok(name);
    }
    let temp = aside.join(super::durable::tmp_name(&name));
    fs.write_tmp(&temp, bytes)?;
    fs.fsync(&temp)?;
    fs.rename(&temp, &aside.join(&name))?;
    Ok(name)
}

fn parse_folded(bytes: &[u8]) -> Option<HashSet<String>> {
    serde_json::from_slice::<Vec<String>>(bytes)
        .ok()
        .map(|names| names.into_iter().collect())
}

fn folded_in(fs: &dyn Durable, copy: &Path) -> Option<HashSet<String>> {
    fs.read_regular(&copy.join(FOLDED))
        .ok()
        .flatten()
        .filter(|bytes| bytes.len() as u64 <= MAX_FOLDED)
        .and_then(|bytes| parse_folded(&bytes))
}

fn unread_in_copy(
    names: &[String],
    folded: Option<&HashSet<String>>,
    holds_data: &dyn Fn(&str) -> bool,
) -> Vec<String> {
    let mut unread: Vec<String> = names
        .iter()
        .filter(|name| {
            sealed_name(name)
                && !folded.is_some_and(|folded| folded.contains(name.as_str()))
                && holds_data(name)
        })
        .cloned()
        .collect();
    unread.sort();
    unread
}

fn unread_copy(fs: &dyn Durable, copy: &Path) -> io::Result<Vec<String>> {
    let names = fs.list(copy)?;
    Ok(unread_in_copy(
        &names,
        folded_in(fs, copy).as_ref(),
        &|name| may_hold_data(fs, &copy.join(name)),
    ))
}

fn stub_in_place(fs: &dyn Durable, data_dir: &Path, doc: &[u8]) -> io::Result<()> {
    if fs
        .read(&data_dir.join(LEGACY_DOC))?
        .as_deref()
        .is_some_and(is_stub)
    {
        return Ok(());
    }
    let copy = format!("{KEPT_COPY}{}.json", &super::codec::hash_hex(doc)[..12]);
    write_atomic(fs, data_dir, &copy, doc)?;
    write_atomic(fs, data_dir, LEGACY_DOC, &stub_bytes())
}

#[derive(Debug, PartialEq, Eq)]
enum Retired {
    Done,
    OverBudget(String),
}

fn part_number(name: &str) -> Option<usize> {
    let n = name
        .strip_prefix("sync-journal-")?
        .strip_suffix(".nns")?
        .parse()
        .ok()?;
    (legacy_part(n) == name).then_some(n)
}

fn sealed_name(name: &str) -> bool {
    let base = name
        .rsplit_once('.')
        .filter(|(_, tail)| tail.len() == 12 && tail.bytes().all(|b| b.is_ascii_hexdigit()))
        .map_or(name, |(base, _)| base);
    base == LEGACY_STATE || base == LEGACY_JOURNAL || is_legacy_part(base)
}

fn read_as_a_part(fs: &dyn Durable, path: &Path) -> bool {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => meta.is_file() && meta.len() > 0,
        Err(_) => fs
            .read_regular(path)
            .ok()
            .flatten()
            .is_some_and(|bytes| !bytes.is_empty()),
    }
}

fn may_hold_data(fs: &dyn Durable, path: &Path) -> bool {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => !meta.is_file() || meta.len() > 0,
        Err(_) => fs
            .read(path)
            .map_or(true, |bytes| bytes.is_some_and(|bytes| !bytes.is_empty())),
    }
}

fn unread_among(
    names: &[String],
    read_as_part: &dyn Fn(&str) -> bool,
    holds_data: &dyn Fn(&str) -> bool,
) -> Vec<String> {
    let present: HashSet<&str> = names.iter().map(String::as_str).collect();
    let mut run = 0;
    while present.contains(legacy_part(run + 1).as_str()) && read_as_part(&legacy_part(run + 1)) {
        run += 1;
    }
    let mut unread: Vec<String> = names
        .iter()
        .filter(|name| {
            let read = *name == LEGACY_STATE
                || *name == LEGACY_JOURNAL
                || part_number(name).is_some_and(|n| (1..=run).contains(&n));
            sealed_name(name) && !read && holds_data(name)
        })
        .cloned()
        .collect();
    unread.sort();
    unread
}

fn unread_parts(fs: &dyn Durable, dir: &Path) -> io::Result<Vec<String>> {
    let names = fs.list(dir)?;
    Ok(unread_among(
        &names,
        &|name| read_as_a_part(fs, &dir.join(name)),
        &|name| may_hold_data(fs, &dir.join(name)),
    ))
}

#[cfg(unix)]
mod kept_at {
    use std::ffi::CString;
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
    use std::path::Path;

    fn c_name(name: &str) -> io::Result<CString> {
        CString::new(name)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a name holds a NUL byte"))
    }

    fn adopt(fd: libc::c_int) -> io::Result<OwnedFd> {
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }

    const DIR_FLAGS: libc::c_int =
        libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;

    pub fn open_dir(path: &Path) -> io::Result<OwnedFd> {
        let path = c_name(&path.to_string_lossy())?;
        adopt(unsafe { libc::open(path.as_ptr(), DIR_FLAGS) })
    }

    pub fn open_child(dir: RawFd, name: &str) -> io::Result<OwnedFd> {
        let name = c_name(name)?;
        adopt(unsafe { libc::openat(dir, name.as_ptr(), DIR_FLAGS) })
    }

    pub fn names(dir: RawFd) -> io::Result<Vec<String>> {
        let copy = unsafe { libc::dup(dir) };
        if copy < 0 {
            return Err(io::Error::last_os_error());
        }
        let listing = unsafe { libc::fdopendir(copy) };
        if listing.is_null() {
            unsafe { libc::close(copy) };
            return Err(io::Error::last_os_error());
        }
        unsafe { libc::rewinddir(listing) };
        let mut names = Vec::new();
        loop {
            let entry = unsafe { libc::readdir(listing) };
            if entry.is_null() {
                break;
            }
            let name = unsafe { std::ffi::CStr::from_ptr((*entry).d_name.as_ptr()) };
            if let Ok(name) = name.to_str()
                && name != "."
                && name != ".."
            {
                names.push(name.to_owned());
            }
        }
        unsafe { libc::closedir(listing) };
        Ok(names)
    }

    pub fn stat(dir: RawFd, name: &str) -> Option<libc::stat> {
        let name = c_name(name).ok()?;
        let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
        let found = unsafe {
            libc::fstatat(
                dir,
                name.as_ptr(),
                stat.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        (found == 0).then(|| unsafe { stat.assume_init() })
    }

    pub fn is_file(stat: &libc::stat) -> bool {
        stat.st_mode & libc::S_IFMT == libc::S_IFREG
    }

    pub fn unlink(dir: RawFd, name: &str) -> io::Result<()> {
        let name = c_name(name)?;
        if unsafe { libc::unlinkat(dir, name.as_ptr(), 0) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn read_small(dir: RawFd, name: &str, cap: u64) -> Option<Vec<u8>> {
        use std::io::Read;
        let name = c_name(name).ok()?;
        let fd = unsafe {
            libc::openat(
                dir,
                name.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
            )
        };
        let file = std::fs::File::from(adopt(fd).ok()?);
        let meta = file.metadata().ok()?;
        if !meta.is_file() || meta.len() > cap {
            return None;
        }
        let mut bytes = Vec::new();
        (&file).take(cap + 1).read_to_end(&mut bytes).ok()?;
        (bytes.len() as u64 <= cap).then_some(bytes)
    }

    pub fn sync(dir: &OwnedFd) -> io::Result<()> {
        if unsafe { libc::fsync(dir.as_raw_fd()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

#[cfg(unix)]
fn discard_unread_kept(_: &dyn Durable, data_dir: &Path) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    let root = match kept_at::open_dir(&store_root(data_dir)) {
        Ok(root) => root,
        Err(problem) if problem.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(problem) => return Err(problem),
    };
    for name in kept_at::names(root.as_raw_fd())? {
        if !is_legacy_copy(&name) {
            continue;
        }
        let copy = match kept_at::open_child(root.as_raw_fd(), &name) {
            Ok(copy) => copy,
            Err(problem)
                if matches!(
                    problem.raw_os_error(),
                    Some(libc::ELOOP) | Some(libc::ENOTDIR)
                ) =>
            {
                continue;
            }
            Err(problem) => return Err(problem),
        };
        let at = copy.as_raw_fd();
        let names = kept_at::names(at)?;
        let folded =
            kept_at::read_small(at, FOLDED, MAX_FOLDED).and_then(|bytes| parse_folded(&bytes));
        let unread = unread_in_copy(&names, folded.as_ref(), &|part| {
            kept_at::stat(at, part).is_none_or(|stat| !kept_at::is_file(&stat) || stat.st_size > 0)
        });
        for part in &unread {
            kept_at::unlink(at, part)?;
        }
        if !unread.is_empty() {
            kept_at::sync(&copy)?;
        }
    }
    Ok(())
}

#[cfg(not(unix))]
fn discard_unread_kept(fs: &dyn Durable, data_dir: &Path) -> io::Result<()> {
    let mut copies = std::collections::BTreeSet::new();
    for path in unread_kept_parts(fs, data_dir)? {
        let linked = path
            .parent()
            .and_then(|copy| std::fs::symlink_metadata(copy).ok())
            .is_none_or(|meta| !meta.file_type().is_dir());
        if linked {
            continue;
        }
        fs.remove(&path)?;
        copies.extend(path.parent().map(Path::to_path_buf));
    }
    for copy in &copies {
        fs.fsync_dir(copy)?;
    }
    Ok(())
}

fn is_legacy_copy(name: &str) -> bool {
    legacy_copy_generation(name).is_some()
}

fn legacy_copy_generation(name: &str) -> Option<u64> {
    name.strip_prefix("legacy-g").and_then(|n| n.parse().ok())
}

pub fn holds_unread_parts(fs: &dyn Durable, dir: &Path) -> bool {
    unread_copy(fs, dir).map_or(true, |unread| !unread.is_empty())
}

fn unread_kept_parts(fs: &dyn Durable, data_dir: &Path) -> io::Result<Vec<PathBuf>> {
    let root = store_root(data_dir);
    let mut found = Vec::new();
    for name in fs.list(&root)? {
        if is_legacy_copy(&name) {
            let copy = root.join(&name);
            found.extend(
                unread_copy(fs, &copy)?
                    .into_iter()
                    .map(|part| copy.join(part)),
            );
        }
    }
    Ok(found)
}

fn sealed_in_place(fs: &dyn Durable, data_dir: &Path) -> bool {
    fs.list(data_dir).map_or(true, |names| {
        names
            .iter()
            .any(|name| sealed_name(name) && may_hold_data(fs, &data_dir.join(name)))
    })
}

pub fn sealed_legacy_left(fs: &dyn Durable, data_dir: &Path) -> bool {
    sealed_in_place(fs, data_dir)
        || unread_kept_parts(fs, data_dir).map_or(true, |unread| !unread.is_empty())
}

fn retire_legacy(
    fs: &dyn Durable,
    data_dir: &Path,
    generation: u64,
    folded: &HashSet<String>,
) -> io::Result<Retired> {
    if let Some(over) = oversized_legacy(fs, data_dir) {
        return Ok(Retired::OverBudget(over));
    }
    let aside = legacy_aside(data_dir, generation);
    let doc = fs.read(&data_dir.join(LEGACY_DOC))?;
    let stubbed = doc.as_deref().is_some_and(is_stub);
    let replace_doc = doc
        .as_deref()
        .is_some_and(|bytes| !bytes.iter().all(u8::is_ascii_whitespace));
    let present: HashSet<String> = fs.list(data_dir)?.into_iter().collect();
    let mut root = None;
    let mut archived = Vec::new();
    let mut keep = |name: &str, bytes: &[u8]| -> io::Result<()> {
        if root.is_none() {
            fs.create_dir(&aside)?;
            root = Some(flush_dir_barrier(fs, &store_root(data_dir))?);
        }
        let stored = keep_aside(fs, &aside, name, bytes)?;
        if sealed_name(&stored) && folded.contains(name) {
            archived.push(stored);
        }
        Ok(())
    };
    if let Some(bytes) = doc.filter(|_| !stubbed && replace_doc) {
        keep(LEGACY_DOC, &bytes)?;
    }
    let mut leftovers = Vec::new();
    for name in [LEGACY_STATE, LEGACY_JOURNAL] {
        if present.contains(name) {
            if let Some(bytes) = fs.read_regular(&data_dir.join(name))? {
                keep(name, &bytes)?;
            }
            leftovers.push(name.to_owned());
        }
    }
    let mut n = 1;
    while present.contains(&legacy_part(n)) {
        let name = legacy_part(n);
        let Some(bytes) = fs.read_regular(&data_dir.join(&name))? else {
            break;
        };
        keep(&name, &bytes)?;
        leftovers.push(name);
        if bytes.is_empty() {
            break;
        }
        n += 1;
    }
    let mut copies: Vec<&String> = present.iter().filter(|name| is_kept_copy(name)).collect();
    copies.sort();
    for name in copies {
        if let Some(bytes) = fs.read_regular(&data_dir.join(name))? {
            keep(name, &bytes)?;
        }
        leftovers.push(name.clone());
    }
    let mut kept = Barrier::Strong;
    if let Some(root) = root {
        let mut manifest = folded_in(fs, &aside).unwrap_or_default();
        manifest.extend(archived);
        let mut manifest: Vec<String> = manifest.into_iter().collect();
        manifest.sort();
        let bytes = serde_json::to_vec(&manifest).map_err(io::Error::other)?;
        let temp = aside.join(super::durable::tmp_name(FOLDED));
        fs.write_tmp(&temp, &bytes)?;
        fs.fsync(&temp)?;
        fs.rename(&temp, &aside.join(FOLDED))?;
        let copies = flush_dir_barrier(fs, &aside)?;
        if root == Barrier::Weak || copies == Barrier::Weak {
            kept = Barrier::Weak;
        }
    }
    let stub = if stubbed || !replace_doc {
        if leftovers.is_empty() {
            return Ok(Retired::Done);
        }
        flush_dir_barrier(fs, data_dir)?
    } else {
        let temp = data_dir.join(super::durable::tmp_name(LEGACY_DOC));
        fs.write_tmp(&temp, &stub_bytes())?;
        fs.fsync(&temp)?;
        fs.rename(&temp, &data_dir.join(LEGACY_DOC))?;
        flush_dir_barrier(fs, data_dir)?
    };
    if leftovers.is_empty() || stub == Barrier::Weak || kept == Barrier::Weak {
        return Ok(Retired::Done);
    }
    for name in leftovers.iter().rev() {
        fs.remove(&data_dir.join(name))?;
    }
    fs.fsync_dir(data_dir).map(|()| Retired::Done)
}

fn superseded_key(store: &SyncStore, next: &Generation) -> Option<Effect> {
    let head = store.head();
    let stale = head.device.clone().filter(|_| head.setup.is_some())?;
    (next.device.as_deref() != Some(stale.as_str())).then_some(Effect::ForgetKey { device: stale })
}

fn size_on_disk(path: &Path) -> u64 {
    std::fs::symlink_metadata(path).map_or(0, |meta| meta.len())
}

fn journal_bytes(fs: &dyn Durable, data_dir: &Path) -> u64 {
    fs.list(data_dir)
        .unwrap_or_default()
        .iter()
        .filter(|name| *name == LEGACY_JOURNAL || is_legacy_part(name))
        .fold(0u64, |total, name| {
            total.saturating_add(size_on_disk(&data_dir.join(name)))
        })
}

fn oversized_legacy(fs: &dyn Durable, data_dir: &Path) -> Option<String> {
    for name in fs.list(data_dir).ok()? {
        let legacy = name == LEGACY_DOC
            || name == LEGACY_STATE
            || name == LEGACY_JOURNAL
            || is_legacy_part(&name);
        if !legacy {
            continue;
        }
        let size = size_on_disk(&data_dir.join(&name));
        if size > MAX_READ {
            return Some(format!(
                "{name} is {size} bytes, over the {MAX_READ} Ardia reads"
            ));
        }
    }
    let journal = journal_bytes(fs, data_dir);
    (journal > MAX_LEGACY_JOURNAL).then(|| over_journal(journal))
}

fn left_unmoved(consent: Option<&Consent>, over: &str) {
    counts::add_for(consent, MIGRATION_OVERSIZED, 1);
    log::warn!("[sync] the old sync files are left as they are because {over}");
}

fn failed(consent: Option<&Consent>, problem: OpenError) -> OpenError {
    counts::add_for(consent, MIGRATION_FAILURES, 1);
    problem
}

pub fn read_held_keys(fs: &dyn Durable, data_dir: &Path) -> io::Result<Vec<String>> {
    fs.read(&store_root(data_dir).join(KEYS_HELD))?
        .map(|bytes| serde_json::from_slice(&bytes).map_err(io::Error::other))
        .transpose()
        .map(Option::unwrap_or_default)
}

pub fn held_keys(fs: &dyn Durable, data_dir: &Path) -> Vec<String> {
    read_held_keys(fs, data_dir).unwrap_or_default()
}

pub fn hold_key(fs: &dyn Durable, data_dir: &Path, device: &str) -> io::Result<()> {
    let mut held = read_held_keys(fs, data_dir)?;
    if held.iter().any(|known| known == device) {
        return Ok(());
    }
    held.push(device.to_owned());
    let bytes = serde_json::to_vec(&held).map_err(io::Error::other)?;
    write_atomic(fs, &store_root(data_dir), KEYS_HELD, &bytes)
}

fn release_held_keys(
    store: &mut SyncStore,
    fs: &dyn Durable,
    data_dir: &Path,
) -> Result<Option<HeadId>, CommitError> {
    let held =
        read_held_keys(fs, data_dir).map_err(|problem| CommitError::Io(problem.to_string()))?;
    if held.is_empty() || !store.initialized() || sealed_legacy_left(fs, data_dir) {
        return Ok(None);
    }
    let head = store.head();
    let effects: Vec<Effect> = held
        .into_iter()
        .filter(|device| head.device.as_deref() != Some(device.as_str()))
        .map(|device| Effect::ForgetKey { device })
        .collect();
    let released = if effects.is_empty() {
        None
    } else {
        let base = head.id;
        let setup = head.setup.clone();
        Some(store.commit(
            base,
            Txn {
                setup,
                effects,
                ..Txn::default()
            },
        )?)
    };
    let root = store_root(data_dir);
    fs.remove(&root.join(KEYS_HELD))
        .and_then(|()| fs.fsync_dir(&root))
        .map_err(|problem| CommitError::Io(problem.to_string()))?;
    Ok(released)
}

fn release_or_log(store: &mut SyncStore, fs: &dyn Durable, data_dir: &Path) {
    if let Err(problem) = release_held_keys(store, fs, data_dir) {
        log::warn!(
            "[sync] the old sync files are gone, but their key wasn't let go yet: {problem}"
        );
    }
}

fn commit_generation(store: &mut SyncStore, mut next: Generation) -> Result<HeadId, CommitError> {
    if store.initialized() {
        next.effects.extend(superseded_key(store, &next));
        let base = store.head().id;
        store.regenerate(base, next)
    } else {
        store.install(next)
    }
}

fn commit_migration(store: &mut SyncStore, next: Generation) -> Result<(HeadId, bool), OpenError> {
    match commit_generation(store, next) {
        Ok(head) => Ok((head, true)),
        Err(CommitError::Unsynced(problem)) => {
            log::warn!(
                "[sync] the moved sync state is in place, but the disk hasn't confirmed it yet, so the old files stay until it does: {problem}"
            );
            Ok((store.head().id, false))
        }
        Err(problem) => Err(OpenError::Io(problem.to_string())),
    }
}

pub fn settle(
    store: &mut SyncStore,
    data_dir: &Path,
    fs: &dyn Durable,
    key_for: KeyFor<'_>,
) -> Result<Outcome, OpenError> {
    let consent = counts::consent_in_scope();
    let consent = consent.as_ref();
    let head = store.initialized().then(|| store.head().doc.clone());
    let planned = plan(fs, data_dir, head.as_deref(), key_for).map_err(|problem| {
        if let Some(over) = oversized_legacy(fs, data_dir) {
            counts::add_for(consent, MIGRATION_OVERSIZED, 1);
            log::warn!(
                "[sync] the old sync state isn't moved because {over}; sync stays paused and the old files are left as they are"
            );
        }
        failed(consent, OpenError::Damaged(problem))
    })?;
    let mut folded = HashSet::new();
    let mut confirmed = true;
    let outcome = match planned {
        Plan::Locked => return Ok(Outcome::Deferred),
        Plan::Current => Outcome::Current,
        Plan::RepairStub => {
            if !store.durable() {
                return Err(failed(
                    consent,
                    OpenError::Io("the migrated Sync head isn't durable yet".into()),
                ));
            }
            write_atomic(fs, data_dir, LEGACY_DOC, &stub_bytes())
                .map_err(|problem| failed(consent, OpenError::Io(problem.to_string())))?;
            Outcome::Current
        }
        Plan::Migrate(migration) => {
            let Migration {
                mut generation,
                checkpoint,
                folded: fold_ran,
            } = *migration;
            folded = fold_ran;
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            let mut dropped = 0u64;
            for state in generation.scopes.values_mut() {
                dropped +=
                    ardia_state::sync_engine::apply_batches::compact_earlier_applying(state, now);
            }
            let input = input_of(generation.doc.extra.get(LEGACY_INPUT));
            let (head, landed) =
                commit_migration(store, generation).map_err(|problem| failed(consent, problem))?;
            confirmed = landed;
            counts::add_for(consent, MIGRATIONS, 1);
            if dropped > 0 {
                counts::add_for(consent, "sync_apply_steps_dropped", dropped);
            }
            let left = unread_parts(fs, data_dir).unwrap_or_default();
            if !left.is_empty() {
                counts::add_for(consent, LEGACY_PARTS_LEFT, 1);
                log::warn!(
                    "[sync] {} old sync journal parts after a gap or an empty part weren't read, so they stay where they are",
                    left.len()
                );
            }
            if let Err(problem) = write_marker(fs, data_dir, head.generation, input.as_ref(), None)
            {
                log::warn!("[sync] the moved sync state's marker wasn't saved: {problem}");
            }
            Outcome::Migrated(checkpoint)
        }
    };
    if !confirmed || !store.durable() {
        return Ok(outcome);
    }
    let retired = retire_legacy(fs, data_dir, store.head().id.generation, &folded)
        .map_err(|problem| failed(consent, OpenError::Io(problem.to_string())))?;
    match retired {
        Retired::OverBudget(over) => left_unmoved(consent, &over),
        Retired::Done => release_or_log(store, fs, data_dir),
    }
    Ok(outcome)
}

pub fn open(
    data_dir: &Path,
    fs: Arc<dyn Durable>,
    key_for: KeyFor<'_>,
) -> Result<StoreHandle, OpenError> {
    open_with_outcome(data_dir, fs, key_for).map(|(handle, _)| handle)
}

pub fn open_with_outcome(
    data_dir: &Path,
    fs: Arc<dyn Durable>,
    key_for: KeyFor<'_>,
) -> Result<(StoreHandle, Outcome), OpenError> {
    let handle = shared(data_dir, fs.clone())?;
    let outcome = settle(&mut handle.lock(), data_dir, fs.as_ref(), key_for)?;
    Ok((handle, outcome))
}

pub fn complete(
    handle: &StoreHandle,
    data_dir: &Path,
    fs: &dyn Durable,
    keys: Arc<SyncKeys>,
) -> Result<Outcome, OpenError> {
    let key_for = move |_: &str| Some(keys.clone());
    settle(&mut handle.lock(), data_dir, fs, &key_for)
}

pub fn stop_unmigrated(
    handle: &StoreHandle,
    data_dir: &Path,
    fs: &dyn Durable,
    doc: SyncDoc,
    delete_chain: Option<String>,
) -> Result<HeadId, CommitError> {
    let consent = counts::consent_in_scope();
    let consent = consent.as_ref();
    let io_failed = |problem: String| {
        counts::add_for(consent, MIGRATION_FAILURES, 1);
        CommitError::Io(problem)
    };
    let mut store = handle.lock();
    let bytes = fs
        .read(&data_dir.join(LEGACY_DOC))
        .map_err(|problem| io_failed(problem.to_string()))?;
    let legacy = bytes
        .as_deref()
        .map_or(LegacyDoc::Missing, parse_legacy_doc);
    let LegacyDoc::Doc(legacy) = legacy else {
        return Err(CommitError::Invalid(
            "sync.json isn't waiting to move, so there's nothing to stop here".into(),
        ));
    };
    let raw = bytes
        .as_deref()
        .expect("a parsed legacy document has bytes");
    let head = store.initialized().then(|| store.head().doc.clone());
    if consumed(
        fs,
        data_dir,
        &LegacyDoc::Doc(legacy.clone()),
        raw,
        head.as_deref(),
    )
    .map_err(|problem| io_failed(problem.to_string()))?
    {
        return Err(CommitError::Stale);
    }
    let mut effects = Vec::new();
    let stopped = legacy.device_id.clone();
    if let Some(device) = &stopped {
        hold_key(fs, data_dir, device).map_err(|problem| io_failed(problem.to_string()))?;
        if let Some(folder) = delete_chain {
            effects.push(Effect::DeleteChain {
                folder,
                device: device.clone(),
            });
        }
    }
    let input = match bytes.as_deref() {
        Some(doc) => Some(
            legacy_input(fs, data_dir, doc).map_err(|problem| io_failed(problem.to_string()))?,
        ),
        None => None,
    };
    let mut off = disabled_generation(doc, effects, input.as_ref());
    if let Some(device) = &stopped {
        off.doc
            .extra
            .insert(LEGACY_STOPPED.to_owned(), Value::String(device.clone()));
    }
    let unconfirmed = match commit_generation(&mut store, off) {
        Ok(_) => None,
        Err(CommitError::Unsynced(problem)) => Some(problem),
        Err(problem) => {
            counts::add_for(consent, MIGRATION_FAILURES, 1);
            return Err(problem);
        }
    };
    let head = store.head().id;
    if let Some(problem) = unconfirmed {
        let _ = write_marker(
            fs,
            data_dir,
            head.generation,
            input.as_ref(),
            stopped.as_deref(),
        );
        log::warn!(
            "[sync] sync is off, but the disk hasn't confirmed it yet, so its old files stay as they are: {problem}"
        );
        return Err(CommitError::Unsynced(problem));
    }
    let marked = write_marker(
        fs,
        data_dir,
        head.generation,
        input.as_ref(),
        stopped.as_deref(),
    )
    .is_ok();
    let unmoved = match retire_legacy(fs, data_dir, head.generation, &HashSet::new()) {
        Ok(Retired::Done) => None,
        Ok(Retired::OverBudget(over)) => {
            left_unmoved(consent, &over);
            Some(over)
        }
        Err(problem) => {
            counts::add_for(consent, MIGRATION_FAILURES, 1);
            log::warn!(
                "[sync] sync was turned off, but its old files weren't moved yet: {problem}"
            );
            Some(problem.to_string())
        }
    };
    if let Some(problem) = unmoved {
        let stubbed = bytes
            .as_deref()
            .is_some_and(|doc| stub_in_place(fs, data_dir, doc).is_ok());
        if !marked && !stubbed {
            counts::add_for(consent, STOPS_UNRECORDED_BESIDE_OLD_FILES, 1);
            log::warn!(
                "[sync] sync is off, but that couldn't be recorded beside its old files, so an older Ardia may read them again: {problem}"
            );
        }
    }
    release_or_log(&mut store, fs, data_dir);
    if !held_keys(fs, data_dir).is_empty() {
        counts::add_for(consent, LEGACY_KEYS_HELD, 1);
        log::warn!(
            "[sync] sync was turned off, and its key is kept because its old files are still here"
        );
    }
    Ok(store.head().id)
}

pub fn discard_held_legacy(
    handle: &StoreHandle,
    data_dir: &Path,
    fs: &dyn Durable,
) -> Result<Option<HeadId>, OpenError> {
    let consent = counts::consent_in_scope();
    let consent = consent.as_ref();
    let mut store = handle.lock();
    let io_error = |problem: io::Error| failed(consent, OpenError::Io(problem.to_string()));
    if !store.initialized() || read_held_keys(fs, data_dir).map_err(io_error)?.is_empty() {
        return Ok(None);
    }
    if still_deferred(fs, data_dir).map_err(io_error)? {
        return Err(OpenError::Damaged(
            "the old sync files are still waiting to move, so they can't be discarded".into(),
        ));
    }
    let mut sealed: Vec<String> = fs
        .list(data_dir)
        .map_err(io_error)?
        .into_iter()
        .filter(|name| sealed_name(name))
        .collect();
    sealed.sort_by_key(|name| std::cmp::Reverse(part_number(name)));
    for name in &sealed {
        fs.remove(&data_dir.join(name)).map_err(io_error)?;
    }
    fs.fsync_dir(data_dir).map_err(io_error)?;
    discard_unread_kept(fs, data_dir).map_err(io_error)?;
    let released = match release_held_keys(&mut store, fs, data_dir) {
        Ok(released) => released,
        Err(CommitError::Unsynced(problem)) => {
            log::warn!(
                "[sync] the old sync files are gone; letting go of their key isn't confirmed on disk yet: {problem}"
            );
            Some(store.head().id)
        }
        Err(problem) => return Err(failed(consent, OpenError::Io(problem.to_string()))),
    };
    counts::add_for(consent, LEGACY_DISCARDS, 1);
    Ok(released)
}

pub fn current_doc(fs: &dyn Durable, data_dir: &Path) -> Result<Option<SyncDoc>, OpenError> {
    let legacy =
        read_legacy_doc(fs, data_dir).map_err(|problem| OpenError::Io(problem.to_string()))?;
    if legacy == LegacyDoc::Unsupported {
        return Err(OpenError::Damaged(
            "sync.json is from a newer version of Ardia".into(),
        ));
    }
    if still_deferred(fs, data_dir).map_err(|problem| OpenError::Io(problem.to_string()))?
        && let LegacyDoc::Doc(doc) = legacy
    {
        return Ok(Some(*doc));
    }
    super::read_head_doc(fs, data_dir)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::atomic::{AtomicI64, Ordering};

    use super::super::durable::RealFs;
    use super::super::harness::recording::{Image, Op as FsOp, Recorder, RecordingFs, Variant};
    use super::super::invariants;
    use super::super::model::Txn;
    use super::*;

    const ENTROPY: [u8; 32] = [9u8; 32];
    const FIXTURES: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/sync_engine/store/fixtures"
    );

    fn keys() -> Arc<SyncKeys> {
        Arc::new(SyncKeys::new(&ENTROPY))
    }

    fn key_for_dev(device: &str) -> Option<Arc<SyncKeys>> {
        (!device.is_empty()).then(keys)
    }

    fn quiet() -> Option<ardia_telemetry::counts::CountingNothing> {
        crate::telemetry::test_client::quiet_unless_counting()
    }

    fn fixture(shape: &str, dir: &Path) {
        let from = Path::new(FIXTURES).join(shape);
        for entry in std::fs::read_dir(&from).unwrap() {
            let entry = entry.unwrap();
            std::fs::copy(entry.path(), dir.join(entry.file_name())).unwrap();
        }
    }

    fn reopen(dir: &Path) -> SyncStore {
        let mut store = SyncStore::open(dir, Arc::new(RealFs)).unwrap();
        if store.head().setup.is_some() {
            store.unlock(keys()).unwrap();
        }
        store
    }

    fn migrate(dir: &Path) -> Outcome {
        let mut store = SyncStore::open(dir, Arc::new(RealFs)).unwrap();
        settle(&mut store, dir, &RealFs, &key_for_dev).unwrap()
    }

    fn legacy_names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = RealFs
            .list(dir)
            .unwrap()
            .into_iter()
            .filter(|n| n == LEGACY_STATE || n == LEGACY_JOURNAL || is_legacy_part(n))
            .collect();
        names.sort();
        names
    }

    fn owes_rebase_everywhere(store: &SyncStore) {
        let head = store.head();
        let owed = head
            .doc
            .extra
            .get(REBASE_SCOPES)
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        assert!(!head.scopes.is_empty());
        let ids: HashSet<&str> = owed.values().filter_map(Value::as_str).collect();
        assert_eq!(
            ids.len(),
            1,
            "one recovery id for the whole migration: {owed:?}"
        );
        for (name, scope) in head.scopes.iter() {
            assert!(scope.rebase.is_some(), "{name} owes a rebase");
            assert_eq!(
                scope.rebase_id.as_deref(),
                owed.get(name).and_then(Value::as_str),
                "{name}"
            );
        }
    }

    #[test]
    fn a_legacy_setup_with_a_device_moves_into_one_generation_and_owes_a_rebase() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        let before = legacy_names(dir.path());
        assert!(
            before.contains(&LEGACY_STATE.to_owned()) && before.len() >= 3,
            "{before:?}"
        );
        assert_eq!(migrate(dir.path()), Outcome::Migrated(Checkpoint::Accepted));
        let store = reopen(dir.path());
        let head = store.head();
        assert_eq!(
            head.id,
            HeadId {
                generation: 1,
                n: 0
            }
        );
        assert_eq!(head.device.as_deref(), Some("DEV"));
        assert!(head.setup.as_deref().is_some_and(|s| s.starts_with("su-")));
        let app = &head.scopes[APP_SCOPE];
        assert!(app.records.contains_key("pin:t:a") && app.records.contains_key("pin:t:b"));
        assert_eq!(app.base["pin:t:a"], "{\"u\":\"https://a.example/\"}");
        assert_eq!(
            app.journal.as_ref().map(Vec::len),
            Some(1),
            "the unsent outgoing file survives"
        );
        assert!(head.scopes["p:s1"].records.contains_key("pin:t:c"));
        assert!(head.doc.extra.get(SEQS).is_none());
        assert_eq!(head.doc.extra.get("sessionMark"), Some(&json!("sm-1")));
        let link_gen = head.doc.profiles["default"].extra[SCOPE_GEN]
            .as_str()
            .unwrap();
        assert_eq!(head.sgens.get("p:s1").map(String::as_str), Some(link_gen));
        owes_rebase_everywhere(&store);
        invariants::after_commit(head).unwrap();
        assert!(legacy_names(dir.path()).is_empty());
        let aside = legacy_aside(dir.path(), 1);
        for name in &before {
            assert_eq!(
                std::fs::read(aside.join(name)).unwrap(),
                std::fs::read(Path::new(FIXTURES).join("with-device").join(name)).unwrap(),
                "{name} is kept aside unchanged"
            );
        }
        assert!(aside.join(LEGACY_DOC).exists());
        assert_eq!(
            std::fs::read(dir.path().join(LEGACY_DOC)).unwrap(),
            stub_bytes()
        );
    }

    #[test]
    fn an_older_build_reads_the_stub_as_newer_and_finds_no_journal() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        migrate(dir.path());
        let stub: Value =
            serde_json::from_slice(&std::fs::read(dir.path().join(LEGACY_DOC)).unwrap()).unwrap();
        assert!(
            upgraded(stub.clone(), "v", DOCUMENT_VERSION).is_none(),
            "files.rs read_doc gives up on it"
        );
        assert!(
            stub["v"].as_u64().unwrap() > DOCUMENT_VERSION,
            "main's readSaved calls it newer"
        );
        assert!(stub.get("enabled").is_none() && stub.get("deviceId").is_none());
        assert!(legacy_names(dir.path()).is_empty());
    }

    #[test]
    fn a_deviceless_checkpoint_is_kept_when_its_outgoing_files_name_this_device() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("main-deviceless-local", dir.path());
        assert_eq!(migrate(dir.path()), Outcome::Migrated(Checkpoint::Accepted));
        let store = reopen(dir.path());
        let app = &store.head().scopes[APP_SCOPE];
        assert_eq!(app.base["pin:t:a"], "{\"u\":\"https://a.example/\"}");
        assert_eq!(app.journal.as_ref().map(Vec::len), Some(1));
        owes_rebase_everywhere(&store);
    }

    fn with_device_named(dir: &Path, device: &str) {
        let path = dir.join(LEGACY_DOC);
        let mut doc: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        doc["deviceId"] = json!(device);
        std::fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
    }

    #[test]
    fn a_deviceless_checkpoint_with_only_replicated_records_is_discarded() {
        let _quiet = quiet();
        for device in ["DEV", "PEER"] {
            let dir = tempfile::tempdir().unwrap();
            fixture("main-deviceless", dir.path());
            with_device_named(dir.path(), device);
            assert_eq!(
                migrate(dir.path()),
                Outcome::Migrated(Checkpoint::Discarded),
                "records from {device} replicate to every Mac, so they don't prove whose checkpoint it is"
            );
            let store = reopen(dir.path());
            assert!(
                store
                    .head()
                    .scopes
                    .values()
                    .all(|s| !s.base.contains_key("pin:t:a"))
            );
        }
    }

    #[test]
    fn a_deviceless_checkpoint_from_another_setup_is_discarded() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("foreign-deviceless", dir.path());
        assert_eq!(
            migrate(dir.path()),
            Outcome::Migrated(Checkpoint::Discarded)
        );
        let store = reopen(dir.path());
        let head = store.head();
        assert_eq!(head.device.as_deref(), Some("NEW"));
        for scope in head.scopes.values() {
            assert!(
                !scope.records.contains_key("pin:t:a") && !scope.base.contains_key("pin:t:a"),
                "the old setup's base never reaches the new one"
            );
            assert!(scope.records.values().all(|r| r.o.0 != "DEV"));
            assert!(scope.journal.is_none());
        }
        invariants::after_commit(head).unwrap();
    }

    #[test]
    fn a_deviceless_checkpoint_follows_its_clock_suffix_when_it_has_one() {
        let mut scopes = Scopes::new();
        scopes.insert(APP_SCOPE.into(), ScopeState::default());
        let mut map = Map::new();
        map.insert("clock".into(), json!("00000000a.0000.DEV"));
        assert!(checkpoint_belongs(&map, &scopes, "DEV"));
        assert!(!checkpoint_belongs(&map, &scopes, "NEW"));
        map.insert("clock".into(), json!("00000000a.0000."));
        assert!(
            !checkpoint_belongs(&map, &scopes, "DEV"),
            "an empty suffix and no evidence"
        );
        map.insert("device".into(), json!("NEW"));
        assert!(checkpoint_belongs(&map, &scopes, "NEW"));
        assert!(!checkpoint_belongs(&map, &scopes, "DEV"));
    }

    #[test]
    fn every_legacy_checkpoint_writer_leaves_the_clock_suffix_empty() {
        let opened = open_sealed(
            &keys(),
            std::fs::read_to_string(
                Path::new(FIXTURES)
                    .join("main-deviceless")
                    .join(LEGACY_STATE),
            )
            .ok()
            .as_deref(),
        )
        .unwrap()
        .unwrap();
        let checkpoint: Value = serde_json::from_str(&opened).unwrap();
        assert!(checkpoint.get("device").is_none());
        assert_eq!(hlc_device(checkpoint["clock"].as_str().unwrap()), "");
    }

    #[test]
    fn a_rejoin_crash_keeps_only_the_new_setups_parts() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("rejoin-crash", dir.path());
        assert_eq!(
            migrate(dir.path()),
            Outcome::Migrated(Checkpoint::Discarded)
        );
        let store = reopen(dir.path());
        let app = &store.head().scopes[APP_SCOPE];
        assert!(app.records.contains_key("pin:t:n"));
        assert!(!app.records.contains_key("pin:t:a") && !app.records.contains_key("pin:t:b"));
        assert!(
            app.journal.is_none(),
            "the old device's outgoing file isn't this setup's"
        );
    }

    #[test]
    fn a_replace_part_drops_the_scope_it_replaced() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("replace-part", dir.path());
        migrate(dir.path());
        let store = reopen(dir.path());
        let app = &store.head().scopes[APP_SCOPE];
        assert!(app.records.contains_key("pin:t:new"));
        assert!(!app.records.contains_key("pin:t:a") && !app.base.contains_key("pin:t:a"));
    }

    #[test]
    fn an_unmarked_sync_json_still_owes_a_rebase_and_stays_unmarked() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("unmarked", dir.path());
        migrate(dir.path());
        let store = reopen(dir.path());
        assert!(store.head().doc.extra.get("sessionMark").is_none());
        owes_rebase_everywhere(&store);
    }

    #[test]
    fn a_link_whose_scope_generation_moved_gets_a_fresh_scope() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("scope-gen-moved", dir.path());
        migrate(dir.path());
        let store = reopen(dir.path());
        let head = store.head();
        assert_eq!(head.sgens["p:s1"], "sg-readded");
        assert!(
            head.scopes["p:s1"].records.is_empty(),
            "the old incarnation's records are gone"
        );
        invariants::after_commit(head).unwrap();
    }

    #[test]
    fn a_missing_or_disabled_sync_json_installs_sync_off_once() {
        let _quiet = quiet();
        for disabled in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            if disabled {
                fixture("disabled", dir.path());
            }
            assert_eq!(migrate(dir.path()), Outcome::Migrated(Checkpoint::Absent));
            let store = reopen(dir.path());
            assert!(!store.head().enabled() && store.head().setup.is_none());
            assert_eq!(
                store.head().doc.folder.is_some(),
                disabled,
                "the folder choice is kept"
            );
            invariants::after_commit(store.head()).unwrap();
            drop(store);
            assert_eq!(migrate(dir.path()), Outcome::Current);
            assert_eq!(
                reopen(dir.path()).head().id,
                HeadId {
                    generation: 1,
                    n: 0
                }
            );
        }
    }

    #[test]
    fn a_locked_launch_defers_and_the_key_completes_it() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        let before = legacy_names(dir.path());
        let handle = Arc::new(parking_lot::Mutex::new(
            SyncStore::open(dir.path(), Arc::new(RealFs)).unwrap(),
        ));
        let none = |_: &str| None;
        assert_eq!(
            settle(&mut handle.lock(), dir.path(), &RealFs, &none).unwrap(),
            Outcome::Deferred
        );
        assert!(!handle.lock().initialized());
        assert!(deferred(&RealFs, dir.path()));
        assert_eq!(legacy_names(dir.path()), before);
        assert_eq!(
            legacy_doc(&RealFs, dir.path())
                .and_then(|d| d.device_id)
                .as_deref(),
            Some("DEV")
        );
        assert!(matches!(
            complete(&handle, dir.path(), &RealFs, keys()),
            Ok(Outcome::Migrated(_))
        ));
        assert!(!deferred(&RealFs, dir.path()));
        assert!(
            handle.lock().head().scopes[APP_SCOPE]
                .records
                .contains_key("pin:t:a")
        );
    }

    #[test]
    fn stopping_while_locked_installs_sync_off_and_forgets_the_key() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        for name in legacy_names(dir.path()) {
            std::fs::remove_file(dir.path().join(name)).unwrap();
        }
        let handle = Arc::new(parking_lot::Mutex::new(
            SyncStore::open(dir.path(), Arc::new(RealFs)).unwrap(),
        ));
        let mut off = legacy_doc(&RealFs, dir.path()).unwrap();
        off.enabled = false;
        let head = stop_unmigrated(
            &handle,
            dir.path(),
            &RealFs,
            off,
            Some("/tmp/w82-chain".into()),
        )
        .unwrap();
        assert_eq!(head.generation, 1);
        let store = handle.lock();
        let effects: Vec<&Effect> = store.head().effects.iter().map(|l| &l.effect).collect();
        assert!(
            matches!(effects.as_slice(), [Effect::DeleteChain { device, .. }, Effect::ForgetKey { device: forgotten }] if device == "DEV" && forgotten == "DEV"),
            "{effects:?}"
        );
        assert!(!deferred(&RealFs, dir.path()));
        assert!(legacy_names(dir.path()).is_empty());
        assert!(held_keys(&RealFs, dir.path()).is_empty());
    }

    #[test]
    fn a_downgrade_that_turned_sync_on_again_is_migrated_over_the_stale_store() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        migrate(dir.path());
        fixture("downgrade-turned-on", dir.path());
        assert_eq!(migrate(dir.path()), Outcome::Migrated(Checkpoint::Absent));
        let store = reopen(dir.path());
        let head = store.head();
        assert_eq!(head.id.generation, 2);
        assert_eq!(head.device.as_deref(), Some("EVE"));
        assert!(head.scopes[APP_SCOPE].records.contains_key("pin:t:e"));
        assert!(!head.scopes[APP_SCOPE].records.contains_key("pin:t:a"));
        assert!(head.effects.iter().any(|l| l.effect
            == Effect::ForgetKey {
                device: "DEV".into()
            }));
        assert!(!store_root(dir.path()).join("g1").exists());
        assert!(legacy_aside(dir.path(), 2).join(LEGACY_DOC).exists());
        assert!(
            legacy_aside(dir.path(), 1).join(LEGACY_STATE).exists(),
            "the first migration's files stay put"
        );
        owes_rebase_everywhere(&store);
        drop(store);
        assert_eq!(migrate(dir.path()), Outcome::Current);
    }

    #[test]
    fn a_downgrade_that_left_sync_off_keeps_the_store() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        migrate(dir.path());
        fixture("downgrade-left-off", dir.path());
        assert_eq!(migrate(dir.path()), Outcome::Current);
        assert!(
            legacy_names(dir.path()).is_empty(),
            "the old build's empty state file is moved aside too"
        );
        let store = reopen(dir.path());
        assert_eq!(store.head().id.generation, 1);
        assert_eq!(store.head().device.as_deref(), Some("DEV"));
    }

    #[test]
    fn a_torn_stub_never_overwrites_the_kept_sync_json() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        let original = std::fs::read(dir.path().join(LEGACY_DOC)).unwrap();
        migrate(dir.path());
        let stub = stub_bytes();
        std::fs::write(dir.path().join(LEGACY_DOC), &stub[..stub.len() / 2]).unwrap();
        assert_eq!(migrate(dir.path()), Outcome::Current);
        assert_eq!(
            std::fs::read(legacy_aside(dir.path(), 1).join(LEGACY_DOC)).unwrap(),
            original
        );
        assert_eq!(std::fs::read(dir.path().join(LEGACY_DOC)).unwrap(), stub);
    }

    #[test]
    fn a_torn_stub_can_use_the_committed_head_when_the_marker_is_missing() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        let path = dir.path().join(LEGACY_DOC);
        let original = std::fs::read(&path).unwrap();
        migrate(dir.path());
        std::fs::remove_file(store_root(dir.path()).join(MARKER)).unwrap();
        let stub = stub_bytes();
        std::fs::write(&path, &stub[..stub.len() / 2]).unwrap();

        assert_eq!(migrate(dir.path()), Outcome::Current);
        assert_eq!(std::fs::read(&path).unwrap(), stub);
        assert_eq!(
            std::fs::read(legacy_aside(dir.path(), 1).join(LEGACY_DOC)).unwrap(),
            original
        );
    }

    #[test]
    fn a_torn_stub_can_be_repaired_from_a_hash_named_archive_copy() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        let path = dir.path().join(LEGACY_DOC);
        let original = std::fs::read(&path).unwrap();
        migrate(dir.path());
        let archive = legacy_aside(dir.path(), 1);
        let hash_named = archive.join(format!(
            "{LEGACY_DOC}.{}",
            &super::super::codec::hash_hex(&original)[..12]
        ));
        std::fs::rename(archive.join(LEGACY_DOC), &hash_named).unwrap();
        let mut different = original.clone();
        different.push(b'\n');
        std::fs::write(archive.join(LEGACY_DOC), &different).unwrap();
        let stub = stub_bytes();
        std::fs::write(&path, &stub[..stub.len() / 2]).unwrap();

        assert_eq!(migrate(dir.path()), Outcome::Current);
        assert_eq!(std::fs::read(&path).unwrap(), stub);
        assert_eq!(std::fs::read(&hash_named).unwrap(), original);
    }

    #[test]
    fn a_verified_newer_archive_can_repair_a_stub_even_when_an_older_copy_is_unreadable() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        let path = dir.path().join(LEGACY_DOC);
        migrate(dir.path());
        let unreadable = legacy_aside(dir.path(), 0).join(LEGACY_DOC);
        std::fs::create_dir_all(&unreadable).unwrap();
        let stub = stub_bytes();
        std::fs::write(&path, &stub[..stub.len() / 2]).unwrap();

        assert_eq!(migrate(dir.path()), Outcome::Current);
        assert_eq!(std::fs::read(&path).unwrap(), stub);
        assert!(unreadable.is_dir());
    }

    #[test]
    fn a_verified_stub_is_repaired_without_retiring_oversized_legacy_files() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        terabyte_state(dir.path());
        let path = dir.path().join(LEGACY_DOC);
        let handle = shared(dir.path(), Arc::new(RealFs)).unwrap();
        let mut off = legacy_doc(&RealFs, dir.path()).unwrap();
        off.enabled = false;
        stop_unmigrated(&handle, dir.path(), &RealFs, off, None).unwrap();
        drop(handle);
        let stub = stub_bytes();
        std::fs::write(&path, &stub[..stub.len() / 2]).unwrap();

        assert_eq!(migrate(dir.path()), Outcome::Current);
        assert_eq!(std::fs::read(&path).unwrap(), stub);
        assert!(!current_doc(&RealFs, dir.path()).unwrap().unwrap().enabled);
        assert_eq!(
            std::fs::metadata(dir.path().join(LEGACY_STATE))
                .unwrap()
                .len(),
            1 << 40
        );
    }

    #[test]
    fn a_torn_stub_can_be_repaired_from_the_stop_fallback_copy() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        let path = dir.path().join(LEGACY_DOC);
        let original = std::fs::read(&path).unwrap();
        let handle = shared(dir.path(), Arc::new(RealFs)).unwrap();
        let blocked = legacy_aside(dir.path(), 1);
        std::fs::write(&blocked, b"not a dir").unwrap();
        let mut off = legacy_doc(&RealFs, dir.path()).unwrap();
        off.enabled = false;
        stop_unmigrated(&handle, dir.path(), &RealFs, off, None).unwrap();
        drop(handle);
        std::fs::remove_file(blocked).unwrap();
        let stub = stub_bytes();
        let name = format!(
            "{KEPT_COPY}{}.json",
            &super::super::codec::hash_hex(&original)[..12]
        );
        assert_eq!(std::fs::read(dir.path().join(&name)).unwrap(), original);

        for _ in 0..2 {
            std::fs::write(&path, &stub[..stub.len() / 2]).unwrap();
            assert_eq!(migrate(dir.path()), Outcome::Current);
            assert_eq!(std::fs::read(&path).unwrap(), stub);
        }
    }

    #[test]
    fn a_fresh_store_does_not_write_a_stub_without_legacy_input() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        assert!(open(dir.path(), Arc::new(RealFs), &key_for_dev).is_ok());
        assert!(!dir.path().join(LEGACY_DOC).exists());
        assert_eq!(migrate(dir.path()), Outcome::Current);
        assert!(!dir.path().join(LEGACY_DOC).exists());
    }

    #[test]
    fn a_failed_move_aside_pauses_sync_and_counts_the_failure() {
        let started = crate::telemetry::test_client::start(true);
        let take = || ardia_telemetry::counts::take(ardia_telemetry::consent_now().as_ref());
        take();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        let blocked = legacy_aside(dir.path(), 1);
        std::fs::create_dir_all(blocked.parent().unwrap()).unwrap();
        std::fs::write(&blocked, b"not a dir").unwrap();
        let mut store = SyncStore::open(dir.path(), Arc::new(RealFs)).unwrap();
        let failed = settle(&mut store, dir.path(), &RealFs, &key_for_dev);
        assert!(matches!(failed, Err(OpenError::Io(_))), "{failed:?}");
        drop(store);
        assert!(
            !deferred(&RealFs, dir.path()),
            "the generation already holds this sync.json"
        );
        let counted = take();
        assert!(counted.get(MIGRATION_FAILURES).and_then(Value::as_u64) >= Some(1));
        assert!(
            counted.get(MIGRATIONS).and_then(Value::as_u64) >= Some(1),
            "the commit counts once it lands"
        );
        std::fs::remove_file(&blocked).unwrap();
        assert_eq!(
            migrate(dir.path()),
            Outcome::Current,
            "the next launch only finishes moving the files"
        );
        assert_eq!(
            std::fs::read(dir.path().join(LEGACY_DOC)).unwrap(),
            stub_bytes()
        );
        let store = reopen(dir.path());
        assert_eq!(store.head().id.generation, 1);
        assert!(
            store.head().scopes[APP_SCOPE]
                .records
                .contains_key("pin:t:a")
        );
        drop(started);
    }

    #[test]
    fn a_sync_json_from_a_newer_version_pauses_and_is_left_alone() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        let path = dir.path().join(LEGACY_DOC);
        let mut doc: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        doc["v"] = json!(DOCUMENT_VERSION + 1);
        let newer = serde_json::to_vec(&doc).unwrap();
        std::fs::write(&path, &newer).unwrap();
        let mut store = SyncStore::open(dir.path(), Arc::new(RealFs)).unwrap();
        let paused = settle(&mut store, dir.path(), &RealFs, &key_for_dev);
        assert!(matches!(paused, Err(OpenError::Damaged(_))), "{paused:?}");
        assert!(!store.initialized());
        assert_eq!(std::fs::read(&path).unwrap(), newer);
        assert!(!legacy_names(dir.path()).is_empty());
    }

    #[test]
    fn stopping_with_nothing_waiting_to_move_is_refused() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        migrate(dir.path());
        let handle = Arc::new(parking_lot::Mutex::new(reopen(dir.path())));
        let refused = stop_unmigrated(&handle, dir.path(), &RealFs, SyncDoc::default(), None);
        assert!(
            matches!(refused, Err(CommitError::Invalid(_))),
            "{refused:?}"
        );
        assert!(handle.lock().head().enabled());
    }

    #[test]
    fn a_link_with_a_scope_generation_but_no_saved_scope_gets_a_fresh_one_that_owes_a_rebase() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        let path = dir.path().join(LEGACY_DOC);
        let mut doc: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        doc["profiles"]["third"] = json!({"syncId": "s3", "enabled": true, "scopeGen": "sg-third"});
        std::fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
        migrate(dir.path());
        let store = reopen(dir.path());
        let head = store.head();
        assert_eq!(head.sgens.get("p:s3").map(String::as_str), Some("sg-third"));
        assert_eq!(head.scopes["p:s3"].await_remote, Some(true));
        owes_rebase_everywhere(&store);
        invariants::after_commit(head).unwrap();
    }

    #[test]
    fn readers_see_the_legacy_doc_while_a_locked_re_upgrade_waits() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        migrate(dir.path());
        fixture("downgrade-turned-on", dir.path());
        let mut store = SyncStore::open(dir.path(), Arc::new(RealFs)).unwrap();
        let none = |_: &str| None;
        assert_eq!(
            settle(&mut store, dir.path(), &RealFs, &none).unwrap(),
            Outcome::Deferred
        );
        drop(store);
        assert!(deferred(&RealFs, dir.path()));
        let shown = current_doc(&RealFs, dir.path()).unwrap().unwrap();
        assert_eq!(shown.device_id.as_deref(), Some("EVE"));
        let stale = super::super::read_head_doc(&RealFs, dir.path())
            .unwrap()
            .unwrap();
        assert_eq!(
            stale.device_id.as_deref(),
            Some("DEV"),
            "the stale head is still there, which is why readers go through current_doc"
        );
    }

    fn rewritten_by_an_older_build(image: &Image) -> Option<Image> {
        let path = Path::new(ROOT).join(LEGACY_DOC);
        let bytes = image.files.get(&path)?;
        if !matches!(parse_legacy_doc(bytes), LegacyDoc::Doc(_)) {
            return None;
        }
        let mut doc: Value = serde_json::from_slice(bytes).ok()?;
        doc["lastSyncedAt"] = json!(1_790_000_123_456_i64);
        let mut files = image.files.clone();
        files.insert(path, serde_json::to_vec(&doc).ok()?);
        Some(Image {
            files,
            dirs: image.dirs.clone(),
        })
    }

    #[test]
    fn a_crash_at_every_step_of_a_stop_never_turns_sync_back_on_against_its_own_cleanup() {
        let _quiet = quiet();
        let root = Path::new(ROOT);
        let base = image_of(|dir| fixture("with-device", dir));
        let stop = |fs: &Arc<RecordingFs>| {
            let durable: Arc<dyn Durable> = fs.clone();
            let handle = Arc::new(parking_lot::Mutex::new(
                SyncStore::open(root, durable)
                    .map_err(|problem| CommitError::Io(problem.to_string()))?,
            ));
            let Some(mut off) = legacy_doc(fs.as_ref(), root) else {
                return Err(CommitError::Io(
                    "the process crashed before the stop".into(),
                ));
            };
            off.enabled = false;
            stop_unmigrated(&handle, root, fs.as_ref(), off, None)
        };
        let clean = Arc::new(RecordingFs::from_image(root, &base, Recorder::default()));
        stop(&clean).unwrap();
        let total = clean.recorder.boundaries();
        let mut checked = 0;
        for k in 0..total {
            let recorder = Recorder::default();
            recorder.crash_at(k);
            let crashed = Arc::new(RecordingFs::from_image(root, &base, recorder));
            let _ = stop(&crashed);
            for variant in crashed.variants() {
                let image = crashed.image(variant);
                let rewritten = rewritten_by_an_older_build(&image);
                for (image, how) in
                    std::iter::once((image, "as left")).chain(rewritten.map(|i| (i, "rewritten")))
                {
                    let at =
                        format!("crash at boundary {k} of {total}, {variant:?}, sync.json {how}");
                    let relaunched =
                        Arc::new(RecordingFs::from_image(root, &image, Recorder::default()));
                    let stopped = super::super::read_head_doc(relaunched.as_ref(), root)
                        .ok()
                        .flatten()
                        .is_some_and(|doc| doc.extra.contains_key(LEGACY_STOPPED));
                    if settle_on(&relaunched).is_err() {
                        assert_eq!(variant, Variant::TornLast, "{at}");
                        continue;
                    }
                    let store = reopen_on(&relaunched);
                    let head = store.head();
                    let forgetting = head.effects.iter().any(|l| {
                        l.effect
                            == Effect::ForgetKey {
                                device: "DEV".into(),
                            }
                    });
                    assert!(
                        !(head.enabled() && head.device.as_deref() == Some("DEV") && forgetting),
                        "{at}"
                    );
                    if stopped {
                        assert!(!head.enabled(), "{at}: a committed stop stays stopped");
                        assert!(!deferred(relaunched.as_ref(), root), "{at}");
                    }
                    invariants::after_commit(head).unwrap();
                    checked += 1;
                }
            }
        }
        assert!(checked >= 10, "{checked}");
    }

    #[test]
    fn a_stop_whose_cleanup_fails_still_reports_stopped_and_writes_the_stub() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        let original = std::fs::read(dir.path().join(LEGACY_DOC)).unwrap();
        let blocked = legacy_aside(dir.path(), 1);
        std::fs::create_dir_all(blocked.parent().unwrap()).unwrap();
        std::fs::write(&blocked, b"not a dir").unwrap();
        let handle = Arc::new(parking_lot::Mutex::new(
            SyncStore::open(dir.path(), Arc::new(RealFs)).unwrap(),
        ));
        let mut off = legacy_doc(&RealFs, dir.path()).unwrap();
        off.enabled = false;
        stop_unmigrated(&handle, dir.path(), &RealFs, off, None).unwrap();
        assert!(!deferred(&RealFs, dir.path()));
        assert_eq!(
            std::fs::read(dir.path().join(LEGACY_DOC)).unwrap(),
            stub_bytes()
        );
        let kept: Vec<Vec<u8>> = RealFs
            .list(dir.path())
            .unwrap()
            .into_iter()
            .filter(|name| is_kept_copy(name))
            .map(|name| std::fs::read(dir.path().join(name)).unwrap())
            .collect();
        assert_eq!(
            kept,
            vec![original.clone()],
            "the original sync.json is kept beside the stub"
        );
        drop(handle);
        std::fs::remove_file(&blocked).unwrap();
        assert_eq!(migrate(dir.path()), Outcome::Current);
        assert!(
            RealFs
                .list(dir.path())
                .unwrap()
                .iter()
                .all(|n| !is_kept_copy(n))
        );
        assert!(
            RealFs
                .list(&legacy_aside(dir.path(), 1))
                .unwrap()
                .into_iter()
                .any(
                    |name| std::fs::read(legacy_aside(dir.path(), 1).join(name)).unwrap()
                        == original
                )
        );
        assert!(!reopen(dir.path()).head().enabled());
    }

    #[test]
    fn a_stopped_device_never_comes_back_even_when_its_old_sync_json_changes() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        let before = std::fs::read(dir.path().join(LEGACY_DOC)).unwrap();
        let handle = Arc::new(parking_lot::Mutex::new(
            SyncStore::open(dir.path(), Arc::new(RealFs)).unwrap(),
        ));
        let mut off = legacy_doc(&RealFs, dir.path()).unwrap();
        off.enabled = false;
        stop_unmigrated(&handle, dir.path(), &RealFs, off, None).unwrap();
        drop(handle);
        let mut doc: Value = serde_json::from_slice(&before).unwrap();
        doc["lastSyncedAt"] = json!(1_790_000_123_456_i64);
        std::fs::write(
            dir.path().join(LEGACY_DOC),
            serde_json::to_vec(&doc).unwrap(),
        )
        .unwrap();
        assert!(!deferred(&RealFs, dir.path()));
        assert_eq!(migrate(dir.path()), Outcome::Current);
        assert!(!reopen(dir.path()).head().enabled());
        assert_eq!(
            std::fs::read(dir.path().join(LEGACY_DOC)).unwrap(),
            stub_bytes()
        );
    }

    #[test]
    fn a_journal_part_added_after_the_commit_is_migrated_not_dropped() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        let blocked = legacy_aside(dir.path(), 1);
        std::fs::create_dir_all(blocked.parent().unwrap()).unwrap();
        std::fs::write(&blocked, b"not a dir").unwrap();
        let mut store = SyncStore::open(dir.path(), Arc::new(RealFs)).unwrap();
        assert!(settle(&mut store, dir.path(), &RealFs, &key_for_dev).is_err());
        drop(store);
        std::fs::remove_file(&blocked).unwrap();
        let added = legacy_part(4);
        std::fs::copy(
            Path::new(FIXTURES).join("replace-part").join(&added),
            dir.path().join(&added),
        )
        .unwrap();
        assert!(
            deferred(&RealFs, dir.path()),
            "an older build changed the legacy files"
        );
        assert!(matches!(migrate(dir.path()), Outcome::Migrated(_)));
        let store = reopen(dir.path());
        let app = &store.head().scopes[APP_SCOPE];
        assert!(
            app.records.contains_key("pin:t:new"),
            "the part the older build added is replayed"
        );
        assert_eq!(store.head().id.generation, 2);
    }

    #[test]
    fn every_link_and_the_app_scope_owe_a_rebase_even_with_nothing_saved() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        let path = dir.path().join(LEGACY_DOC);
        let mut doc: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        doc["profiles"]["fourth"] = json!({"syncId": "s4", "enabled": true});
        std::fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
        let other = |_: &str| Some(Arc::new(SyncKeys::new(&[1u8; 32])));
        let mut store = SyncStore::open(dir.path(), Arc::new(RealFs)).unwrap();
        assert_eq!(
            settle(&mut store, dir.path(), &RealFs, &other).unwrap(),
            Outcome::Migrated(Checkpoint::Discarded),
            "a phrase that opens none of the old files"
        );
        let head = store.head();
        for scope in [APP_SCOPE, "p:s1", "p:s4"] {
            assert!(head.scopes.contains_key(scope), "{scope}");
            assert!(head.scopes[scope].rebase.is_some(), "{scope} owes a rebase");
        }
        let link_gen = head.doc.profiles["fourth"].extra[SCOPE_GEN]
            .as_str()
            .unwrap();
        assert_eq!(head.sgens["p:s4"], link_gen);
        assert_eq!(head.scopes["p:s4"].await_remote, Some(true));
        invariants::after_commit(head).unwrap();
    }

    #[test]
    fn status_reads_paused_while_a_newer_sync_json_waits() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        migrate(dir.path());
        let mut doc: Value = serde_json::from_slice(
            &std::fs::read(Path::new(FIXTURES).join("with-device").join(LEGACY_DOC)).unwrap(),
        )
        .unwrap();
        doc["v"] = json!(DOCUMENT_VERSION + 1);
        std::fs::write(
            dir.path().join(LEGACY_DOC),
            serde_json::to_vec(&doc).unwrap(),
        )
        .unwrap();
        assert!(matches!(
            current_doc(&RealFs, dir.path()),
            Err(OpenError::Damaged(_))
        ));
    }

    struct Failing {
        refuse: Box<dyn Fn(&Path) -> bool + Send + Sync>,
    }

    impl Failing {
        fn check(&self, path: &Path) -> io::Result<()> {
            if (self.refuse)(path) {
                return Err(io::Error::other("refused by the test"));
            }
            Ok(())
        }
    }

    impl Durable for Failing {
        fn read(&self, path: &Path) -> io::Result<Option<Vec<u8>>> {
            RealFs.read(path)
        }
        fn list(&self, dir: &Path) -> io::Result<Vec<String>> {
            RealFs.list(dir)
        }
        fn exists(&self, path: &Path) -> bool {
            RealFs.exists(path)
        }
        fn create_dir(&self, path: &Path) -> io::Result<()> {
            self.check(path)?;
            RealFs.create_dir(path)
        }
        fn write_tmp(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
            self.check(path)?;
            RealFs.write_tmp(path, bytes)
        }
        fn fsync(&self, path: &Path) -> io::Result<()> {
            RealFs.fsync(path)
        }
        fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
            RealFs.rename(from, to)
        }
        fn fsync_dir(&self, dir: &Path) -> io::Result<()> {
            RealFs.fsync_dir(dir)
        }
        fn remove(&self, path: &Path) -> io::Result<()> {
            RealFs.remove(path)
        }
        fn remove_dir_all(&self, path: &Path) -> io::Result<()> {
            RealFs.remove_dir_all(path)
        }
        fn lock(&self, path: &Path) -> io::Result<Box<dyn Send + Sync>> {
            RealFs.lock(path)
        }
        fn ubiquitous(&self, _dir: &Path) -> bool {
            false
        }
    }

    fn cleanup_fails(data_dir: &Path, marker_too: bool) -> Failing {
        let data_dir = data_dir.to_path_buf();
        let root = store_root(&data_dir);
        Failing {
            refuse: Box::new(move |path| {
                (path.parent() == Some(data_dir.as_path()) && path != root)
                    || path.to_string_lossy().contains("legacy-g")
                    || (marker_too
                        && path.parent() == Some(root.as_path())
                        && path.to_string_lossy().contains(MARKER))
            }),
        }
    }

    fn stop_through(fs: &Failing, dir: &Path) -> (StoreHandle, Result<HeadId, CommitError>) {
        let handle = Arc::new(parking_lot::Mutex::new(
            SyncStore::open(dir, Arc::new(RealFs)).unwrap(),
        ));
        let mut off = legacy_doc(&RealFs, dir).unwrap();
        off.enabled = false;
        let stopped = stop_unmigrated(&handle, dir, fs, off, None);
        (handle, stopped)
    }

    #[test]
    fn a_committed_stop_stays_stopped_after_the_engine_saves_a_doc_without_its_marks() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        let (handle, stopped) = stop_through(&cleanup_fails(dir.path(), false), dir.path());
        let head = stopped.unwrap();
        assert!(
            !is_stub(&std::fs::read(dir.path().join(LEGACY_DOC)).unwrap()),
            "neither the move nor the stub landed"
        );
        let unmarked = SyncDoc {
            folder: Some("/tmp/w82-another-folder".into()),
            ..SyncDoc::default()
        };
        let saved = handle.lock().commit(
            head,
            Txn {
                doc: Some(unmarked),
                ..Txn::default()
            },
        );
        assert!(saved.is_ok(), "{saved:?}");
        assert!(!handle.lock().head().doc.extra.contains_key(LEGACY_STOPPED));
        drop(handle);
        assert!(!deferred(&RealFs, dir.path()));
        assert!(!current_doc(&RealFs, dir.path()).unwrap().unwrap().enabled);
        assert_eq!(migrate(dir.path()), Outcome::Current);
        let store = reopen(dir.path());
        assert!(!store.head().enabled());
        assert_eq!(
            store.head().doc.folder.as_deref(),
            Some("/tmp/w82-another-folder")
        );
        assert_eq!(
            std::fs::read(dir.path().join(LEGACY_DOC)).unwrap(),
            stub_bytes()
        );
    }

    #[test]
    fn a_committed_stop_that_can_record_itself_nowhere_beside_the_old_files_still_reports_the_stop()
    {
        let started = crate::telemetry::test_client::start(true);
        taken();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        let (handle, stopped) = stop_through(&cleanup_fails(dir.path(), true), dir.path());
        assert_eq!(stopped.ok(), Some(handle.lock().head().id));
        assert!(!handle.lock().head().enabled());
        assert!(handle.lock().head().doc.extra.contains_key(LEGACY_STOPPED));
        drop(handle);
        assert!(
            !deferred(&RealFs, dir.path()),
            "the committed head still names the stop"
        );
        assert_eq!(
            taken()
                .get(STOPS_UNRECORDED_BESIDE_OLD_FILES)
                .and_then(Value::as_u64),
            Some(1)
        );
        drop(started);
    }

    struct WeakOnceCurrentMoves {
        root: PathBuf,
        moved: std::sync::atomic::AtomicBool,
    }

    impl Durable for WeakOnceCurrentMoves {
        fn read(&self, path: &Path) -> io::Result<Option<Vec<u8>>> {
            RealFs.read(path)
        }
        fn list(&self, dir: &Path) -> io::Result<Vec<String>> {
            RealFs.list(dir)
        }
        fn exists(&self, path: &Path) -> bool {
            RealFs.exists(path)
        }
        fn create_dir(&self, path: &Path) -> io::Result<()> {
            RealFs.create_dir(path)
        }
        fn write_tmp(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
            RealFs.write_tmp(path, bytes)
        }
        fn fsync(&self, path: &Path) -> io::Result<()> {
            RealFs.fsync(path)
        }
        fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
            RealFs.rename(from, to)?;
            if to == self.root.join(super::super::codec::CURRENT) {
                self.moved.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            Ok(())
        }
        fn fsync_dir(&self, dir: &Path) -> io::Result<()> {
            if dir == self.root && self.moved.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(io::Error::from(io::ErrorKind::Unsupported));
            }
            RealFs.fsync_dir(dir)
        }
        fn remove(&self, path: &Path) -> io::Result<()> {
            RealFs.remove(path)
        }
        fn remove_dir_all(&self, path: &Path) -> io::Result<()> {
            RealFs.remove_dir_all(path)
        }
        fn lock(&self, path: &Path) -> io::Result<Box<dyn Send + Sync>> {
            RealFs.lock(path)
        }
        fn ubiquitous(&self, _dir: &Path) -> bool {
            false
        }
    }

    #[test]
    fn a_stop_the_disk_hasnt_confirmed_yet_reports_it_landed_unconfirmed() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        let weak: Arc<dyn Durable> = Arc::new(WeakOnceCurrentMoves {
            root: store_root(dir.path()),
            moved: std::sync::atomic::AtomicBool::new(false),
        });
        let handle = Arc::new(parking_lot::Mutex::new(
            SyncStore::open(dir.path(), weak.clone()).unwrap(),
        ));
        let mut off = legacy_doc(&RealFs, dir.path()).unwrap();
        off.enabled = false;
        let stopped = stop_unmigrated(&handle, dir.path(), weak.as_ref(), off, None);
        assert!(
            matches!(stopped, Err(CommitError::Unsynced(_))),
            "{stopped:?}"
        );
        assert!(!handle.lock().head().enabled());
        drop(handle);
        assert!(!current_doc(&RealFs, dir.path()).unwrap().unwrap().enabled);
        assert!(
            !is_stub(&std::fs::read(dir.path().join(LEGACY_DOC)).unwrap()),
            "nothing replaces sync.json until the stop is confirmed"
        );
        assert!(dir.path().join(LEGACY_STATE).exists());
    }

    #[test]
    fn a_migration_the_disk_hasnt_confirmed_leaves_the_old_files_until_it_has() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        let before = legacy_names(dir.path());
        let weak: Arc<dyn Durable> = Arc::new(WeakOnceCurrentMoves {
            root: store_root(dir.path()),
            moved: std::sync::atomic::AtomicBool::new(false),
        });
        let mut store = SyncStore::open(dir.path(), weak.clone()).unwrap();
        let outcome = settle(&mut store, dir.path(), weak.as_ref(), &key_for_dev).unwrap();
        assert!(matches!(outcome, Outcome::Migrated(_)), "{outcome:?}");
        assert!(store.head().enabled());
        drop(store);
        assert!(
            !is_stub(&std::fs::read(dir.path().join(LEGACY_DOC)).unwrap()),
            "sync.json stays until CURRENT is confirmed"
        );
        assert_eq!(legacy_names(dir.path()), before);
        let mut again = SyncStore::open(dir.path(), weak.clone()).unwrap();
        assert_eq!(
            settle(&mut again, dir.path(), weak.as_ref(), &key_for_dev).unwrap(),
            Outcome::Current
        );
        drop(again);
        assert_eq!(
            legacy_names(dir.path()),
            before,
            "a launch whose disk still can't confirm the head retires nothing either"
        );
        assert_eq!(migrate(dir.path()), Outcome::Current);
        assert!(
            legacy_names(dir.path()).is_empty(),
            "a confirmed launch retires them"
        );
    }

    #[test]
    fn an_unreadable_journal_never_hides_a_committed_stop() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        let (handle, stopped) = stop_through(&cleanup_fails(dir.path(), false), dir.path());
        stopped.unwrap();
        drop(handle);
        let part = dir.path().join(legacy_part(1));
        std::fs::remove_file(&part).unwrap();
        std::fs::create_dir(&part).unwrap();
        assert!(RealFs.read(&part).is_err());
        assert!(!deferred(&RealFs, dir.path()));
        assert!(!current_doc(&RealFs, dir.path()).unwrap().unwrap().enabled);
    }

    #[test]
    fn a_partly_cleaned_legacy_set_is_recognised_as_already_moved() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        migrate(dir.path());
        let from = Path::new(FIXTURES).join("with-device");
        for name in [
            LEGACY_DOC.to_owned(),
            LEGACY_STATE.to_owned(),
            legacy_part(1),
        ] {
            std::fs::copy(from.join(&name), dir.path().join(&name)).unwrap();
        }
        assert!(!deferred(&RealFs, dir.path()));
        assert_eq!(migrate(dir.path()), Outcome::Current);
        assert_eq!(
            reopen(dir.path()).head().id.generation,
            1,
            "no migration from the partial set"
        );
        assert_eq!(
            std::fs::read(dir.path().join(LEGACY_DOC)).unwrap(),
            stub_bytes()
        );
        assert!(legacy_names(dir.path()).is_empty());
    }

    #[test]
    fn a_weak_directory_flush_never_unlinks_the_originals() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        let before = legacy_names(dir.path());
        let weak = WeakDir {
            inner: Arc::new(RealFs),
            dir: dir.path().to_path_buf(),
        };
        let mut store = SyncStore::open(dir.path(), Arc::new(RealFs)).unwrap();
        assert!(matches!(
            settle(&mut store, dir.path(), &weak, &key_for_dev),
            Ok(Outcome::Migrated(_))
        ));
        drop(store);
        assert_eq!(
            legacy_names(dir.path()),
            before,
            "the stub's flush was weak, so nothing is unlinked"
        );
        assert_eq!(migrate(dir.path()), Outcome::Current);
        assert!(legacy_names(dir.path()).is_empty());
    }

    struct WeakDir {
        inner: Arc<dyn Durable>,
        dir: PathBuf,
    }

    impl Durable for WeakDir {
        fn read(&self, path: &Path) -> io::Result<Option<Vec<u8>>> {
            self.inner.read(path)
        }
        fn list(&self, dir: &Path) -> io::Result<Vec<String>> {
            self.inner.list(dir)
        }
        fn exists(&self, path: &Path) -> bool {
            self.inner.exists(path)
        }
        fn create_dir(&self, path: &Path) -> io::Result<()> {
            self.inner.create_dir(path)
        }
        fn write_tmp(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
            self.inner.write_tmp(path, bytes)
        }
        fn fsync(&self, path: &Path) -> io::Result<()> {
            self.inner.fsync(path)
        }
        fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
            self.inner.rename(from, to)
        }
        fn fsync_dir(&self, dir: &Path) -> io::Result<()> {
            if dir == self.dir {
                return Err(io::Error::from(io::ErrorKind::Unsupported));
            }
            self.inner.fsync_dir(dir)
        }
        fn remove(&self, path: &Path) -> io::Result<()> {
            self.inner.remove(path)
        }
        fn remove_dir_all(&self, path: &Path) -> io::Result<()> {
            self.inner.remove_dir_all(path)
        }
        fn lock(&self, path: &Path) -> io::Result<Box<dyn Send + Sync>> {
            self.inner.lock(path)
        }
        fn ubiquitous(&self, dir: &Path) -> bool {
            self.inner.ubiquitous(dir)
        }
    }

    #[test]
    fn every_recorded_crash_under_a_weak_data_dir_flush_converges_without_a_partial_migration() {
        let _quiet = quiet();
        let root = Path::new(ROOT);
        let base = image_of(|dir| fixture("with-device", dir));
        let inputs = legacy_inputs(&base);
        let clean = Arc::new(RecordingFs::from_image(root, &base, Recorder::default()));
        assert!(settle_on(&clean).is_ok());
        let reference = summary(&reopen_on(&clean));
        let mut checked = 0;
        for k in 0..clean.recorder.boundaries() + 4 {
            let recorder = Recorder::default();
            recorder.crash_at(k);
            let crashed = Arc::new(RecordingFs::from_image(root, &base, recorder));
            let weak = WeakDir {
                inner: crashed.clone(),
                dir: root.to_path_buf(),
            };
            if let Ok(mut store) = SyncStore::open(root, crashed.clone()) {
                let _ = settle(&mut store, root, &weak, &key_for_dev);
            }
            for variant in crashed.variants() {
                let at = format!("weak flush, crash at boundary {k}, {variant:?}");
                let image = crashed.image(variant);
                let relaunched =
                    Arc::new(RecordingFs::from_image(root, &image, Recorder::default()));
                match settle_on(&relaunched) {
                    Ok(_) => converged(&relaunched, &reference, &inputs, &at),
                    Err(OpenError::Damaged(_)) if variant == Variant::TornLast => {}
                    Err(problem) => panic!("{at}: {problem}"),
                }
                assert!(
                    reopen_on(&relaunched).head().id.generation <= 2,
                    "{at}: at most one migration"
                );
                checked += 1;
            }
        }
        assert!(checked >= 10, "{checked}");
    }

    fn summary(store: &SyncStore) -> Value {
        let head = store.head();
        let scopes: Map<String, Value> = head
            .scopes
            .iter()
            .map(|(name, s)| {
                (
                    name.clone(),
                    json!({
                        "records": s.records.keys().collect::<Vec<_>>(),
                        "base": s.base.keys().collect::<Vec<_>>(),
                        "journal": s.journal.as_ref().map(Vec::len),
                        "seq": s.seq,
                        "rebase": s.rebase.is_some(),
                    }),
                )
            })
            .collect();
        json!({
            "device": head.device,
            "enabled": head.enabled(),
            "profiles": head.doc.profiles.keys().collect::<Vec<_>>(),
            "mark": head.doc.extra.get("sessionMark"),
            "scopes": scopes,
        })
    }

    struct CutFs {
        left: AtomicI64,
    }

    impl CutFs {
        fn spend(&self) -> io::Result<()> {
            if self.left.fetch_sub(1, Ordering::SeqCst) <= 0 {
                return Err(io::Error::other("power cut"));
            }
            Ok(())
        }
    }

    impl Durable for CutFs {
        fn read(&self, path: &Path) -> io::Result<Option<Vec<u8>>> {
            RealFs.read(path)
        }
        fn list(&self, dir: &Path) -> io::Result<Vec<String>> {
            RealFs.list(dir)
        }
        fn exists(&self, path: &Path) -> bool {
            RealFs.exists(path)
        }
        fn create_dir(&self, path: &Path) -> io::Result<()> {
            self.spend()?;
            RealFs.create_dir(path)
        }
        fn write_tmp(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
            self.spend()?;
            RealFs.write_tmp(path, bytes)
        }
        fn fsync(&self, path: &Path) -> io::Result<()> {
            self.spend()?;
            RealFs.fsync(path)
        }
        fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
            self.spend()?;
            RealFs.rename(from, to)
        }
        fn fsync_dir(&self, dir: &Path) -> io::Result<()> {
            self.spend()?;
            RealFs.fsync_dir(dir)
        }
        fn remove(&self, path: &Path) -> io::Result<()> {
            self.spend()?;
            RealFs.remove(path)
        }
        fn remove_dir_all(&self, path: &Path) -> io::Result<()> {
            self.spend()?;
            RealFs.remove_dir_all(path)
        }
        fn lock(&self, path: &Path) -> io::Result<Box<dyn Send + Sync>> {
            RealFs.lock(path)
        }
        fn ubiquitous(&self, _dir: &Path) -> bool {
            false
        }
    }

    #[test]
    fn a_real_filesystem_cut_at_every_step_converges_on_relaunch() {
        let _quiet = quiet();
        let reference = {
            let dir = tempfile::tempdir().unwrap();
            fixture("with-device", dir.path());
            migrate(dir.path());
            summary(&reopen(dir.path()))
        };
        let mut cuts = 0;
        for k in 0.. {
            let dir = tempfile::tempdir().unwrap();
            fixture("with-device", dir.path());
            let cut = Arc::new(CutFs {
                left: AtomicI64::new(k),
            });
            let finished = SyncStore::open(dir.path(), cut.clone())
                .ok()
                .and_then(|mut store| {
                    settle(&mut store, dir.path(), cut.as_ref(), &key_for_dev).ok()
                })
                .is_some()
                && cut.left.load(Ordering::SeqCst) >= 0;
            if finished {
                break;
            }
            cuts += 1;
            assert!(
                matches!(migrate(dir.path()), Outcome::Migrated(_) | Outcome::Current),
                "cut at {k}"
            );
            assert_eq!(summary(&reopen(dir.path())), reference, "cut at {k}");
            assert_eq!(
                std::fs::read(dir.path().join(LEGACY_DOC)).unwrap(),
                stub_bytes()
            );
            assert!(legacy_names(dir.path()).is_empty());
        }
        assert!(cuts >= 10, "{cuts} cut points");
    }

    const ROOT: &str = "/w82-in-memory/data";

    fn image_of(build: impl FnOnce(&Path)) -> Image {
        let real = tempfile::tempdir().unwrap();
        build(real.path());
        let mut files = BTreeMap::new();
        let mut dirs = BTreeSet::new();
        let root = Path::new(ROOT);
        dirs.insert(root.to_path_buf());
        let mut stack = vec![real.path().to_path_buf()];
        while let Some(at) = stack.pop() {
            for entry in std::fs::read_dir(&at).unwrap() {
                let entry = entry.unwrap();
                let mapped = root.join(entry.path().strip_prefix(real.path()).unwrap());
                if entry.file_type().unwrap().is_dir() {
                    dirs.insert(mapped);
                    stack.push(entry.path());
                } else if !entry.file_name().to_string_lossy().ends_with("LOCK") {
                    files.insert(mapped, std::fs::read(entry.path()).unwrap());
                }
            }
        }
        Image { files, dirs }
    }

    fn settle_on(fs: &Arc<RecordingFs>) -> Result<Outcome, OpenError> {
        let durable: Arc<dyn Durable> = fs.clone();
        let mut store = SyncStore::open(Path::new(ROOT), durable)?;
        settle(&mut store, Path::new(ROOT), fs.as_ref(), &key_for_dev)
    }

    fn reopen_on(fs: &Arc<RecordingFs>) -> SyncStore {
        let durable: Arc<dyn Durable> = fs.clone();
        let mut store = SyncStore::open(Path::new(ROOT), durable).unwrap();
        if store.head().setup.is_some() {
            store.unlock(keys()).unwrap();
        }
        store
    }

    fn legacy_inputs(image: &Image) -> Vec<(String, Vec<u8>)> {
        image
            .files
            .iter()
            .filter(|(path, _)| path.parent() == Some(Path::new(ROOT)))
            .map(|(path, bytes)| {
                (
                    path.file_name().unwrap().to_string_lossy().into_owned(),
                    bytes.clone(),
                )
            })
            .filter(|(name, _)| {
                name == LEGACY_DOC
                    || name == LEGACY_STATE
                    || name == LEGACY_JOURNAL
                    || is_legacy_part(name)
            })
            .filter(|(name, bytes)| !(name == LEGACY_DOC && is_stub(bytes)))
            .collect()
    }

    fn converged(fs: &Arc<RecordingFs>, reference: &Value, inputs: &[(String, Vec<u8>)], at: &str) {
        let root = Path::new(ROOT);
        let store = reopen_on(fs);
        assert_eq!(&summary(&store), reference, "{at}");
        invariants::after_commit(store.head()).unwrap();
        let stub = inputs
            .iter()
            .any(|(name, bytes)| name == LEGACY_DOC && !bytes.iter().all(u8::is_ascii_whitespace))
            .then(stub_bytes);
        assert_eq!(fs.read(&root.join(LEGACY_DOC)).unwrap(), stub, "{at}");
        let left: Vec<String> = fs
            .list(root)
            .unwrap()
            .into_iter()
            .filter(|n| n == LEGACY_STATE || n == LEGACY_JOURNAL || is_legacy_part(n))
            .collect();
        assert!(left.is_empty(), "{at}: {left:?}");
        let aside = legacy_aside(root, store.head().id.generation);
        let kept: Vec<Vec<u8>> = fs
            .list(&aside)
            .unwrap()
            .into_iter()
            .filter_map(|name| fs.read(&aside.join(name)).ok().flatten())
            .collect();
        for (name, bytes) in inputs {
            assert!(kept.contains(bytes), "{at}: {name} is kept aside");
        }
        drop(store);
        let before = fs.recorder.log().len();
        assert_eq!(settle_on(fs), Ok(Outcome::Current), "{at}");
        let wrote: Vec<FsOp> = fs.recorder.log()[before..]
            .iter()
            .filter(|op| {
                matches!(
                    op,
                    FsOp::WriteTmp(_) | FsOp::Rename(..) | FsOp::Remove(_) | FsOp::RemoveDirAll(_)
                )
            })
            .cloned()
            .collect();
        assert!(
            wrote.is_empty(),
            "{at}: a settled launch writes nothing: {wrote:?}"
        );
    }

    fn recorded_crashes(base: Image) -> usize {
        let inputs = legacy_inputs(&base);
        let root = Path::new(ROOT);
        let clean = Arc::new(RecordingFs::from_image(root, &base, Recorder::default()));
        assert!(settle_on(&clean).is_ok());
        let total = clean.recorder.boundaries();
        let reference = summary(&reopen_on(&clean));
        let mut checked = 0;
        for k in 0..total {
            let recorder = Recorder::default();
            recorder.crash_at(k);
            let crashed = Arc::new(RecordingFs::from_image(root, &base, recorder));
            let _ = settle_on(&crashed);
            for variant in crashed.variants() {
                let at = format!("crash at boundary {k} of {total}, {variant:?}");
                let image = crashed.image(variant);
                let relaunched =
                    Arc::new(RecordingFs::from_image(root, &image, Recorder::default()));
                match settle_on(&relaunched) {
                    Ok(_) => converged(&relaunched, &reference, &inputs, &at),
                    Err(OpenError::Damaged(_)) if variant == Variant::TornLast => {
                        let all: Vec<&Vec<u8>> = image.files.values().collect();
                        for (name, bytes) in &inputs {
                            assert!(all.contains(&bytes), "{at}: {name} survives a torn rename");
                        }
                    }
                    Err(problem) => panic!("{at}: {problem}"),
                }
                checked += 1;
            }
            let recorder = Recorder::default();
            recorder.fail_at(k);
            let failing = Arc::new(RecordingFs::from_image(root, &base, recorder));
            let _ = settle_on(&failing);
            assert!(matches!(
                settle_on(&failing),
                Ok(Outcome::Migrated(_) | Outcome::Current)
            ));
            converged(
                &failing,
                &reference,
                &inputs,
                &format!("I/O failure at boundary {k}"),
            );
            checked += 1;
            for variant in failing.variants() {
                let at = format!("I/O failure at boundary {k}, retried, then a crash, {variant:?}");
                let image = failing.image(variant);
                let relaunched =
                    Arc::new(RecordingFs::from_image(root, &image, Recorder::default()));
                match settle_on(&relaunched) {
                    Ok(_) => converged(&relaunched, &reference, &inputs, &at),
                    Err(OpenError::Damaged(_)) if variant == Variant::TornLast => {}
                    Err(problem) => panic!("{at}: {problem}"),
                }
                checked += 1;
            }
        }
        checked
    }

    #[test]
    fn every_recorded_crash_and_failure_in_a_migration_converges() {
        let _quiet = quiet();
        for shape in [
            "with-device",
            "main-deviceless",
            "main-deviceless-local",
            "foreign-deviceless",
            "disabled",
        ] {
            let checked = recorded_crashes(image_of(|dir| fixture(shape, dir)));
            assert!(checked >= 10, "{shape}: {checked} relaunches");
        }
    }

    #[test]
    fn every_recorded_crash_and_failure_in_a_re_upgrade_converges() {
        let _quiet = quiet();
        let checked = recorded_crashes(image_of(|dir| {
            fixture("with-device", dir);
            migrate(dir);
            fixture("downgrade-turned-on", dir);
        }));
        assert!(checked >= 10, "{checked} relaunches");
    }

    #[test]
    fn leftover_journals_beside_a_missing_sync_json_move_only_once_their_copies_are_durable() {
        let _quiet = quiet();
        let from = Path::new(FIXTURES).join("with-device");
        let checked = recorded_crashes(image_of(|dir| {
            fixture("with-device", dir);
            migrate(dir);
            std::fs::remove_file(dir.join(LEGACY_DOC)).unwrap();
            for name in RealFs.list(&from).unwrap() {
                if is_legacy_part(&name) || name == LEGACY_STATE {
                    let mut bytes = std::fs::read(from.join(&name)).unwrap();
                    bytes.push(0x5a);
                    std::fs::write(dir.join(&name), bytes).unwrap();
                }
            }
        }));
        assert!(checked >= 10, "{checked} relaunches");
    }

    #[test]
    fn a_terabyte_legacy_state_pauses_sync_and_is_left_untouched() {
        let started = crate::telemetry::test_client::start(true);
        let take = || ardia_telemetry::counts::take(ardia_telemetry::consent_now().as_ref());
        take();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        let state = dir.path().join(LEGACY_STATE);
        crate::sparse_files::grow(&std::fs::File::create(&state).unwrap(), 1 << 40).unwrap();
        let doc = std::fs::read(dir.path().join(LEGACY_DOC)).unwrap();
        let before = identity(&state);
        let clock = std::time::Instant::now();
        let mut store = SyncStore::open(dir.path(), Arc::new(RealFs)).unwrap();
        let settled = settle(&mut store, dir.path(), &RealFs, &key_for_dev);
        assert!(matches!(settled, Err(OpenError::Damaged(_))), "{settled:?}");
        assert!(clock.elapsed() < std::time::Duration::from_secs(30));
        drop(store);
        assert_eq!(identity(&state), before, "the old state is left as it was");
        assert_eq!(std::fs::read(dir.path().join(LEGACY_DOC)).unwrap(), doc);
        assert!(
            !legacy_aside(dir.path(), 1).exists(),
            "nothing was moved aside"
        );
        assert!(deferred(&RealFs, dir.path()), "still waiting to move");
        let counted = take();
        assert_eq!(
            counted.get(MIGRATION_OVERSIZED).and_then(Value::as_u64),
            Some(1)
        );
        assert!(counted.get(MIGRATION_FAILURES).and_then(Value::as_u64) >= Some(1));
        let opened = open(dir.path(), Arc::new(RealFs), &key_for_dev);
        assert!(
            opened.is_err(),
            "opening again refuses the same way, without a crash"
        );
        drop(started);
    }

    #[test]
    fn a_legacy_journal_over_its_total_is_not_moved() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        for n in 4..9 {
            std::fs::File::create(dir.path().join(legacy_part(n)))
                .unwrap()
                .set_len(MAX_LEGACY_JOURNAL / 4)
                .unwrap();
        }
        assert!(oversized_legacy(&RealFs, dir.path()).is_some_and(|over| over.contains("journal")));
        let mut store = SyncStore::open(dir.path(), Arc::new(RealFs)).unwrap();
        let settled = settle(&mut store, dir.path(), &RealFs, &key_for_dev);
        assert!(settled.is_err(), "{settled:?}");
        assert!(deferred(&RealFs, dir.path()));
    }

    #[derive(Default)]
    struct Reads {
        log: parking_lot::Mutex<Vec<String>>,
    }

    impl Reads {
        fn note(
            &self,
            path: &Path,
            read: io::Result<Option<Vec<u8>>>,
        ) -> io::Result<Option<Vec<u8>>> {
            if let Ok(Some(_)) = &read {
                let name = path.file_name().unwrap().to_string_lossy();
                self.log.lock().push(format!("read {name}"));
            }
            read
        }

        fn journal_reads(&self) -> Vec<String> {
            self.log
                .lock()
                .iter()
                .filter_map(|entry| entry.strip_prefix("read "))
                .filter(|name| *name == LEGACY_JOURNAL || is_legacy_part(name))
                .map(str::to_owned)
                .collect()
        }
    }

    impl Durable for Reads {
        fn read(&self, path: &Path) -> io::Result<Option<Vec<u8>>> {
            self.note(path, RealFs.read(path))
        }
        fn read_regular(&self, path: &Path) -> io::Result<Option<Vec<u8>>> {
            self.note(path, RealFs.read_regular(path))
        }
        fn list(&self, dir: &Path) -> io::Result<Vec<String>> {
            RealFs.list(dir)
        }
        fn exists(&self, path: &Path) -> bool {
            RealFs.exists(path)
        }
        fn create_dir(&self, path: &Path) -> io::Result<()> {
            RealFs.create_dir(path)
        }
        fn write_tmp(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
            RealFs.write_tmp(path, bytes)
        }
        fn fsync(&self, path: &Path) -> io::Result<()> {
            RealFs.fsync(path)
        }
        fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
            RealFs.rename(from, to)
        }
        fn fsync_dir(&self, dir: &Path) -> io::Result<()> {
            RealFs.fsync_dir(dir)
        }
        fn remove(&self, path: &Path) -> io::Result<()> {
            RealFs.remove(path)
        }
        fn remove_dir_all(&self, path: &Path) -> io::Result<()> {
            RealFs.remove_dir_all(path)
        }
        fn lock(&self, path: &Path) -> io::Result<Box<dyn Send + Sync>> {
            RealFs.lock(path)
        }
        fn ubiquitous(&self, _dir: &Path) -> bool {
            false
        }
    }

    #[cfg(unix)]
    fn identity(path: &Path) -> (u64, u64, i64, i64) {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::metadata(path).unwrap();
        (meta.ino(), meta.len(), meta.mtime(), meta.mtime_nsec())
    }

    #[cfg(not(unix))]
    fn identity(path: &Path) -> (u64, u64, i64, i64) {
        let meta = std::fs::metadata(path).unwrap();
        let modified = meta
            .modified()
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap();
        (
            0,
            meta.len(),
            modified.as_secs() as i64,
            i64::from(modified.subsec_nanos()),
        )
    }

    fn terabyte_state(dir: &Path) {
        crate::sparse_files::grow(
            &std::fs::File::create(dir.join(LEGACY_STATE)).unwrap(),
            1 << 40,
        )
        .unwrap();
    }

    fn taken() -> Map<String, Value> {
        ardia_telemetry::counts::take(ardia_telemetry::consent_now().as_ref())
    }

    #[test]
    fn a_legacy_journal_over_its_total_is_refused_before_any_part_is_read() {
        let started = crate::telemetry::test_client::start(true);
        taken();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        for n in 4..9 {
            std::fs::File::create(dir.path().join(legacy_part(n)))
                .unwrap()
                .set_len(MAX_LEGACY_JOURNAL / 4)
                .unwrap();
        }
        let fs = Reads::default();
        let clock = std::time::Instant::now();
        let mut store = SyncStore::open(dir.path(), Arc::new(RealFs)).unwrap();
        let settled = settle(&mut store, dir.path(), &fs, &key_for_dev);
        assert!(matches!(settled, Err(OpenError::Damaged(_))), "{settled:?}");
        assert_eq!(fs.journal_reads(), Vec::<String>::new());
        assert!(clock.elapsed() < std::time::Duration::from_secs(30));
        assert_eq!(
            taken().get(MIGRATION_OVERSIZED).and_then(Value::as_u64),
            Some(1)
        );
        drop(started);
    }

    #[test]
    fn only_the_numbered_run_each_part_reads_counts_as_folded() {
        let unread = |files: &[(&str, &[u8])]| {
            let dir = tempfile::tempdir().unwrap();
            for (name, bytes) in files {
                std::fs::write(dir.path().join(name), bytes).unwrap();
            }
            unread_parts(&RealFs, dir.path()).unwrap()
        };
        let names = |list: &[&str]| list.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            unread(&[
                (LEGACY_STATE, b"s"),
                (LEGACY_JOURNAL, b"j"),
                ("sync-journal-0.nns", b"z"),
                ("sync-journal-1.nns", b"a"),
                ("sync-journal-2.nns", b"b"),
                ("sync-journal-4.nns", b"d"),
                ("sync-journal-01.nns", b"e"),
                ("sync-journal-4.nns.0123456789ab", b"f"),
                ("sync-legacy-0123456789ab.json", b"{}"),
            ]),
            names(&[
                "sync-journal-0.nns",
                "sync-journal-01.nns",
                "sync-journal-4.nns",
                "sync-journal-4.nns.0123456789ab",
            ])
        );
        assert!(unread(&[("sync-journal-1.nns", b"a"), ("sync-journal-2.nns", b"b")]).is_empty());
        assert_eq!(
            unread(&[("sync-journal-2.nns", b"b")]),
            names(&["sync-journal-2.nns"])
        );
        assert_eq!(
            unread(&[
                ("sync-journal-1.nns", b"a"),
                ("sync-journal-2.nns", b""),
                ("sync-journal-3.nns", b"c"),
                ("sync-journal-4.nns", b""),
            ]),
            names(&["sync-journal-3.nns"])
        );
    }

    #[test]
    fn the_legacy_journal_is_folded_one_part_at_a_time() {
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        let fs = Reads::default();
        each_part(&fs, dir.path(), &keys(), |_| {
            fs.log.lock().push("fold".to_owned());
        })
        .unwrap();
        let log = fs.log.lock().clone();
        assert_eq!(
            log,
            [
                "fold",
                "read sync-journal-1.nns",
                "fold",
                "read sync-journal-2.nns",
                "fold",
                "read sync-journal-3.nns",
                "fold",
            ]
        );
    }

    #[test]
    fn a_turned_off_legacy_setup_over_the_read_budget_moves_and_leaves_its_files_untouched() {
        let started = crate::telemetry::test_client::start(true);
        taken();
        let dir = tempfile::tempdir().unwrap();
        fixture("disabled", dir.path());
        terabyte_state(dir.path());
        let state = dir.path().join(LEGACY_STATE);
        let before = identity(&state);
        let doc = std::fs::read(dir.path().join(LEGACY_DOC)).unwrap();
        let mut store = SyncStore::open(dir.path(), Arc::new(RealFs)).unwrap();
        let settled = settle(&mut store, dir.path(), &RealFs, &key_for_dev);
        assert!(matches!(settled, Ok(Outcome::Migrated(_))), "{settled:?}");
        assert!(!store.head().doc.enabled);
        drop(store);
        assert_eq!(identity(&state), before, "the old state is left as it was");
        assert_eq!(std::fs::read(dir.path().join(LEGACY_DOC)).unwrap(), doc);
        assert!(
            !legacy_aside(dir.path(), 1).exists(),
            "nothing was copied aside"
        );
        assert_eq!(
            taken().get(MIGRATION_OVERSIZED).and_then(Value::as_u64),
            Some(1)
        );
        let opened = open(dir.path(), Arc::new(RealFs), &key_for_dev);
        assert!(opened.is_ok(), "the next launch opens too");
        drop(opened);
        assert!(!deferred(&RealFs, dir.path()));
        assert_eq!(identity(&state), before);
        drop(started);
    }

    #[test]
    fn stop_sync_turns_off_a_migration_stalled_by_an_oversized_legacy_state() {
        let started = crate::telemetry::test_client::start(true);
        taken();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        terabyte_state(dir.path());
        let state = dir.path().join(LEGACY_STATE);
        let before = identity(&state);
        let stalled = open(dir.path(), Arc::new(RealFs), &key_for_dev);
        assert!(stalled.is_err(), "the migration stalls");
        drop(stalled);
        let handle = shared(dir.path(), Arc::new(RealFs)).unwrap();
        let mut off = legacy_doc(&RealFs, dir.path()).unwrap();
        off.enabled = false;
        let stopped = stop_unmigrated(&handle, dir.path(), &RealFs, off, None);
        assert!(stopped.is_ok(), "{stopped:?}");
        drop(handle);
        assert_eq!(identity(&state), before, "the old state is left as it was");
        assert!(is_stub(
            &std::fs::read(dir.path().join(LEGACY_DOC)).unwrap()
        ));
        assert!(!deferred(&RealFs, dir.path()));
        let reopened = open(dir.path(), Arc::new(RealFs), &key_for_dev).unwrap();
        assert!(!reopened.lock().head().doc.enabled);
        assert!(forgets(&reopened.lock()).is_empty());
        drop(reopened);
        assert_eq!(identity(&state), before);
        let counted = taken();
        assert!(counted.get(MIGRATION_OVERSIZED).and_then(Value::as_u64) >= Some(1));
        assert_eq!(
            counted.get(LEGACY_KEYS_HELD).and_then(Value::as_u64),
            Some(1)
        );
        drop(started);
    }

    fn forgets(store: &SyncStore) -> Vec<String> {
        store
            .head()
            .effects
            .iter()
            .filter_map(|listed| match &listed.effect {
                Effect::ForgetKey { device } => Some(device.clone()),
                _ => None,
            })
            .collect()
    }

    fn stopped_with_a_terabyte_state(dir: &Path) -> StoreHandle {
        fixture("with-device", dir);
        terabyte_state(dir);
        assert!(open(dir, Arc::new(RealFs), &key_for_dev).is_err());
        let handle = shared(dir, Arc::new(RealFs)).unwrap();
        let mut off = legacy_doc(&RealFs, dir).unwrap();
        off.enabled = false;
        stop_unmigrated(&handle, dir, &RealFs, off, Some("/tmp/w120d-chain".into())).unwrap();
        handle
    }

    #[test]
    fn a_stop_that_leaves_old_files_in_place_keeps_their_key_after_a_later_launch_moves_them() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        let handle = stopped_with_a_terabyte_state(dir.path());
        {
            let store = handle.lock();
            assert!(!store.head().enabled());
            assert_eq!(forgets(&store), Vec::<String>::new(), "the key is kept");
            assert_eq!(held_keys(&RealFs, dir.path()), vec!["DEV".to_owned()]);
            assert!(store.head().effects.iter().any(
                |l| matches!(&l.effect, Effect::DeleteChain { device, .. } if device == "DEV")
            ));
        }
        drop(handle);
        let parts: Vec<String> = legacy_names(dir.path());
        assert!(
            parts.contains(&LEGACY_STATE.to_owned()) && parts.len() >= 4,
            "{parts:?}"
        );
        let again = open(dir.path(), Arc::new(RealFs), &key_for_dev).unwrap();
        assert!(
            forgets(&again.lock()).is_empty(),
            "a launch with the files still here keeps it"
        );
        assert_eq!(held_keys(&RealFs, dir.path()), vec!["DEV".to_owned()]);
        drop(again);
        assert_eq!(legacy_names(dir.path()), parts);
        std::fs::copy(
            Path::new(FIXTURES).join("with-device").join(LEGACY_STATE),
            dir.path().join(LEGACY_STATE),
        )
        .unwrap();
        assert_eq!(migrate(dir.path()), Outcome::Current);
        assert!(legacy_names(dir.path()).is_empty());
        let store = reopen(dir.path());
        assert!(
            forgets(&store).is_empty(),
            "the files a stop moved aside were never folded, so their key stays"
        );
        assert_eq!(held_keys(&RealFs, dir.path()), vec!["DEV".to_owned()]);
        assert!(!store.head().enabled());
        let aside = legacy_aside(dir.path(), store.head().id.generation);
        assert!(aside.join(LEGACY_STATE).exists());
        invariants::after_commit(store.head()).unwrap();
        drop(store);
        let id = reopen(dir.path()).head().id;
        assert_eq!(migrate(dir.path()), Outcome::Current);
        assert_eq!(
            reopen(dir.path()).head().id,
            id,
            "another launch changes nothing"
        );
    }

    #[test]
    fn an_edit_to_a_waiting_sync_json_keeps_every_entry_this_version_cant_read() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        let path = dir.path().join(LEGACY_DOC);
        let mut doc: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        doc["types"] = json!({ "history": false, "future": "a value from a newer build" });
        doc["profiles"]["broken"] = json!(5);
        std::fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
        let before = waiting_legacy_doc(&RealFs, dir.path()).unwrap();
        let mut after = before.clone();
        after.types.insert("tabs".into(), false);
        patch_legacy_doc(&RealFs, dir.path(), &before, &after).unwrap();
        let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            saved["types"]["history"],
            json!(false),
            "an unrelated setting survives"
        );
        assert_eq!(saved["types"]["future"], doc["types"]["future"]);
        assert_eq!(saved["types"]["tabs"], json!(false));
        assert_eq!(
            saved["profiles"], doc["profiles"],
            "every link survives, readable or not"
        );
        assert_eq!(saved["deviceId"], doc["deviceId"]);
        let read_back = waiting_legacy_doc(&RealFs, dir.path()).unwrap();
        assert_eq!(read_back.types.get("tabs"), Some(&false));
        assert_eq!(read_back.types.get("history"), Some(&false));
        assert!(matches!(
            plan(&RealFs, dir.path(), None, &key_for_dev),
            Ok(Plan::Locked)
        ));
    }

    #[test]
    fn a_marker_that_cant_be_read_is_an_error_when_the_head_doesnt_settle_it() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        std::fs::create_dir_all(store_root(dir.path()).join(MARKER)).unwrap();
        assert!(
            still_deferred(&RealFs, dir.path()).is_err(),
            "an unreadable marker isn't taken as 'not consumed'"
        );
        assert!(plan(&RealFs, dir.path(), None, &|_| None).is_err());
    }

    #[test]
    fn a_newer_legacy_document_does_not_allow_an_older_head_to_take_over() {
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        let path = dir.path().join(LEGACY_DOC);
        let mut doc: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        doc["v"] = json!(DOCUMENT_VERSION + 1);
        std::fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
        assert!(still_deferred(&RealFs, dir.path()).is_err());
        assert!(current_doc(&RealFs, dir.path()).is_err());
    }

    #[test]
    fn startup_leaves_malformed_legacy_bytes_and_the_initialized_head_intact() {
        let _quiet = quiet();
        let stub = stub_bytes();
        for malformed in [
            br#"{"v":"2"}"#.as_slice(),
            b"[",
            br#"{"v":2,"movedTo":false}"#,
            &stub[..stub.len() / 2],
        ] {
            let dir = tempfile::tempdir().unwrap();
            assert!(open(dir.path(), Arc::new(RealFs), &key_for_dev).is_ok());
            let current = store_root(dir.path()).join(super::super::codec::CURRENT);
            let head = std::fs::read(&current).unwrap();
            let legacy = dir.path().join(LEGACY_DOC);
            std::fs::write(&legacy, malformed).unwrap();

            assert!(open(dir.path(), Arc::new(RealFs), &key_for_dev).is_err());
            assert_eq!(std::fs::read(&legacy).unwrap(), malformed);
            assert_eq!(std::fs::read(&current).unwrap(), head);
        }
    }

    #[test]
    fn a_marker_with_a_malformed_input_never_authorizes_migration() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        let root = store_root(dir.path());
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join(MARKER),
            br#"{"v":1,"generation":1,"legacyInput":[]}"#,
        )
        .unwrap();
        assert!(plan(&RealFs, dir.path(), None, &key_for_dev).is_err());
        assert!(still_deferred(&RealFs, dir.path()).is_err());
    }

    #[test]
    fn omitted_and_null_legacy_types_can_migrate_with_defaults() {
        let _quiet = quiet();
        for types in [None, Some(Value::Null)] {
            let dir = tempfile::tempdir().unwrap();
            fixture("with-device", dir.path());
            let path = dir.path().join(LEGACY_DOC);
            let mut raw: Map<String, Value> =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            raw.shift_remove("types");
            if let Some(types) = types {
                raw.insert("types".into(), types);
            }
            std::fs::write(&path, serde_json::to_vec(&raw).unwrap()).unwrap();
            assert!(matches!(
                plan(&RealFs, dir.path(), None, &key_for_dev),
                Ok(Plan::Migrate(_))
            ));
        }
    }

    #[test]
    fn deferred_tab_closes_replay_only_this_writers_changes() {
        let with = |value| {
            let mut doc = SyncDoc::default();
            doc.extra.insert("tabCloses".into(), value);
            doc
        };
        let baseline = with(json!({"p:1":["sent", "old"]}));
        let local = with(json!({"p:1":["old", "mine"]}));
        let migrated = with(json!({"p:1":["sent", "old", "another writer"]}));
        assert_eq!(
            replay_tab_closes(&baseline, &local, &migrated).unwrap(),
            Some(json!({"p:1":["old", "another writer", "mine"]}))
        );
    }

    #[test]
    fn draining_the_last_deferred_tab_close_preserves_concurrent_additions() {
        let with = |queue| {
            let mut doc = SyncDoc::default();
            doc.extra.insert("tabCloses".into(), queue);
            doc
        };
        let baseline = with(json!({"p:1":["sent"]}));
        let local = SyncDoc::default();
        let migrated = with(json!({"p:1":["sent", "concurrent"], "p:2":["other"]}));
        assert_eq!(
            replay_tab_closes(&baseline, &local, &migrated).unwrap(),
            Some(json!({"p:1":["concurrent"], "p:2":["other"]}))
        );
        assert_eq!(
            replay_tab_closes(&baseline, &local, &baseline).unwrap(),
            None
        );

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(LEGACY_DOC);
        std::fs::write(&path, serde_json::to_vec(&migrated.to_value()).unwrap()).unwrap();
        patch_legacy_doc(&RealFs, dir.path(), &baseline, &local).unwrap();
        assert_eq!(
            waiting_legacy_doc(&RealFs, dir.path()).unwrap().extra["tabCloses"],
            json!({"p:1":["concurrent"], "p:2":["other"]})
        );
    }

    #[test]
    fn a_sync_json_that_cant_be_read_is_an_error_not_a_finished_migration() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        assert_eq!(still_deferred(&RealFs, dir.path()).ok(), Some(true));
        let path = dir.path().join(LEGACY_DOC);
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(still_deferred(&RealFs, dir.path()).is_err());
        assert!(!deferred(&RealFs, dir.path()));
    }

    #[test]
    fn an_explicit_discard_removes_the_old_files_and_only_then_forgets_their_key() {
        let started = crate::telemetry::test_client::start(true);
        taken();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        terabyte_state(dir.path());
        assert!(open(dir.path(), Arc::new(RealFs), &key_for_dev).is_err());
        let waiting = shared(dir.path(), Arc::new(RealFs)).unwrap();
        assert_eq!(
            discard_held_legacy(&waiting, dir.path(), &RealFs).unwrap(),
            None,
            "nothing is held before the stop"
        );
        assert!(deferred(&RealFs, dir.path()));
        assert!(RealFs.exists(&dir.path().join(LEGACY_STATE)));
        let mut off = legacy_doc(&RealFs, dir.path()).unwrap();
        off.enabled = false;
        stop_unmigrated(&waiting, dir.path(), &RealFs, off, None).unwrap();
        assert!(forgets(&waiting.lock()).is_empty());
        let discarded = discard_held_legacy(&waiting, dir.path(), &RealFs).unwrap();
        assert!(discarded.is_some());
        assert!(legacy_names(dir.path()).is_empty());
        {
            let store = waiting.lock();
            assert_eq!(forgets(&store), vec!["DEV".to_owned()]);
            assert!(held_keys(&RealFs, dir.path()).is_empty());
        }
        assert_eq!(
            discard_held_legacy(&waiting, dir.path(), &RealFs).unwrap(),
            None
        );
        drop(waiting);
        assert_eq!(
            taken().get(LEGACY_DISCARDS).and_then(Value::as_u64),
            Some(1)
        );
        assert!(!reopen(dir.path()).head().enabled());
        drop(started);
    }

    #[test]
    fn journal_parts_after_a_gap_stay_where_they_are_through_retirement_and_compaction() {
        let started = crate::telemetry::test_client::start(true);
        taken();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        let skipped = legacy_part(5);
        let original = std::fs::read(
            Path::new(FIXTURES)
                .join("replace-part")
                .join(legacy_part(4)),
        )
        .unwrap();
        std::fs::write(dir.path().join(&skipped), &original).unwrap();
        assert!(matches!(migrate(dir.path()), Outcome::Migrated(_)));
        assert_eq!(legacy_names(dir.path()), vec![skipped.clone()]);
        assert_eq!(std::fs::read(dir.path().join(&skipped)).unwrap(), original);
        let aside = legacy_aside(dir.path(), 1);
        for n in 1..4 {
            assert!(
                aside.join(legacy_part(n)).exists(),
                "part {n} is kept aside"
            );
        }
        assert!(!aside.join(&skipped).exists());
        assert!(
            !reopen(dir.path()).head().scopes[APP_SCOPE]
                .records
                .contains_key("pin:t:new"),
            "a part past the gap isn't read, as the old app never read it"
        );
        assert_eq!(
            taken().get(LEGACY_PARTS_LEFT).and_then(Value::as_u64),
            Some(1)
        );
        assert_eq!(migrate(dir.path()), Outcome::Current);
        let mut store = reopen(dir.path());
        let base = store.head().id;
        let compacted = store.compact(base).unwrap();
        assert!(compacted.generation > 1);
        drop(store);
        assert!(!aside.exists(), "the folded copies go with compaction");
        assert_eq!(legacy_names(dir.path()), vec![skipped.clone()]);
        assert_eq!(std::fs::read(dir.path().join(&skipped)).unwrap(), original);
        assert_eq!(migrate(dir.path()), Outcome::Current);
        assert_eq!(std::fs::read(dir.path().join(&skipped)).unwrap(), original);
        drop(started);
    }

    fn part_after_a_gap(dir: &Path) -> String {
        let skipped = legacy_part(5);
        std::fs::copy(
            Path::new(FIXTURES)
                .join("replace-part")
                .join(legacy_part(4)),
            dir.join(&skipped),
        )
        .unwrap();
        skipped
    }

    fn turned_off(dir: &Path) -> SyncDoc {
        let mut off = legacy_doc(&RealFs, dir).unwrap();
        off.enabled = false;
        off
    }

    fn discard(dir: &Path) -> Option<HeadId> {
        let handle = shared(dir, Arc::new(RealFs)).unwrap();
        discard_held_legacy(&handle, dir, &RealFs).unwrap()
    }

    #[test]
    fn stopping_before_the_move_keeps_the_key_while_a_part_after_a_gap_stays_in_place() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        let skipped = part_after_a_gap(dir.path());
        let handle = shared(dir.path(), Arc::new(RealFs)).unwrap();
        stop_unmigrated(&handle, dir.path(), &RealFs, turned_off(dir.path()), None).unwrap();
        assert_eq!(legacy_names(dir.path()), vec![skipped]);
        assert!(
            forgets(&handle.lock()).is_empty(),
            "the part after the gap is still sealed with this key"
        );
        assert_eq!(held_keys(&RealFs, dir.path()), vec!["DEV".to_owned()]);
        drop(handle);
        assert_eq!(migrate(dir.path()), Outcome::Current);
        assert!(forgets(&reopen(dir.path())).is_empty());
        assert_eq!(held_keys(&RealFs, dir.path()), vec!["DEV".to_owned()]);
        assert!(discard(dir.path()).is_some());
        assert!(legacy_names(dir.path()).is_empty());
        assert_eq!(forgets(&reopen(dir.path())), vec!["DEV".to_owned()]);
        assert!(held_keys(&RealFs, dir.path()).is_empty());
    }

    #[test]
    fn stopping_after_the_move_keeps_the_key_while_a_part_after_a_gap_stays_in_place() {
        let started = crate::telemetry::test_client::start(true);
        taken();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        let skipped = part_after_a_gap(dir.path());
        assert!(matches!(migrate(dir.path()), Outcome::Migrated(_)));
        let mut store = reopen(dir.path());
        let base = store.head().id;
        store
            .stop(base, SyncDoc::default(), Some("/tmp/w120e-chain".into()))
            .unwrap();
        assert!(
            forgets(&store).is_empty(),
            "the part after the gap is still sealed with this key"
        );
        assert!(
            store.head().effects.iter().any(
                |l| matches!(&l.effect, Effect::DeleteChain { device, .. } if device == "DEV")
            )
        );
        assert_eq!(held_keys(&RealFs, dir.path()), vec!["DEV".to_owned()]);
        drop(store);
        assert_eq!(
            taken().get(LEGACY_KEYS_HELD).and_then(Value::as_u64),
            Some(1)
        );
        assert_eq!(migrate(dir.path()), Outcome::Current);
        assert!(forgets(&reopen(dir.path())).is_empty());
        assert_eq!(legacy_names(dir.path()), vec![skipped]);
        assert!(discard(dir.path()).is_some());
        assert_eq!(forgets(&reopen(dir.path())), vec!["DEV".to_owned()]);
        drop(started);
    }

    #[test]
    fn a_stop_with_nothing_sealed_left_forgets_the_key_with_the_stop() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        assert!(matches!(migrate(dir.path()), Outcome::Migrated(_)));
        let mut store = reopen(dir.path());
        let base = store.head().id;
        store.stop(base, SyncDoc::default(), None).unwrap();
        assert_eq!(forgets(&store), vec!["DEV".to_owned()]);
        assert!(held_keys(&RealFs, dir.path()).is_empty());
    }

    fn older_retirement_past_an_empty_part(dir: &Path) -> (PathBuf, Vec<u8>) {
        fixture("with-device", dir);
        std::fs::write(dir.join(legacy_part(2)), b"").unwrap();
        let unread = std::fs::read(dir.join(legacy_part(3))).unwrap();
        assert!(matches!(migrate(dir), Outcome::Migrated(_)));
        assert_eq!(legacy_names(dir), vec![legacy_part(3)]);
        let aside = legacy_aside(dir, 1);
        assert!(aside.join(legacy_part(1)).exists());
        std::fs::rename(dir.join(legacy_part(3)), aside.join(legacy_part(3))).unwrap();
        (aside, unread)
    }

    #[test]
    fn compaction_keeps_an_older_copy_whose_part_after_an_empty_part_was_never_read() {
        let started = crate::telemetry::test_client::start(true);
        taken();
        let dir = tempfile::tempdir().unwrap();
        let (aside, unread) = older_retirement_past_an_empty_part(dir.path());
        let mut store = reopen(dir.path());
        let base = store.head().id;
        assert!(store.compact(base).unwrap().generation > 1);
        drop(store);
        assert!(
            std::fs::read(aside.join(legacy_part(3))).ok() == Some(unread),
            "the only copy of the unread part stays"
        );
        assert_eq!(
            taken().get(LEGACY_PARTS_LEFT).and_then(Value::as_u64),
            Some(1),
            "a part after an empty part isn't read"
        );
        drop(started);
    }

    #[test]
    fn a_kept_copy_with_an_unread_part_holds_the_key_until_it_is_discarded() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        let (aside, _) = older_retirement_past_an_empty_part(dir.path());
        let mut store = reopen(dir.path());
        let base = store.head().id;
        store.stop(base, SyncDoc::default(), None).unwrap();
        assert!(forgets(&store).is_empty());
        drop(store);
        assert_eq!(held_keys(&RealFs, dir.path()), vec!["DEV".to_owned()]);
        assert_eq!(migrate(dir.path()), Outcome::Current);
        assert!(forgets(&reopen(dir.path())).is_empty());
        assert!(discard(dir.path()).is_some());
        assert!(!aside.join(legacy_part(3)).exists());
        let mut store = reopen(dir.path());
        assert_eq!(forgets(&store), vec!["DEV".to_owned()]);
        let base = store.head().id;
        store.compact(base).unwrap();
        drop(store);
        assert!(!aside.exists(), "a copy holding only read parts goes");
    }

    #[derive(Default)]
    struct Chains {
        reachable: std::sync::atomic::AtomicBool,
        ran: parking_lot::Mutex<Vec<Effect>>,
    }

    impl super::super::effects::Outside for Chains {
        fn quitting(&self) -> bool {
            false
        }

        fn run(&self, effect: &Effect, _at_launch: bool) -> super::super::effects::EffectOutcome {
            use super::super::effects::EffectOutcome;
            self.ran.lock().push(effect.clone());
            let waits = matches!(effect, Effect::DeleteChain { .. })
                && !self.reachable.load(std::sync::atomic::Ordering::SeqCst);
            if waits {
                EffectOutcome::Later
            } else {
                EffectOutcome::Done
            }
        }
    }

    #[test]
    fn deleting_sync_data_keeps_the_key_until_the_chain_is_deleted() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        for name in legacy_names(dir.path()) {
            std::fs::remove_file(dir.path().join(name)).unwrap();
        }
        let handle = shared(dir.path(), Arc::new(RealFs)).unwrap();
        stop_unmigrated(
            &handle,
            dir.path(),
            &RealFs,
            turned_off(dir.path()),
            Some("/tmp/w120e-unreachable-chain".into()),
        )
        .unwrap();
        assert!(legacy_names(dir.path()).is_empty());
        assert_eq!(forgets(&handle.lock()), vec!["DEV".to_owned()]);
        let away = Chains::default();
        handle.lock().run_effects(&away, false);
        assert!(
            !away
                .ran
                .lock()
                .iter()
                .any(|effect| matches!(effect, Effect::ForgetKey { .. })),
            "{:?}",
            away.ran.lock()
        );
        handle.lock().flush_acks().unwrap();
        drop(handle);
        let mut store = reopen(dir.path());
        let away = Chains::default();
        store.run_effects(&away, true);
        assert_eq!(
            *away.ran.lock(),
            vec![Effect::DeleteChain {
                folder: "/tmp/w120e-unreachable-chain".into(),
                device: "DEV".into(),
            }]
        );
        let back = Chains::default();
        back.reachable
            .store(true, std::sync::atomic::Ordering::SeqCst);
        store.run_effects(&back, true);
        assert_eq!(
            *back.ran.lock(),
            vec![
                Effect::DeleteChain {
                    folder: "/tmp/w120e-unreachable-chain".into(),
                    device: "DEV".into(),
                },
                Effect::ForgetKey {
                    device: "DEV".into()
                },
            ]
        );
    }

    fn forget_listed(store: &mut SyncStore, device: &str) {
        let head = store.head();
        let base = head.id;
        let setup = head.setup.clone();
        store
            .commit(
                base,
                Txn {
                    setup,
                    effects: vec![Effect::ForgetKey {
                        device: device.to_owned(),
                    }],
                    ..Txn::default()
                },
            )
            .unwrap();
    }

    fn forgot(outside: &Chains) -> bool {
        outside
            .ran
            .lock()
            .iter()
            .any(|effect| matches!(effect, Effect::ForgetKey { .. }))
    }

    #[test]
    fn a_listed_forget_for_a_held_key_waits_until_the_hold_is_gone() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        migrate(dir.path());
        let mut store = reopen(dir.path());
        hold_key(&RealFs, dir.path(), "DEV").unwrap();
        std::fs::copy(
            Path::new(FIXTURES).join("with-device").join(LEGACY_STATE),
            dir.path().join(LEGACY_STATE),
        )
        .unwrap();
        forget_listed(&mut store, "DEV");
        let held = Chains::default();
        store.run_effects(&held, false);
        assert!(
            !forgot(&held),
            "a key still sealing old files was forgotten: {:?}",
            held.ran.lock()
        );
        assert_eq!(forgets(&store), vec!["DEV".to_owned()], "it stays listed");
        std::fs::remove_file(dir.path().join(LEGACY_STATE)).unwrap();
        std::fs::remove_file(store_root(dir.path()).join(KEYS_HELD)).unwrap();
        let free = Chains::default();
        store.run_effects(&free, false);
        assert!(forgot(&free), "once nothing holds it, the key goes");
    }

    #[cfg(unix)]
    #[test]
    fn discarding_never_follows_a_linked_legacy_copy() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        migrate(dir.path());
        let elsewhere = tempfile::tempdir().unwrap();
        let theirs = elsewhere.path().join(legacy_part(3));
        std::fs::write(&theirs, b"not ours").unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), legacy_aside(dir.path(), 7)).unwrap();
        hold_key(&RealFs, dir.path(), "DEV").unwrap();
        let handle = shared(dir.path(), Arc::new(RealFs)).unwrap();
        let _ = discard_held_legacy(&handle, dir.path(), &RealFs);
        assert!(
            theirs.exists(),
            "a file behind a linked legacy copy was removed"
        );
        assert_eq!(
            std::fs::read(&theirs).unwrap(),
            b"not ours",
            "a file behind a linked legacy copy was removed"
        );
    }

    #[test]
    fn stopping_a_deferred_migration_keeps_the_key_for_the_changes_it_archived() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        let handle = shared(dir.path(), Arc::new(RealFs)).unwrap();
        stop_unmigrated(&handle, dir.path(), &RealFs, turned_off(dir.path()), None).unwrap();
        assert!(
            legacy_names(dir.path()).is_empty(),
            "the stop archived the old files without folding them"
        );
        assert!(
            forgets(&handle.lock()).is_empty(),
            "the key was let go while the archive is the only copy of unpublished changes"
        );
        assert_eq!(held_keys(&RealFs, dir.path()), vec!["DEV".to_owned()]);
        let outside = Chains::default();
        handle.lock().run_effects(&outside, false);
        assert!(!forgot(&outside));
        discard_held_legacy(&handle, dir.path(), &RealFs).unwrap();
        assert_eq!(
            forgets(&handle.lock()),
            vec!["DEV".to_owned()],
            "an explicit discard is what lets the key go"
        );
    }

    #[test]
    fn files_a_wrong_phrase_could_not_open_stay_unread_and_survive_compaction() {
        let _quiet = quiet();
        let dir = tempfile::tempdir().unwrap();
        fixture("with-device", dir.path());
        let wrong = Arc::new(SyncKeys::new(&[1u8; 32]));
        let other = move |_: &str| Some(wrong.clone());
        let mut store = SyncStore::open(dir.path(), Arc::new(RealFs)).unwrap();
        assert_eq!(
            settle(&mut store, dir.path(), &RealFs, &other).unwrap(),
            Outcome::Migrated(Checkpoint::Discarded),
            "a phrase that opens none of the old files"
        );
        let aside = legacy_aside(dir.path(), store.head().id.generation);
        assert!(aside.join(LEGACY_STATE).exists());
        let folded = folded_in(&RealFs, &aside).unwrap_or_default();
        assert!(
            folded.is_empty(),
            "files that couldn't be decrypted were listed as folded: {folded:?}"
        );
        assert!(holds_unread_parts(&RealFs, &aside));
        assert!(sealed_legacy_left(&RealFs, dir.path()));
        let base = store.head().id;
        store.compact(base).unwrap();
        drop(store);
        assert!(
            aside.join(LEGACY_STATE).exists(),
            "compaction deleted the only ciphertext"
        );
    }
}
