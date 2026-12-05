use std::path::{Path, PathBuf};
use std::sync::Arc;

use ardia_state::actions::Action;
use ardia_state::ids::IdGen;
use ardia_state::persistence::session::{LoadOptions, SessionData};
use ardia_state::sync_engine::sync_core::{SyncKeys, vault as core_vault};
use ardia_state::{BrowserState, BrowserStore, ProfileId};
use ardia_ui::sync_api::{PhraseProblem, SyncState};
use serde_json::Value;

use super::adapters::DeviceDetails;
use super::keys::FileKeyStore;
use super::vault::{PlainFolders, Vault};
use super::{SyncEngine, TurnOnError};

struct Mac {
    engine: Arc<SyncEngine>,
    store: Arc<BrowserStore>,
    _data: tempfile::TempDir,
    _quiet: Option<ardia_telemetry::counts::CountingNothing>,
}

fn store(launch: &str) -> Arc<BrowserStore> {
    Arc::new(BrowserStore::in_memory(
        BrowserState::from_session(
            SessionData::fresh(LoadOptions::default()),
            1_795_000_000_000,
        ),
        IdGen::with_launch(launch),
    ))
}

fn mac(name: &str) -> Mac {
    let quiet = crate::telemetry::test_client::quiet_unless_counting();
    let data = tempfile::tempdir().unwrap();
    let store = store(name);
    let engine = SyncEngine::with_parts(
        data.path(),
        true,
        store.clone(),
        None,
        Box::new(FileKeyStore::new(data.path())),
        Arc::new(PlainFolders),
        name.to_owned(),
        DeviceDetails {
            version: Some("0.3.0".into()),
            os: Some("macOS 26.1".into()),
        },
    );
    engine.prepare();
    Mac {
        engine,
        store,
        _data: data,
        _quiet: quiet,
    }
}

fn reopen(data: &Path, store: Arc<BrowserStore>, name: &str) -> Arc<SyncEngine> {
    let engine = SyncEngine::with_parts(
        data,
        true,
        store,
        None,
        Box::new(FileKeyStore::new(data)),
        Arc::new(PlainFolders),
        name.to_owned(),
        DeviceDetails::default(),
    );
    engine.prepare();
    engine
}

fn cycle(macs: &[&Mac]) {
    for mac in macs {
        mac.engine.run_cycle_now(false, false);
    }
}

fn folder_files(folder: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![folder.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                out.push(path);
            }
        }
    }
    out
}

fn add_tab(mac: &Mac, url: &str) -> ardia_state::TabId {
    let outcome = mac
        .store
        .dispatch(Action::OpenWindow {
            kind: ardia_state::windows::WindowKind::Main,
            profile: Some(ProfileId::new("default")),
            url: Some(url.to_owned()),
            frame: None,
        })
        .unwrap();
    let window = outcome.window.unwrap();
    let state = mac.store.snapshot();
    state.windows[&window].tab_ids.first().cloned().unwrap()
}

#[test]
#[cfg(windows)]
fn turning_sync_on_stays_refused_on_windows_until_its_phrase_can_be_shown() {
    let folder = tempfile::tempdir().unwrap();
    let a = mac("Windows PC");
    assert_eq!(
        a.engine.turn_on(&folder.path().to_string_lossy()),
        Err(super::TurnOnError::Folder(
            super::SYNC_FOLDERS_UNSUPPORTED.to_owned()
        ))
    );
    assert!(!a.engine.enabled());
    assert!(a.engine.recovery_words().is_none());
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);
}

#[test]
#[cfg(unix)]
fn two_macs_pair_through_a_temporary_folder_and_send_a_tab() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().to_string_lossy().into_owned();
    let a = mac("Ann’s MacBook Pro");
    let b = mac("Office Mac mini");

    a.engine.turn_on(&path).unwrap();
    assert_eq!(a.engine.published().status.state, SyncState::Starting);
    cycle(&[&a]);
    assert_eq!(a.engine.published().status.state, SyncState::Updated);
    let words = a.engine.recovery_words().unwrap();
    assert_eq!(words.len(), 24);

    let stranger = ardia_state::sync_engine::sync_core::phrase::phrase(&[5u8; 32]);
    assert_eq!(
        b.engine.enter_phrase(&path, &stranger),
        Err(PhraseProblem::Mismatch)
    );
    let swapped = (1..words.len())
        .map(|other| {
            let mut swapped = words.clone();
            swapped.swap(0, other);
            swapped.join(" ")
        })
        .find(|swapped| {
            matches!(
                ardia_state::sync_engine::sync_core::phrase::entropy(swapped),
                Err(ardia_state::sync_engine::sync_core::PhraseError::Checksum)
            )
        })
        .expect("a swap of two words that breaks the checksum");
    assert_eq!(
        b.engine.enter_phrase(&path, &swapped),
        Err(PhraseProblem::Checksum)
    );
    assert_eq!(
        b.engine.enter_phrase(&path, &words[..23].join(" ")),
        Err(PhraseProblem::WordCount(23))
    );
    let mut unknown = words.clone();
    unknown[3] = "qqqqzz".into();
    assert_eq!(
        b.engine.enter_phrase(&path, &unknown.join(" ")),
        Err(PhraseProblem::UnknownWord("qqqqzz".into()))
    );
    let empty = tempfile::tempdir().unwrap();
    assert_eq!(
        b.engine
            .enter_phrase(&empty.path().to_string_lossy(), &words.join(" ")),
        Err(PhraseProblem::NoData)
    );
    let numbered: String = words
        .iter()
        .enumerate()
        .map(|(i, w)| format!("{}. {}\n", i + 1, w.to_uppercase()))
        .collect();
    b.engine.enter_phrase(&path, &numbered).unwrap();
    assert!(b.engine.published().joining);

    cycle(&[&b, &a, &b, &a]);
    let a_view = a.engine.published();
    let b_view = b.engine.published();
    assert!(!b_view.joining);
    assert_eq!(a_view.view.devices.len(), 2, "{:?}", a_view.view.devices);
    assert_eq!(b_view.view.devices.len(), 2);
    assert!(a_view.view.devices[0].current && a_view.view.devices[0].name == "Ann’s MacBook Pro");
    assert_eq!(a_view.view.devices[1].version.as_deref(), Some("0.3.0"));
    let a_link = a
        .engine
        .doc
        .lock()
        .profiles
        .get("default")
        .cloned()
        .unwrap();
    let b_link = b
        .engine
        .doc
        .lock()
        .profiles
        .get("default")
        .cloned()
        .unwrap();
    assert_eq!(a_link.sync_id, b_link.sync_id);

    let default = ProfileId::new("default");
    let b_id = b_view.device_id.unwrap();
    let targets = a_view
        .view
        .send_targets
        .get(&default)
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        targets.iter().map(|t| t.id.clone()).collect::<Vec<_>>(),
        vec![b_id.clone()]
    );
    assert_eq!(targets[0].name, "Office Mac mini");

    let tab = add_tab(&a, "https://example.com/sent");
    assert!(a.engine.send_tab(&tab, &b_id));
    let before = b.store.snapshot().tabs.len();
    cycle(&[&a, &b]);
    let after = b.store.snapshot();
    assert_eq!(after.tabs.len(), before + 1);
    assert!(
        after
            .tabs
            .values()
            .any(|t| t.url == "https://example.com/sent")
    );
    cycle(&[&b, &a, &b]);
    assert_eq!(
        b.store.snapshot().tabs.len(),
        before + 1,
        "a sent tab opens once"
    );

    let vault = Vault::new(
        folder.path(),
        Arc::new(SyncKeys::new(
            &ardia_state::sync_engine::sync_core::phrase::entropy(&words.join(" ")).unwrap()[..],
        )),
        Arc::new(PlainFolders),
    );
    assert!(vault.chain_exists());
    for file in folder_files(folder.path()) {
        let bytes = std::fs::read(&file).unwrap();
        assert_eq!(&bytes[..4], b"NNS1", "{file:?}");
        assert_eq!((bytes.len() - 4 - 12 - 16) % 1024, 0);
        let text = String::from_utf8_lossy(&bytes);
        for secret in [
            "example.com",
            "Ann’s MacBook Pro",
            "Office Mac mini",
            "default",
        ] {
            assert!(!text.contains(secret), "{secret} in {file:?}");
        }
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            matches!(core_vault::classify(&name), core_vault::Name::File(_)),
            "{name}"
        );
    }

    b.engine.stop(false);
    assert_eq!(b.engine.published().status.state, SyncState::Off);
    assert!(!b.engine.enabled());
    cycle(&[&a]);
    assert_eq!(a.engine.published().view.devices.len(), 1);

    a.engine.stop(true);
    assert!(!vault.chain_exists());
}

#[test]
#[cfg(unix)]
fn a_restart_keeps_the_synced_state_and_a_missing_key_locks() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().to_string_lossy().into_owned();
    let a = mac("Mac A");
    a.engine.turn_on(&path).unwrap();
    cycle(&[&a, &a]);
    let records = a
        .engine
        .inner
        .lock()
        .scopes
        .get("app")
        .map(|s| s.records.clone())
        .unwrap();
    assert!(records.keys().any(|k| k.starts_with("dev:")));
    a.engine.shutdown();
    let again = reopen(a._data.path(), a.store.clone(), "Mac A");
    let loaded = again
        .inner
        .lock()
        .scopes
        .get("app")
        .map(|s| s.records.clone())
        .unwrap();
    assert_eq!(loaded, records);
    assert_eq!(again.published().status.state, SyncState::Starting);
    let device = again.doc.lock().device_id.clone().unwrap();
    std::fs::remove_file(a._data.path().join(format!("sync-key-{device}"))).unwrap();
    let locked = reopen(a._data.path(), a.store.clone(), "Mac A");
    assert_eq!(locked.published().status.state, SyncState::Locked);
    assert_eq!(
        locked.published().status.error.as_deref(),
        Some("Enter your recovery phrase to keep syncing on this Mac.")
    );
}

fn counted(field: &str) -> u64 {
    ardia_telemetry::counts::take(ardia_telemetry::consent_now().as_ref())
        .get(field)
        .and_then(Value::as_u64)
        .unwrap_or(0)
}

fn chain_of(mac: &Mac, folder: &Path) -> PathBuf {
    let words = mac.engine.recovery_words().unwrap();
    let keys = SyncKeys::new(
        &ardia_state::sync_engine::sync_core::phrase::entropy(&words.join(" ")).unwrap()[..],
    );
    folder.join(keys.chain_tag())
}

#[test]
#[cfg(unix)]
fn a_missing_chain_keeps_the_setup_and_carries_on_once_it_is_back() {
    let started = crate::telemetry::test_client::start(true);
    counted("sync_chain_missing_cycles");
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().to_string_lossy().into_owned();
    let a = mac("A");
    let b = mac("B");
    a.engine.turn_on(&path).unwrap();
    cycle(&[&a]);
    b.engine
        .enter_phrase(&path, &a.engine.recovery_words().unwrap().join(" "))
        .unwrap();
    cycle(&[&b, &a, &b]);
    let chain = chain_of(&b, folder.path());
    let aside = folder.path().join("aside");
    std::fs::rename(&chain, &aside).unwrap();
    let words = b.engine.recovery_words();
    cycle(&[&b, &b]);
    let view = b.engine.published();
    assert_eq!(view.status.state, SyncState::Stalled);
    assert_eq!(
        view.status.error.as_deref(),
        Some(
            "This device is out of sync. Sync may have been reset from another device, or the sync folder hasn’t finished syncing. Everything on this Mac is kept, and sync carries on once its data is back. To set sync up again, choose Stop Syncing."
        )
    );
    assert!(view.enabled, "the setup stays");
    assert!(view.view.data_missing);
    assert_eq!(b.engine.recovery_words(), words, "the key stays");
    assert_eq!(view.view.devices.len(), 2, "the replica stays");
    assert!(!chain.exists(), "a cycle never makes the chain again");
    assert_eq!(
        counted("sync_chain_missing_cycles"),
        1,
        "one stretch counts once"
    );
    b.engine.shutdown();
    let again = reopen(b._data.path(), b.store.clone(), "B");
    again.run_cycle_now(false, false);
    assert_eq!(
        counted("sync_chain_missing_cycles"),
        0,
        "a relaunch doesn't repeat it"
    );
    std::fs::rename(&aside, &chain).unwrap();
    again.run_cycle_now(false, false);
    let view = again.published();
    assert_eq!(view.status.state, SyncState::Updated);
    assert!(!view.view.data_missing);
    assert_eq!(counted("sync_chain_returns"), 1);
    drop(started);
}

#[test]
#[cfg(unix)]
fn a_write_into_a_missing_chain_fails_and_never_makes_it_again() {
    let folder = tempfile::tempdir().unwrap();
    let keys = Arc::new(SyncKeys::new(&[7u8; 32]));
    let vault = Vault::new(folder.path(), keys, Arc::new(PlainFolders));
    vault.create_chain().unwrap();
    use ardia_state::sync_engine::{Transport, TransportError};
    vault.write("app", "{}").unwrap();
    std::fs::remove_dir_all(vault.chain_path()).unwrap();
    assert_eq!(
        vault.write("app", "{}").err(),
        Some(TransportError::ChainMissing)
    );
    assert!(!vault.chain_exists());
    assert_eq!(
        vault.read("app", &[]).err(),
        Some(TransportError::ChainMissing),
        "a read reports the missing chain instead of an empty folder"
    );
}

#[cfg(windows)]
#[test]
fn deleting_a_chain_clears_a_write_that_was_interrupted_while_staging() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("Ardia Sync");
    let keys = Arc::new(SyncKeys::new(&[11u8; 32][..]));
    let scope = folder
        .join(keys.chain_tag())
        .join(keys.scope_tag("bookmarks"));
    std::fs::create_dir_all(&scope).unwrap();
    let record = keys.scope_tag("record");
    std::fs::write(scope.join(core_vault::file_name(&record)), b"sealed").unwrap();
    std::fs::write(
        scope.join(format!(".replace-{}", uuid::Uuid::new_v4().simple())),
        b"half written",
    )
    .unwrap();
    let chain = folder.join(keys.chain_tag());
    let vault = super::vault::Vault::new(&folder, keys, Arc::new(super::vault::PlainFolders));
    vault.delete_chain().unwrap();
    assert!(!chain.exists());
}

#[cfg(windows)]
#[test]
fn a_vanished_windows_vault_root_is_an_error_not_an_empty_vault() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("unplugged-drive");
    let keys = Arc::new(SyncKeys::new(&[13u8; 32][..]));
    let vault = super::vault::Vault::new(&folder, keys, Arc::new(super::vault::PlainFolders));
    let state = vault.local_chain_state();
    assert_eq!(
        state.as_ref().err().map(std::io::Error::kind),
        Some(std::io::ErrorKind::NotFound),
        "{state:?}"
    );
    assert!(!vault.chain_exists());
    assert_eq!(vault.status(), super::vault::ChainStatus::Unavailable);
    std::fs::create_dir_all(&folder).unwrap();
    assert!(matches!(vault.local_chain_state(), Ok(false)));
}

#[cfg(windows)]
#[test]
fn a_chain_windows_cannot_open_is_unavailable_not_missing() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("Ardia Sync");
    let keys = Arc::new(SyncKeys::new(&[9u8; 32][..]));
    let chain = folder.join(keys.chain_tag());
    std::fs::create_dir_all(&chain).unwrap();
    let vault = super::vault::Vault::new(&folder, keys, Arc::new(super::vault::PlainFolders));
    assert_eq!(vault.status(), super::vault::ChainStatus::Ok);
    let denied = std::process::Command::new("icacls")
        .arg(&chain)
        .args(["/deny", "*S-1-1-0:(RX)"])
        .status()
        .unwrap();
    assert!(denied.success());
    let status = vault.status();
    let exists = vault.chain_exists();
    let state = vault.local_chain_state();
    let _ = std::process::Command::new("icacls")
        .arg(&chain)
        .args(["/remove:d", "*S-1-1-0"])
        .status();
    assert_eq!(status, super::vault::ChainStatus::Unavailable);
    assert!(exists);
    assert!(state.is_err());
    std::fs::remove_dir(&chain).unwrap();
    assert_eq!(vault.status(), super::vault::ChainStatus::Missing);
}

#[cfg(windows)]
#[test]
fn making_a_new_sync_folder_on_windows_places_its_chain_and_refuses_a_second() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("Ardia Sync");
    let keys = Arc::new(SyncKeys::new(&[7u8; 32][..]));
    let tag = keys.chain_tag().to_owned();
    let vault = super::vault::Vault::new(&folder, keys, Arc::new(super::vault::PlainFolders));
    vault.create_chain_in_new_folder().unwrap();
    assert!(folder.join(&tag).is_dir());
    let leftovers: Vec<_> = std::fs::read_dir(root.path())
        .unwrap()
        .filter_map(|entry| entry.ok())
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(".ardia-vault-")
        })
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
    assert!(matches!(
        vault.create_chain_in_new_folder(),
        Err(super::vault::NewFolderError::Exists)
    ));
}

#[cfg(unix)]
#[test]
fn a_vanished_folder_is_unavailable_and_recreate_uploads_this_macs_data() {
    use ardia_ui::sync_api::FolderRecreateResult;
    let started = crate::telemetry::test_client::start(true);
    counted("sync_folder_unavailable");
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("Ardia Sync");
    let path = folder.to_string_lossy().into_owned();
    let a = mac("Recreating A");
    a.engine.turn_on(&path).unwrap();
    cycle(&[&a, &a]);
    std::fs::remove_dir_all(&folder).unwrap();
    cycle(&[&a, &a]);
    let view = a.engine.published();
    assert_eq!(view.status.state, SyncState::Offline);
    assert_eq!(
        view.status.error.as_deref(),
        Some(
            "The sync folder is missing. Reconnect its drive, wait for it to finish syncing, or recreate it to resume syncing."
        )
    );
    assert_eq!(
        ardia_ui::sync_api::status_line(view.status.state, None, 0, |_| String::new(), false),
        "Sync folder unavailable"
    );
    assert_eq!(
        counted("sync_folder_unavailable"),
        1,
        "counted once per stretch"
    );
    assert_eq!(a.engine.recreate_folder(), FolderRecreateResult::Recreated);
    assert_eq!(counted("sync_folder_recreates"), 1);
    assert!(chain_of(&a, &folder).is_dir());
    assert_eq!(a.engine.published().status.state, SyncState::Updated);
    assert!(!super::reseeding(&a.engine.doc.lock()));
    let b = mac("Recreating B");
    b.engine
        .enter_phrase(&path, &a.engine.recovery_words().unwrap().join(" "))
        .unwrap();
    cycle(&[&b, &b]);
    assert!(
        b.engine
            .published()
            .view
            .devices
            .iter()
            .any(|d| d.name == "Recreating A"),
        "the recreated folder holds this Mac's data"
    );
    assert_eq!(a.engine.recreate_folder(), FolderRecreateResult::Existing);
    drop(started);
}

#[test]
#[cfg(unix)]
fn recreate_never_writes_into_a_folder_that_came_back() {
    use ardia_ui::sync_api::FolderRecreateResult;
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("Ardia Sync");
    let path = folder.to_string_lossy().into_owned();
    let a = mac("Returning");
    a.engine.turn_on(&path).unwrap();
    cycle(&[&a]);
    std::fs::remove_dir_all(&folder).unwrap();
    cycle(&[&a]);
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join(".DS_Store"), b"x").unwrap();
    let before = a.engine.doc.lock().extra.clone();
    assert_eq!(a.engine.recreate_folder(), FolderRecreateResult::Exists);
    assert_eq!(folder_files(&folder), vec![folder.join(".DS_Store")]);
    assert_eq!(
        a.engine.doc.lock().extra.get(super::RESEED_SCOPES),
        before.get(super::RESEED_SCOPES)
    );
    std::fs::remove_dir_all(&folder).unwrap();
    std::fs::create_dir(&folder).unwrap();
    cycle(&[&a]);
    assert_eq!(a.engine.published().status.state, SyncState::Stalled);
    assert!(a.engine.published().view.data_missing);
    assert_eq!(
        a.engine.recreate_folder(),
        FolderRecreateResult::Exists,
        "the waiting state never recreates"
    );
    assert!(folder_files(&folder).is_empty());
}

#[test]
#[cfg(unix)]
fn creating_in_a_new_folder_refuses_what_is_there_and_leaves_nothing_behind() {
    use super::vault::{IN_PLACE_STEP, NewFolderError, RENAME_UNSUPPORTED};
    let root = tempfile::tempdir().unwrap();
    let keys = Arc::new(SyncKeys::new(&[9u8; 32]));
    let folder = root.path().join("nested").join("Ardia Sync");
    let vault = Vault::new(&folder, keys.clone(), Arc::new(PlainFolders));
    vault.create_chain_in_new_folder().unwrap();
    assert!(vault.chain_exists());
    assert_eq!(
        vault.create_chain_in_new_folder(),
        Err(NewFolderError::Exists)
    );
    let empty = root.path().join("Empty");
    std::fs::create_dir(&empty).unwrap();
    let there = Vault::new(&empty, keys.clone(), Arc::new(PlainFolders));
    assert_eq!(
        there.create_chain_in_new_folder(),
        Err(NewFolderError::Exists)
    );
    assert!(folder_files(&empty).is_empty() && !there.chain_exists());

    RENAME_UNSUPPORTED.with(|c| c.set(true));
    let raced = root.path().join("Raced");
    let raced_vault = Vault::new(&raced, keys.clone(), Arc::new(PlainFolders));
    let arrived = raced.join("arrived");
    IN_PLACE_STEP.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move |step| {
            if step == "made" {
                std::fs::write(&arrived, b"x").unwrap();
            }
            Ok(())
        }))
    });
    assert_eq!(
        raced_vault.create_chain_in_new_folder(),
        Err(NewFolderError::Exists)
    );
    assert!(raced.join("arrived").exists(), "what arrived is left alone");
    assert!(!raced_vault.chain_exists());

    let refused = root.path().join("Refused");
    let refused_vault = Vault::new(&refused, keys, Arc::new(PlainFolders));
    let made = refused.clone();
    IN_PLACE_STEP.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move |step| {
            if step == "opened" {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&made, std::fs::Permissions::from_mode(0o500)).unwrap();
            }
            Ok(())
        }))
    });
    assert!(matches!(
        refused_vault.create_chain_in_new_folder(),
        Err(NewFolderError::Failed(_))
    ));
    assert!(
        !refused.exists(),
        "a failed chain removes the folder it made"
    );
    IN_PLACE_STEP.with(|hook| *hook.borrow_mut() = None);
    RENAME_UNSUPPORTED.with(|c| c.set(false));
}

#[test]
#[cfg(unix)]
fn a_folder_swapped_while_creating_never_gets_the_chain() {
    use super::vault::{IN_PLACE_STEP, RENAME_UNSUPPORTED};
    let root = tempfile::tempdir().unwrap();
    let keys = Arc::new(SyncKeys::new(&[11u8; 32]));
    let folder = root.path().join("Swapped");
    let vault = Vault::new(&folder, keys, Arc::new(PlainFolders));
    RENAME_UNSUPPORTED.with(|c| c.set(true));
    let (made, aside) = (folder.clone(), root.path().join("Made"));
    IN_PLACE_STEP.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move |step| {
            if step == "opened" {
                std::fs::rename(&made, &aside).unwrap();
                std::fs::create_dir(&made).unwrap();
                std::fs::write(made.join("notes.txt"), b"x").unwrap();
            }
            Ok(())
        }))
    });
    let created = vault.create_chain_in_new_folder();
    IN_PLACE_STEP.with(|hook| *hook.borrow_mut() = None);
    RENAME_UNSUPPORTED.with(|c| c.set(false));
    assert!(created.is_err(), "{created:?}");
    assert!(
        !vault.chain_exists(),
        "the folder that came back got the chain"
    );
    assert!(folder.join("notes.txt").exists());
}

#[test]
#[cfg(unix)]
fn a_write_never_makes_a_vanished_folder_again() {
    use super::vault::BEFORE_PLACE;
    use ardia_state::sync_engine::{Transport, TransportError};
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("Vanishing");
    let keys = Arc::new(SyncKeys::new(&[12u8; 32]));
    let vault = Vault::new(&folder, keys, Arc::new(PlainFolders));
    std::fs::create_dir(&folder).unwrap();
    vault.create_chain().unwrap();
    vault.write("app", "{}").unwrap();
    let gone = folder.clone();
    BEFORE_PLACE.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move |_| {
            let _ = std::fs::remove_dir_all(&gone);
        }))
    });
    let wrote = vault.write("app", "{}");
    BEFORE_PLACE.with(|hook| *hook.borrow_mut() = None);
    assert_eq!(wrote.err(), Some(TransportError::ChainMissing));
    assert!(!folder.exists(), "the write made the sync folder again");
}

#[test]
#[cfg(unix)]
fn a_cycle_counts_under_the_consent_it_started_with() {
    use std::time::Duration;
    let started = crate::telemetry::test_client::start_shared(false);
    let folder = tempfile::tempdir().unwrap();
    let a = mac("Late consent");
    a.engine.turn_on(&folder.path().to_string_lossy()).unwrap();
    cycle(&[&a]);
    let chain = chain_of(&a, folder.path());
    std::fs::rename(&chain, folder.path().join("aside")).unwrap();
    let (held_tx, held_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let held_tx = parking_lot::Mutex::new(held_tx);
    let release_rx = parking_lot::Mutex::new(release_rx);
    a.engine.hooks.lock().setting_edit_held = Some(Box::new(move || {
        held_tx.lock().send(()).unwrap();
        let _ = release_rx.lock().recv_timeout(Duration::from_secs(20));
    }));
    a.engine.queue_type_synced("history", false);
    held_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    let engine = a.engine.clone();
    let running = std::thread::spawn(move || engine.run_cycle_now(false, false));
    std::thread::sleep(Duration::from_millis(200));
    started
        .client
        .set_sharing(true, ardia_telemetry::SharingSource::Settings, None);
    release_tx.send(()).unwrap();
    running.join().unwrap();
    assert_eq!(a.engine.published().status.state, SyncState::Stalled);
    assert_eq!(
        counted("sync_chain_missing_cycles"),
        0,
        "a cycle started with sharing off counted once sharing was on"
    );
    drop(started);
}

#[test]
#[cfg(unix)]
fn quitting_during_stop_still_retires_this_mac() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().to_string_lossy().into_owned();
    let a = mac("Quit A");
    let b = mac("Quit B");
    a.engine.turn_on(&path).unwrap();
    cycle(&[&a]);
    b.engine
        .enter_phrase(&path, &a.engine.recovery_words().unwrap().join(" "))
        .unwrap();
    cycle(&[&b, &a, &b, &a]);
    assert_eq!(a.engine.published().view.devices.len(), 2);
    let (held_tx, held_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let held_tx = parking_lot::Mutex::new(held_tx);
    let release_rx = parking_lot::Mutex::new(release_rx);
    let once = AtomicBool::new(false);
    b.engine.hooks.lock().cycle_began = Some(Box::new(move |_| {
        if !once.swap(true, Ordering::SeqCst) {
            held_tx.lock().send(()).unwrap();
            let _ = release_rx.lock().recv_timeout(Duration::from_secs(20));
        }
    }));
    let running = {
        let engine = b.engine.clone();
        std::thread::spawn(move || engine.run_cycle_now(false, false))
    };
    held_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    let stopping = {
        let engine = b.engine.clone();
        std::thread::spawn(move || engine.stop(false))
    };
    std::thread::sleep(Duration::from_millis(150));
    let quitting = {
        let engine = b.engine.clone();
        std::thread::spawn(move || engine.shutdown())
    };
    std::thread::sleep(Duration::from_millis(300));
    release_tx.send(()).unwrap();
    running.join().unwrap();
    stopping.join().unwrap();
    quitting.join().unwrap();
    b.engine.hooks.lock().cycle_began = None;
    assert!(!b.engine.enabled());
    cycle(&[&a]);
    assert_eq!(
        a.engine.published().view.devices.len(),
        1,
        "a quit during Stop Syncing skipped the retirement"
    );
}

struct HeldFiles(Arc<parking_lot::Mutex<std::collections::HashSet<PathBuf>>>);

impl super::vault::Ubiquity for HeldFiles {
    fn downloading(&self, path: &Path) -> bool {
        self.0.lock().contains(path)
    }

    fn start_download(&self, _path: &Path) {}
}

#[test]
#[cfg(unix)]
fn a_joining_mac_waits_for_files_still_downloading() {
    let started = crate::telemetry::test_client::start(true);
    counted("sync_join_waits");
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().to_string_lossy().into_owned();
    let a = mac("Waited A");
    a.engine.turn_on(&path).unwrap();
    cycle(&[&a]);
    let first: std::collections::HashSet<PathBuf> =
        folder_files(folder.path()).into_iter().collect();
    a.store
        .dispatch(Action::UpdateSettings {
            patch: ardia_state::settings::SettingsPatch::new().set("searchEngine", "duckduckgo"),
            from_sync: false,
        })
        .unwrap();
    cycle(&[&a]);
    let later: std::collections::HashSet<PathBuf> = folder_files(folder.path())
        .into_iter()
        .filter(|f| !first.contains(f))
        .collect();
    assert!(!later.is_empty());
    let held = Arc::new(parking_lot::Mutex::new(later));
    let data = tempfile::tempdir().unwrap();
    let b_store = store("Waited B");
    let b = SyncEngine::with_parts(
        data.path(),
        true,
        b_store,
        None,
        Box::new(FileKeyStore::new(data.path())),
        Arc::new(HeldFiles(held.clone())),
        "Waited B".to_owned(),
        DeviceDetails::default(),
    );
    b.prepare();
    b.enter_phrase(&path, &a.engine.recovery_words().unwrap().join(" "))
        .unwrap();
    b.run_cycle_now(false, false);
    b.run_cycle_now(false, false);
    let joined = |engine: &SyncEngine| {
        engine
            .inner
            .lock()
            .scopes
            .get("app")
            .is_some_and(|s| s.joined)
    };
    assert!(
        !joined(&b),
        "the scope waits for the file still downloading"
    );
    assert!(b.published().view.first_sync);
    assert!(
        b.doc.lock().profiles.is_empty(),
        "nothing pairs while it waits"
    );
    assert_eq!(counted("sync_join_waits"), 1);
    held.lock().clear();
    b.run_cycle_now(false, false);
    assert!(joined(&b));
    drop(started);
}

#[test]
#[cfg(unix)]
fn turning_on_in_an_unusable_folder_fails_and_forgets_the_key() {
    let a = mac("A");
    let file = tempfile::NamedTempFile::new().unwrap();
    let inside = file.path().join("x");
    match a.engine.turn_on(&inside.to_string_lossy()) {
        Err(TurnOnError::Folder(_)) => {}
        other => panic!("{other:?}"),
    }
    assert!(a.engine.recovery_words().is_none());
    assert!(!a.engine.enabled());
    assert!(
        TurnOnError::Keychain(super::SECRET_STORE.to_owned())
            .text()
            .ends_with("in your Keychain.")
    );
}

#[test]
#[cfg(unix)]
fn the_app_vault_reads_the_shared_vector_folder_exactly() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let vectors = repo.join("packages/sync/tests/fixtures/sync-vectors");
    let inputs: Value =
        serde_json::from_str(&std::fs::read_to_string(vectors.join("inputs.json")).unwrap())
            .unwrap();
    let expected: Value =
        serde_json::from_str(&std::fs::read_to_string(vectors.join("expected.json")).unwrap())
            .unwrap();
    let hex = |text: &str| -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
            .collect()
    };
    use base64::Engine;
    for (name, entropy) in inputs["entropies"].as_object().unwrap() {
        let keys = Arc::new(SyncKeys::new(&hex(entropy.as_str().unwrap())));
        let vault = Vault::new(&vectors.join("vault"), keys, Arc::new(PlainFolders));
        assert!(vault.chain_exists());
        for scope in inputs["scopes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s.as_str().unwrap())
        {
            let listing = vault.read_scope(scope, &Default::default()).unwrap();
            let entries = |kind: &str| -> Vec<Value> {
                expected["vault"][kind]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|e| e["entropy"] == *name && e["scope"] == scope)
                    .cloned()
                    .collect()
            };
            let ids = |list: &[Value]| -> Vec<String> {
                let mut ids: Vec<String> = list
                    .iter()
                    .map(|e| e["id"].as_str().unwrap().to_owned())
                    .collect();
                ids.sort();
                ids
            };
            let mut read: Vec<String> = listing.files.iter().map(|(id, _)| id.clone()).collect();
            read.sort();
            assert_eq!(read, ids(&entries("files")));
            for (id, payload) in &listing.files {
                let file = entries("files")
                    .into_iter()
                    .find(|f| f["id"] == *id)
                    .unwrap();
                let raw = base64::engine::general_purpose::STANDARD
                    .decode(
                        inputs["payloads"][file["payload"].as_str().unwrap()]
                            .as_str()
                            .unwrap(),
                    )
                    .unwrap();
                assert_eq!(payload, &String::from_utf8_lossy(&raw));
            }
            let mut damaged: Vec<String> =
                listing.damaged.iter().map(|(id, _)| id.clone()).collect();
            damaged.sort();
            assert_eq!(damaged, ids(&entries("damaged")));
            let mut pending = listing.pending;
            pending.sort();
            assert_eq!(pending, ids(&entries("pending")));
        }
    }
}

#[test]
fn pin_choices_are_recorded_while_sync_is_off() {
    let mac = mac("pc-off");
    assert!(!mac.engine.enabled());
    let tab = add_tab(&mac, "https://a.example/");
    let before = mac.store.snapshot();
    mac.store
        .dispatch(Action::SetPin {
            tab,
            pin: Some(ardia_state::model::TabPin::TILE),
        })
        .unwrap();
    let after = mac.store.snapshot();
    mac.engine.note_pin_choices(&before, &after);
    let recorded = mac.store.snapshot();
    let mine = recorded
        .persisted
        .pin_choices
        .get("default")
        .and_then(Value::as_object)
        .map(|m| m.len())
        .unwrap_or(0);
    assert!(mine > 0, "a pin made with sync off still records a choice");
}

#[test]
fn a_pin_edit_never_waits_on_the_doc_while_it_holds_the_edit_clock() {
    use std::sync::Barrier;
    use std::time::Duration;
    let mac = mac("pc-lock");
    mac.engine.doc.lock().device_id = Some("pc-lock-device".into());
    let tab = add_tab(&mac, "https://a.example/");
    let before = mac.store.snapshot();
    mac.store
        .dispatch(Action::SetPin {
            tab,
            pin: Some(ardia_state::model::TabPin::TILE),
        })
        .unwrap();
    let after = mac.store.snapshot();
    let clock_held = Arc::new(Barrier::new(2));
    let cycle_holds_doc = Arc::new(Barrier::new(2));
    {
        let clock_held = clock_held.clone();
        let cycle_holds_doc = cycle_holds_doc.clone();
        mac.engine.hooks.lock().edit_clock_held = Some(Box::new(move || {
            clock_held.wait();
            cycle_holds_doc.wait();
        }));
    }
    let engine = mac.engine.clone();
    let pinning = std::thread::spawn(move || engine.note_pin_choices(&before, &after));
    clock_held.wait();
    let doc = mac.engine.doc.lock();
    cycle_holds_doc.wait();
    let clock = mac.engine.edit_clock.try_lock_for(Duration::from_secs(5));
    let reached = clock.is_some();
    drop(clock);
    drop(doc);
    pinning.join().unwrap();
    mac.engine.hooks.lock().edit_clock_held = None;
    assert!(
        reached,
        "a completing cycle holding the doc must still get the edit clock"
    );
}

#[test]
#[cfg(unix)]
fn a_scheduled_cycle_during_retirement_never_republishes_the_device() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().to_string_lossy().into_owned();
    let a = mac("Retire A");
    let b = mac("Retire B");
    a.engine.turn_on(&path).unwrap();
    cycle(&[&a]);
    let words = a.engine.recovery_words().unwrap();
    b.engine.enter_phrase(&path, &words.join(" ")).unwrap();
    cycle(&[&b, &a, &b, &a]);
    assert_eq!(a.engine.published().view.devices.len(), 2);

    b.engine.schedule(std::time::Duration::from_secs(3600));
    let due_while_retiring = Arc::new(parking_lot::Mutex::new(None));
    {
        let weak = Arc::downgrade(&b.engine);
        let due_while_retiring = due_while_retiring.clone();
        b.engine.hooks.lock().retired = Some(Box::new(move || {
            let Some(engine) = weak.upgrade() else { return };
            *due_while_retiring.lock() = Some(engine.schedule.lock().due.is_some());
            engine.run_cycle_now(false, false);
        }));
    }
    b.engine.stop(false);
    assert_eq!(
        *due_while_retiring.lock(),
        Some(false),
        "stopping cancels the scheduled cycle before it retires"
    );
    assert!(!b.engine.enabled());
    cycle(&[&a]);
    assert_eq!(
        a.engine.published().view.devices.len(),
        1,
        "{:?}",
        a.engine.published().view.devices
    );
}

#[test]
fn a_sync_setting_never_waits_for_a_running_cycle() {
    use std::time::{Duration, Instant};
    let a = mac("Settings Mac");
    let engine = a.engine.clone();
    let (held_tx, held_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let cycle = std::thread::spawn(move || {
        let inner = engine.inner.lock();
        held_tx.send(()).unwrap();
        let _ = release_rx.recv_timeout(Duration::from_secs(20));
        drop(inner);
    });
    held_rx.recv().unwrap();
    let started = Instant::now();
    a.engine.queue_type_synced("history", false);
    a.engine.queue_type_synced("history", true);
    a.engine.queue_type_synced("history", false);
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(a.engine.published().types.get("history"), Some(&false));
    assert_ne!(a.engine.doc.lock().types.get("history"), Some(&false));
    release_tx.send(()).unwrap();
    cycle.join().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while a.engine.setting_edits.lock().draining {
        assert!(Instant::now() < deadline, "the setting never landed");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(a.engine.doc.lock().types.get("history"), Some(&false));
    assert_eq!(a.engine.published().types.get("history"), Some(&false));
}

#[test]
#[cfg(unix)]
fn a_cycle_waits_for_a_sync_setting_queued_before_it() {
    use std::time::Duration;
    let folder = tempfile::tempdir().unwrap();
    let a = mac("Opt-out Mac");
    a.engine.turn_on(&folder.path().to_string_lossy()).unwrap();
    cycle(&[&a]);
    let (held_tx, held_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let held_tx = parking_lot::Mutex::new(held_tx);
    let release_rx = parking_lot::Mutex::new(release_rx);
    a.engine.hooks.lock().setting_edit_held = Some(Box::new(move || {
        held_tx.lock().send(()).unwrap();
        let _ = release_rx.lock().recv_timeout(Duration::from_secs(20));
    }));
    let seen = Arc::new(parking_lot::Mutex::new(Vec::new()));
    {
        let seen = seen.clone();
        a.engine.hooks.lock().cycle_began = Some(Box::new(move |doc| {
            seen.lock().push(doc.types.get("history").copied());
        }));
    }
    a.engine.queue_type_synced("history", false);
    held_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    let engine = a.engine.clone();
    let sync_now = std::thread::spawn(move || engine.run_cycle_now(false, true));
    std::thread::sleep(Duration::from_millis(300));
    release_tx.send(()).unwrap();
    sync_now.join().unwrap();
    a.engine.hooks.lock().cycle_began = None;
    assert_eq!(
        *seen.lock(),
        vec![Some(false)],
        "the cycle ran before the opt-out it was asked after"
    );
}

#[test]
fn a_publication_built_before_a_saved_setting_never_replaces_it() {
    use std::time::{Duration, Instant};
    let a = mac("Publishing Mac");
    let (built_tx, built_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let built_tx = parking_lot::Mutex::new(built_tx);
    let release_rx = parking_lot::Mutex::new(release_rx);
    a.engine.hooks.lock().publication_built = Some(Box::new(move || {
        built_tx.lock().send(()).unwrap();
        let _ = release_rx.lock().recv_timeout(Duration::from_secs(20));
    }));
    let engine = a.engine.clone();
    let stale = std::thread::spawn(move || engine.publish(None));
    built_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    a.engine.queue_type_synced("history", false);
    let deadline = Instant::now() + Duration::from_secs(10);
    while a.engine.setting_edits.lock().draining {
        assert!(Instant::now() < deadline, "the setting never landed");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(a.engine.doc.lock().types.get("history"), Some(&false));
    release_tx.send(()).unwrap();
    stale.join().unwrap();
    assert_eq!(
        a.engine.published().types.get("history"),
        Some(&false),
        "a publication built before the setting was saved put the old value back"
    );
}

#[test]
#[cfg(unix)]
fn a_sync_folder_file_that_is_a_fifo_or_oversized_is_damaged_and_the_rest_still_read() {
    let folder = tempfile::tempdir().unwrap();
    let keys = Arc::new(SyncKeys::new(&[7u8; 32][..]));
    let vault = Vault::new(folder.path(), keys.clone(), Arc::new(PlainFolders));
    vault.create_chain().unwrap();
    let scope = "fifo-scope";
    let mut ids: Vec<String> = (0..2)
        .map(|_| ardia_state::sync_engine::sync_core::new_file_id().unwrap())
        .collect();
    ids.sort();
    let (fifo_id, good_id) = (ids[0].clone(), ids[1].clone());
    vault
        .write_with_id(scope, br#"{"ops":[{"k":"x","v":"ok"}]}"#, &good_id)
        .unwrap();
    let directory = vault.chain_path().join(keys.scope_tag(scope));
    let fifo = std::ffi::CString::new(
        directory
            .join(core_vault::file_name(&fifo_id))
            .to_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    let (done, finished) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = done.send(vault.read_scope(scope, &Default::default()));
    });
    let listing = finished
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("reading the scope didn't wait on the FIFO")
        .unwrap();
    let read: Vec<&str> = listing.files.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(read, vec![good_id.as_str()], "{:?}", listing.files);
    let damaged: Vec<&str> = listing.damaged.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(damaged, vec![fifo_id.as_str()]);
    std::fs::remove_file(directory.join(core_vault::file_name(&fifo_id))).unwrap();
    let sealed_len = std::fs::metadata(directory.join(core_vault::file_name(&good_id)))
        .unwrap()
        .len() as usize;
    let capped = Vault::new(folder.path(), keys.clone(), Arc::new(PlainFolders))
        .with_sealed_limit(sealed_len - 1);
    let listing = capped.read_scope(scope, &Default::default()).unwrap();
    assert!(listing.files.is_empty(), "{:?}", listing.files);
    let capped =
        Vault::new(folder.path(), keys, Arc::new(PlainFolders)).with_sealed_limit(sealed_len);
    let listing = capped.read_scope(scope, &Default::default()).unwrap();
    assert_eq!(listing.files.len(), 1, "a file at the limit still reads");
}

#[test]
#[cfg(unix)]
fn a_symlinked_scope_or_sealed_file_is_never_read_through() {
    let folder = tempfile::tempdir().unwrap();
    let keys = Arc::new(SyncKeys::new(&[9u8; 32][..]));
    let vault = Vault::new(folder.path(), keys.clone(), Arc::new(PlainFolders));
    vault.create_chain().unwrap();
    let scope = "linked-scope";
    let id = ardia_state::sync_engine::sync_core::new_file_id().unwrap();
    vault
        .write_with_id(scope, br#"{"ops":[{"k":"x","v":"ok"}]}"#, &id)
        .unwrap();
    let directory = vault.chain_path().join(keys.scope_tag(scope));
    assert_eq!(
        vault
            .read_scope(scope, &Default::default())
            .unwrap()
            .files
            .len(),
        1,
        "the positive control reads the real scope"
    );
    let elsewhere = folder.path().join("elsewhere");
    std::fs::rename(&directory, &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &directory).unwrap();
    match vault.read_scope(scope, &Default::default()) {
        Ok(listing) => assert!(listing.files.is_empty(), "{:?}", listing.files),
        Err(problem) => assert!(
            matches!(
                problem,
                ardia_state::sync_engine::TransportError::Unreadable(_)
            ),
            "{problem:?}"
        ),
    }
    std::fs::remove_file(&directory).unwrap();
    std::fs::create_dir(&directory).unwrap();
    std::os::unix::fs::symlink(
        elsewhere.join(core_vault::file_name(&id)),
        directory.join(core_vault::file_name(&id)),
    )
    .unwrap();
    let listing = vault.read_scope(scope, &Default::default()).unwrap();
    assert!(listing.files.is_empty(), "{:?}", listing.files);
    let damaged: Vec<&str> = listing.damaged.iter().map(|(d, _)| d.as_str()).collect();
    assert_eq!(damaged, vec![id.as_str()]);
}

fn paired(folder: &Path) -> (Mac, Mac) {
    let path = folder.to_string_lossy().into_owned();
    let a = mac("Ann’s MacBook Pro");
    let b = mac("Office Mac mini");
    a.engine.turn_on(&path).unwrap();
    cycle(&[&a]);
    let words = a.engine.recovery_words().unwrap();
    b.engine.enter_phrase(&path, &words.join(" ")).unwrap();
    cycle(&[&b, &a, &b, &a]);
    (a, b)
}

#[test]
#[cfg(unix)]
fn a_sent_tab_or_a_recent_device_tab_opens_only_an_http_or_https_page() {
    use ardia_ui::sync_api::{SyncAction, SyncAnswer};

    let folder = tempfile::tempdir().unwrap();
    let (a, b) = paired(folder.path());
    let default = ProfileId::new("default");
    let b_id = b.engine.published().device_id.unwrap();
    let a_id = a.engine.published().device_id.unwrap();
    let sync_id = a.engine.doc.lock().profiles["default"].sync_id.clone();
    let scope = super::profile_scope(&sync_id);
    let hostile = [
        "https://\u{feff}bom.example/",
        "http://\u{feff}bom.example/",
        "https://\u{3000}wide-space.example/",
        "https://",
    ];
    {
        let mut doc = a.engine.doc.lock();
        let mut outgoing = serde_json::Map::new();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        for (i, url) in hostile
            .iter()
            .chain(["https://example.com/control"].iter())
            .enumerate()
        {
            outgoing.insert(
                format!("{}{}", super::adapters::SEND, uuid::Uuid::new_v4().hyphenated()),
                serde_json::json!({ "u": url, "t": "", "to": b_id, "from": a_id, "at": now - 1_000 + i as i64 }),
            );
        }
        let sends = doc
            .extra
            .entry("sends".to_owned())
            .or_insert_with(|| serde_json::json!({}));
        sends[&scope] = serde_json::json!({ "outgoing": outgoing, "received": {} });
    }
    let before = b.store.snapshot().tabs.len();
    cycle(&[&a, &b]);
    let after = b.store.snapshot();
    assert!(
        after
            .tabs
            .values()
            .any(|t| t.url == "https://example.com/control"),
        "the control send opened"
    );
    assert_eq!(
        after.tabs.len(),
        before + 1,
        "only the control send opened: {:?}",
        after
            .tabs
            .values()
            .map(|t| t.url.clone())
            .collect::<Vec<_>>()
    );

    add_tab(&a, "file:///etc/hosts");
    add_tab(&a, "https://example.com/shown");
    cycle(&[&a, &b]);
    let remote = b.engine.published().view.remote_tabs[&default].clone();
    let device = remote
        .iter()
        .find(|d| d.device_id == a_id)
        .expect("Ann's tabs are listed on the mini");
    let open = |url: &str| {
        assert!(
            device.tabs.iter().any(|t| t.url == url),
            "{url} is listed: {:?}",
            device.tabs
        );
        let before = b.store.snapshot().tabs.len();
        let answer = super::actions::run(
            &b.engine,
            SyncAction::OpenRemoteTab {
                window: b
                    .store
                    .snapshot()
                    .main_window_for(Some(&default))
                    .cloned()
                    .expect("the mini has a window"),
                profile: default.clone(),
                device: a_id.clone(),
                url: url.to_owned(),
            },
        );
        (answer, b.store.snapshot().tabs.len() - before)
    };
    assert!(matches!(
        open("https://example.com/shown"),
        (SyncAnswer::Flag(true), 1)
    ));
    assert!(matches!(
        open("file:///etc/hosts"),
        (SyncAnswer::Flag(false), 0)
    ));
}

fn remote_tabs_of(mac: &Mac, device: &str) -> Vec<ardia_ui::sync_api::RemoteTab> {
    mac.engine.published().view.remote_tabs[&ProfileId::new("default")]
        .iter()
        .find(|d| d.device_id == device)
        .map(|d| d.tabs.clone())
        .unwrap_or_default()
}

fn close_tab_with(mac: &Mac, url: &str) {
    let state = mac.store.snapshot();
    let tab = state
        .tabs
        .values()
        .find(|t| t.url == url)
        .map(|t| t.id.clone())
        .unwrap_or_else(|| panic!("{url} is open"));
    mac.store
        .dispatch(Action::CloseTabs {
            tabs: vec![tab],
            last_closes_window: true,
        })
        .unwrap();
}

#[test]
#[cfg(unix)]
fn a_recent_device_tab_click_after_the_list_changed_never_opens_another_tab() {
    use ardia_ui::sync_api::{SyncAction, SyncAnswer};

    let folder = tempfile::tempdir().unwrap();
    let (a, b) = paired(folder.path());
    let default = ProfileId::new("default");
    let a_id = a.engine.published().device_id.unwrap();
    add_tab(&a, "https://example.com/first");
    add_tab(&a, "https://example.com/shown");
    cycle(&[&a, &b]);
    let menu = remote_tabs_of(&b, &a_id);
    let index = menu
        .iter()
        .position(|t| t.url == "https://example.com/shown")
        .unwrap_or_else(|| panic!("the shown tab is listed: {menu:?}"));

    close_tab_with(&a, "https://example.com/shown");
    add_tab(&a, "https://example.com/later");
    add_tab(&a, "https://example.com/later-still");
    add_tab(&b, "https://example.com/mini");
    cycle(&[&a, &b]);
    let now = remote_tabs_of(&b, &a_id);
    assert!(
        now.get(index)
            .is_some_and(|t| t.url != "https://example.com/shown"),
        "another tab took the shown row: {now:?}"
    );
    let window = b
        .store
        .snapshot()
        .main_window_for(Some(&default))
        .cloned()
        .unwrap();
    let before = b.store.snapshot().tabs.len();
    let answer = super::actions::run(
        &b.engine,
        SyncAction::OpenRemoteTab {
            window,
            profile: default.clone(),
            device: a_id.clone(),
            url: menu[index].url.clone(),
        },
    );
    let state = b.store.snapshot();
    assert!(
        matches!(answer, SyncAnswer::Flag(false)) && state.tabs.len() == before,
        "a stale click opened a tab: {:?}",
        state
            .tabs
            .values()
            .map(|t| t.url.clone())
            .collect::<Vec<_>>()
    );

    let first = menu
        .iter()
        .find(|t| t.url == "https://example.com/first")
        .expect("the first tab was listed");
    let firsts = |mac: &Mac| {
        mac.store
            .snapshot()
            .tabs
            .values()
            .filter(|t| t.url == "https://example.com/first")
            .count()
    };
    let firsts_before = firsts(&b);
    let answer = super::actions::run(
        &b.engine,
        SyncAction::OpenRemoteTab {
            window: b
                .store
                .snapshot()
                .main_window_for(Some(&default))
                .cloned()
                .unwrap(),
            profile: default.clone(),
            device: a_id,
            url: first.url.clone(),
        },
    );
    assert!(matches!(answer, SyncAnswer::Flag(true)));
    assert_eq!(
        firsts(&b),
        firsts_before + 1,
        "a click on a row still listed opens exactly the tab it showed"
    );
}

#[test]
#[cfg(unix)]
fn a_recent_device_tab_never_opens_in_another_profiles_window() {
    use ardia_ui::sync_api::{SyncAction, SyncAnswer};

    let folder = tempfile::tempdir().unwrap();
    let (a, b) = paired(folder.path());
    let default = ProfileId::new("default");
    let a_id = a.engine.published().device_id.unwrap();
    add_tab(&a, "https://example.com/shown");
    cycle(&[&a, &b]);
    let menu = remote_tabs_of(&b, &a_id);
    let index = menu
        .iter()
        .position(|t| t.url == "https://example.com/shown")
        .unwrap_or_else(|| panic!("the shown tab is listed: {menu:?}"));

    add_tab(&b, "https://example.com/mini");
    let work = ProfileId::new("work");
    b.store
        .dispatch(Action::CreateProfileAs {
            id: work.clone(),
            name: "Work".into(),
            color: None,
            icon: None,
        })
        .unwrap();
    let work_window = b
        .store
        .dispatch(Action::OpenWindow {
            kind: ardia_state::windows::WindowKind::Main,
            profile: Some(work),
            url: Some("https://example.com/work".into()),
            frame: None,
        })
        .unwrap()
        .window
        .unwrap();
    let default_windows: Vec<_> = b
        .store
        .snapshot()
        .windows
        .values()
        .filter(|w| w.profile_id == default)
        .map(|w| w.id.clone())
        .collect();
    assert!(!default_windows.is_empty());
    for window in &default_windows {
        b.store
            .dispatch(Action::CloseWindow {
                window: window.clone(),
            })
            .unwrap();
    }
    let state = b.store.snapshot();
    assert!(state.windows.values().all(|w| w.profile_id != default));
    let work_tabs = state.windows[&work_window].tab_ids.len();
    let before = state.tabs.len();
    let answer = super::actions::run(
        &b.engine,
        SyncAction::OpenRemoteTab {
            window: default_windows[0].clone(),
            profile: default,
            device: a_id,
            url: menu[index].url.clone(),
        },
    );
    let state = b.store.snapshot();
    assert!(
        matches!(answer, SyncAnswer::Flag(false))
            && state.tabs.len() == before
            && state.windows[&work_window].tab_ids.len() == work_tabs,
        "the default profile's tab landed in the Work window"
    );
}

fn work_profile(mac: &Mac) -> ProfileId {
    let work = ProfileId::new("work");
    mac.store
        .dispatch(Action::CreateProfileAs {
            id: work.clone(),
            name: "Work".into(),
            color: None,
            icon: None,
        })
        .unwrap();
    work
}

fn tab_urls(mac: &Mac) -> Vec<(String, ProfileId)> {
    let mut urls: Vec<_> = mac
        .store
        .snapshot()
        .tabs
        .values()
        .map(|t| (t.url.clone(), t.profile_id.clone()))
        .collect();
    urls.sort();
    urls
}

#[test]
#[cfg(unix)]
fn a_recent_device_tab_opens_nothing_once_its_window_shows_another_profile() {
    use ardia_ui::sync_api::{SyncAction, SyncAnswer};

    let _started = crate::telemetry::test_client::start(true);
    counted("synced_tab_no_profile_window");
    let folder = tempfile::tempdir().unwrap();
    let (a, b) = paired(folder.path());
    let default = ProfileId::new("default");
    let a_id = a.engine.published().device_id.unwrap();
    add_tab(&a, "https://example.com/shown");
    add_tab(&b, "https://example.com/mini");
    add_tab(&b, "https://example.com/mini-too");
    cycle(&[&a, &b]);
    let url = remote_tabs_of(&b, &a_id)
        .into_iter()
        .find(|t| t.url == "https://example.com/shown")
        .expect("the shown tab is listed")
        .url;
    let clicked = b
        .store
        .snapshot()
        .main_window_for(Some(&default))
        .cloned()
        .unwrap();
    assert!(
        b.store
            .snapshot()
            .windows
            .values()
            .any(|w| w.id != clicked && w.profile_id == default),
        "another window of the menu's profile is open"
    );
    let work = work_profile(&b);
    b.store
        .dispatch(Action::SwitchProfile {
            window: clicked.clone(),
            profile: work,
        })
        .unwrap();
    let before = tab_urls(&b);
    let answer = super::actions::run(
        &b.engine,
        SyncAction::OpenRemoteTab {
            window: clicked,
            profile: default,
            device: a_id,
            url,
        },
    );
    assert!(matches!(answer, SyncAnswer::Flag(false)), "{answer:?}");
    assert_eq!(
        tab_urls(&b),
        before,
        "a click from a window that now shows Work opened a tab"
    );
    assert_eq!(counted("synced_tab_no_profile_window"), 1);
}

#[test]
#[cfg(unix)]
fn a_recent_device_tab_opens_nothing_when_its_window_switches_profile_before_it_opens() {
    use ardia_ui::sync_api::{SyncAction, SyncAnswer};

    let _started = crate::telemetry::test_client::start(true);
    counted("synced_tab_no_profile_window");
    let folder = tempfile::tempdir().unwrap();
    let (a, b) = paired(folder.path());
    let default = ProfileId::new("default");
    let a_id = a.engine.published().device_id.unwrap();
    add_tab(&a, "https://example.com/shown");
    add_tab(&b, "https://example.com/mini");
    cycle(&[&a, &b]);
    let url = remote_tabs_of(&b, &a_id)
        .into_iter()
        .find(|t| t.url == "https://example.com/shown")
        .expect("the shown tab is listed")
        .url;
    let clicked = b
        .store
        .snapshot()
        .main_window_for(Some(&default))
        .cloned()
        .unwrap();
    let work = work_profile(&b);
    let store = b.store.clone();
    let switching = clicked.clone();
    let switched_to = work.clone();
    let after_switch = Arc::new(std::sync::atomic::AtomicUsize::new(usize::MAX));
    let tabs_after_switch = after_switch.clone();
    super::actions::BEFORE_REMOTE_TAB_OPENS.set(Some(Box::new(move || {
        store
            .dispatch(Action::SwitchProfile {
                window: switching,
                profile: switched_to,
            })
            .unwrap();
        tabs_after_switch.store(
            store.snapshot().tabs.len(),
            std::sync::atomic::Ordering::SeqCst,
        );
    })));
    let answer = super::actions::run(
        &b.engine,
        SyncAction::OpenRemoteTab {
            window: clicked.clone(),
            profile: default,
            device: a_id,
            url: url.clone(),
        },
    );
    assert!(
        super::actions::BEFORE_REMOTE_TAB_OPENS.take().is_none(),
        "the click got as far as opening"
    );
    let state = b.store.snapshot();
    assert_eq!(state.windows[&clicked].profile_id, work);
    assert!(
        matches!(answer, SyncAnswer::Flag(false))
            && state.tabs.len() == after_switch.load(std::sync::atomic::Ordering::SeqCst)
            && state.tabs.values().all(|t| t.url != url),
        "the default profile's tab opened in the window after it switched to Work: {:?}",
        tab_urls(&b)
    );
    assert_eq!(counted("synced_tab_no_profile_window"), 1);
}

#[test]
#[cfg(unix)]
fn a_send_checks_its_request_and_its_page_only_once_it_holds_the_document() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().to_string_lossy().into_owned();
    let a = mac("Sender Mac");
    let b = mac("Receiver Mac");
    a.engine.turn_on(&path).unwrap();
    cycle(&[&a]);
    let words = a.engine.recovery_words().unwrap();
    b.engine.enter_phrase(&path, &words.join(" ")).unwrap();
    cycle(&[&b, &a, &b, &a]);
    let b_id = b.engine.published().device_id.unwrap();
    let url = "https://example.com/checked";
    let tab = add_tab(&a, url);

    assert!(
        !a.engine
            .send_tab_if(&tab, &b_id, Some("https://example.com/before"), || true),
        "a tab that moved on from the page that was checked isn't sent"
    );

    let wanted = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let held = a.engine.doc.lock();
    let engine = a.engine.clone();
    let asked = wanted.clone();
    let (tab_id, device) = (tab.clone(), b_id.clone());
    let sending = std::thread::spawn(move || {
        engine.send_tab_if(&tab_id, &device, Some(url), move || {
            asked.load(std::sync::atomic::Ordering::Acquire)
        })
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while a.engine.inner.try_lock().is_some() {
        assert!(
            std::time::Instant::now() < deadline,
            "the send never took the engine's lock"
        );
        std::thread::yield_now();
    }
    assert!(!sending.is_finished(), "the send waits for the document");
    wanted.store(false, std::sync::atomic::Ordering::Release);
    drop(held);
    assert!(
        !sending.join().unwrap(),
        "a request that ended while it waited sends nothing"
    );

    let doc = a.engine.doc.clone();
    assert!(
        a.engine
            .send_tab_if(&tab, &b_id, Some(url), || doc.try_lock().is_none()),
        "the same send goes, and it asks whether it's still wanted only with the document held"
    );
}
