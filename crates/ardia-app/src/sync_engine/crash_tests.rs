use std::collections::BTreeSet;
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use ardia_state::actions::Action;
use ardia_state::model::TabPin;
use ardia_state::sync::SyncDoc;
use ardia_state::{BrowserState, BrowserStore, ProfileId};
use serde_json::Value;
use zeroize::Zeroizing;

use super::SyncEngine;
use super::adapters::DeviceDetails;
use super::adapters::pinned::PIN_TAB;
use super::keys::{FileKeyStore, KeyStore};
use super::rebase_tests::{default_profile, fresh_state, store_of, without};
use super::store::harness::recording::{Image, Op, Recorder, RecordingFs, Variant};
use super::store::{self, Durable, RealFs, Txn, invariants};
use super::vault::PlainFolders;
use super::{APP_SCOPE, profile_scope};

pub struct FaultFs {
    real: RealFs,
    pub failing: AtomicBool,
    pub failing_dirs: AtomicBool,
    pub failing_current_flush: AtomicBool,
    renamed: parking_lot::Mutex<Option<std::path::PathBuf>>,
}

impl Default for FaultFs {
    fn default() -> Self {
        FaultFs {
            real: RealFs,
            failing: AtomicBool::new(false),
            failing_dirs: AtomicBool::new(false),
            failing_current_flush: AtomicBool::new(false),
            renamed: parking_lot::Mutex::new(None),
        }
    }
}

impl FaultFs {
    pub fn fail(&self, on: bool) {
        self.failing.store(on, Ordering::Release);
    }

    fn writing(&self) -> io::Result<()> {
        if self.failing.load(Ordering::Acquire) {
            return Err(io::Error::other("the disk refused this write"));
        }
        Ok(())
    }
}

impl Durable for FaultFs {
    fn read(&self, path: &Path) -> io::Result<Option<Vec<u8>>> {
        self.real.read(path)
    }
    fn list(&self, dir: &Path) -> io::Result<Vec<String>> {
        self.real.list(dir)
    }
    fn exists(&self, path: &Path) -> bool {
        self.real.exists(path)
    }
    fn create_dir(&self, path: &Path) -> io::Result<()> {
        self.writing()?;
        self.real.create_dir(path)
    }
    fn write_tmp(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        self.writing()?;
        self.real.write_tmp(path, bytes)
    }
    fn fsync(&self, path: &Path) -> io::Result<()> {
        self.writing()?;
        self.real.fsync(path)
    }
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.writing()?;
        *self.renamed.lock() = Some(to.to_path_buf());
        self.real.rename(from, to)
    }
    fn fsync_dir(&self, dir: &Path) -> io::Result<()> {
        self.writing()?;
        let after_current = self
            .renamed
            .lock()
            .as_deref()
            .is_some_and(|to| to.file_name().is_some_and(|n| n == "CURRENT"));
        if self.failing_dirs.load(Ordering::Acquire)
            || (after_current && self.failing_current_flush.load(Ordering::Acquire))
        {
            return Err(io::Error::other("the disk didn't flush this folder"));
        }
        self.real.fsync_dir(dir)
    }
    fn remove(&self, path: &Path) -> io::Result<()> {
        self.writing()?;
        self.real.remove(path)
    }
    fn remove_dir_all(&self, path: &Path) -> io::Result<()> {
        self.writing()?;
        self.real.remove_dir_all(path)
    }
    fn lock(&self, path: &Path) -> io::Result<Box<dyn Send + Sync>> {
        self.real.lock(path)
    }
    fn ubiquitous(&self, dir: &Path) -> bool {
        self.real.ubiquitous(dir)
    }
}

pub fn stored_doc(dir: &Path) -> Value {
    let doc = store::read_head_doc(&RealFs, dir)
        .expect("the store reads")
        .expect("the store exists");
    doc.to_value()
}

pub fn edit_stored_doc(dir: &Path, edit: impl FnOnce(&mut SyncDoc)) {
    let handle = store::shared(dir, Arc::new(RealFs)).expect("the store opens");
    let mut sync = handle.lock();
    let mut doc = (*sync.head().doc).clone();
    edit(&mut doc);
    let base = sync.head().id;
    sync.commit(
        base,
        Txn {
            doc: Some(doc),
            ..Txn::default()
        },
    )
    .expect("the edit lands");
}

struct WatchedKeys {
    keys: FileKeyStore,
    recorder: Recorder,
}

impl KeyStore for WatchedKeys {
    fn load(&self, account: &str) -> Option<Zeroizing<Vec<u8>>> {
        self.keys.load(account)
    }

    fn save(&self, secret: &[u8], account: &str) -> bool {
        self.recorder
            .step(Op::Outside(format!("key:save:{account}")))
            .is_ok()
            && self.keys.save(secret, account)
    }

    fn delete(&self, account: &str) {
        if self
            .recorder
            .step(Op::Outside(format!("key:delete:{account}")))
            .is_ok()
        {
            self.keys.delete(account);
        }
    }
}

fn engine_on(
    dir: &Path,
    store: Arc<BrowserStore>,
    fs: Arc<dyn Durable>,
    keys: Box<dyn KeyStore>,
    name: &str,
) -> Arc<SyncEngine> {
    let engine = SyncEngine::with_fs(
        dir,
        true,
        store,
        None,
        keys,
        Arc::new(PlainFolders),
        name.to_owned(),
        DeviceDetails::default(),
        fs,
    );
    engine.prepare();
    engine
}

fn watched(dir: &Path, recorder: &Recorder) -> Box<dyn KeyStore> {
    Box::new(WatchedKeys {
        keys: FileKeyStore::new(dir),
        recorder: recorder.clone(),
    })
}

fn cycles(engine: &SyncEngine, n: usize) {
    for _ in 0..n {
        engine.run_cycle_now(false, false);
    }
}

fn create_profile(store: &BrowserStore, name: &str) -> ProfileId {
    store
        .dispatch(Action::CreateProfile {
            name: name.to_owned(),
            color: None,
            icon: None,
        })
        .unwrap()
        .profile
        .unwrap()
}

fn pin(store: &BrowserStore, engine: &SyncEngine, profile: &ProfileId, urls: &[&str]) {
    for url in urls {
        let before = store.snapshot();
        let window = store
            .dispatch(Action::OpenWindow {
                kind: ardia_state::windows::WindowKind::Main,
                profile: Some(profile.clone()),
                url: Some((*url).to_owned()),
                frame: None,
            })
            .unwrap()
            .window
            .unwrap();
        let tab = store.snapshot().windows[&window]
            .tab_ids
            .iter()
            .find(|id| store.snapshot().tabs[*id].url == *url)
            .cloned()
            .unwrap();
        store
            .dispatch(Action::SetPin {
                tab,
                pin: Some(TabPin::Row),
            })
            .unwrap();
        engine.note_pin_choices(&before, &store.snapshot());
    }
}

fn pinned(store: &BrowserStore, profile: &ProfileId) -> BTreeSet<String> {
    let state = store.snapshot();
    let mut urls: BTreeSet<String> = state
        .tabs
        .values()
        .filter(|t| &t.profile_id == profile && t.pin.is_some())
        .map(|t| t.pinned_url.clone().unwrap_or_else(|| t.url.clone()))
        .collect();
    if let Some(parked) = state.persisted.parked_pins.get(profile) {
        urls.extend(parked.tabs.iter().map(|t| t.snapshot.url.clone()));
    }
    urls
}

fn sync_id(engine: &SyncEngine, profile: &ProfileId) -> String {
    engine.doc.lock().profiles[profile.as_str()].sync_id.clone()
}

fn head_of(engine: &SyncEngine) -> store::Head {
    engine
        .inner
        .lock()
        .writer
        .head()
        .expect("the store is open")
}

fn copy_tree(from: &Path, to: &Path) {
    if to.exists() {
        std::fs::remove_dir_all(to).unwrap();
    }
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let path = entry.path();
        let target = to.join(entry.file_name());
        if path.is_dir() {
            copy_tree(&path, &target);
        } else {
            std::fs::copy(&path, &target).unwrap();
        }
    }
}

fn same_image(image: &Image) -> Image {
    Image {
        files: image.files.clone(),
        dirs: image.dirs.clone(),
    }
}

struct Saved {
    folder: tempfile::TempDir,
    folder_copy: tempfile::TempDir,
    a_dir: tempfile::TempDir,
    a_copy: tempfile::TempDir,
    a_image: Image,
    a_session: BrowserState,
    b_dir: tempfile::TempDir,
    b_copy: tempfile::TempDir,
    b_session: BrowserState,
    work: Option<(ProfileId, String)>,
    device: String,
    b_pins: BTreeSet<String>,
}

struct Live {
    a: Arc<SyncEngine>,
    a_store: Arc<BrowserStore>,
    a_fs: Arc<RecordingFs>,
    recorder: Recorder,
    b: Arc<SyncEngine>,
    b_store: Arc<BrowserStore>,
}

impl Live {
    fn finish(self) {
        self.a.shutdown();
        self.b.shutdown();
    }
}

struct Building {
    folder: tempfile::TempDir,
    path: String,
    a_dir: tempfile::TempDir,
    a_fs: Arc<RecordingFs>,
    recorder: Recorder,
    a_store: Arc<BrowserStore>,
    a: Arc<SyncEngine>,
    b_dir: tempfile::TempDir,
    b_store: Arc<BrowserStore>,
    b: Arc<SyncEngine>,
}

fn building(work: bool) -> (Building, Option<ProfileId>) {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().to_string_lossy().into_owned();
    let a_dir = tempfile::tempdir().unwrap();
    let recorder = Recorder::default();
    let a_fs = Arc::new(RecordingFs::new(a_dir.path(), recorder.clone()));
    let a_store = store_of(fresh_state(), "crash-a");
    let made = work.then(|| create_profile(&a_store, "Work"));
    let a = engine_on(
        a_dir.path(),
        a_store.clone(),
        a_fs.clone(),
        watched(a_dir.path(), &recorder),
        "Mac A",
    );
    if let Some(work) = &made {
        pin(
            &a_store,
            &a,
            work,
            &["https://work-one.example/", "https://work-two.example/"],
        );
    }
    pin(
        &a_store,
        &a,
        &default_profile(),
        &["https://a-one.example/"],
    );
    a.turn_on(&path).unwrap();
    cycles(&a, 2);
    let b_dir = tempfile::tempdir().unwrap();
    let b_store = store_of(fresh_state(), "crash-b");
    let b = engine_on(
        b_dir.path(),
        b_store.clone(),
        Arc::new(RealFs),
        Box::new(FileKeyStore::new(b_dir.path())),
        "Mac B",
    );
    b.enter_phrase(&path, &a.recovery_words().unwrap().join(" "))
        .unwrap();
    cycles(&b, 2);
    cycles(&a, 1);
    cycles(&b, 1);
    (
        Building {
            folder,
            path,
            a_dir,
            a_fs,
            recorder,
            a_store,
            a,
            b_dir,
            b_store,
            b,
        },
        made,
    )
}

impl Building {
    fn save(self, work: Option<(ProfileId, String)>) -> Saved {
        let device = self.a.doc.lock().device_id.clone().unwrap_or_default();
        let b_pins = pinned(&self.b_store, &default_profile());
        self.a.shutdown();
        self.b.shutdown();
        let folder_copy = tempfile::tempdir().unwrap();
        copy_tree(self.folder.path(), folder_copy.path());
        let a_copy = tempfile::tempdir().unwrap();
        copy_tree(self.a_dir.path(), a_copy.path());
        let b_copy = tempfile::tempdir().unwrap();
        copy_tree(self.b_dir.path(), b_copy.path());
        let _ = &self.path;
        let _ = &self.recorder;
        Saved {
            a_image: self.a_fs.image(Variant::Durable),
            a_session: (*self.a_store.snapshot()).clone(),
            b_session: (*self.b_store.snapshot()).clone(),
            folder: self.folder,
            folder_copy,
            a_dir: self.a_dir,
            a_copy,
            b_dir: self.b_dir,
            b_copy,
            work,
            device,
            b_pins,
        }
    }
}

impl Saved {
    fn start(&self, crash_at: Option<usize>, fail_at: Option<usize>) -> Live {
        copy_tree(self.folder_copy.path(), self.folder.path());
        copy_tree(self.a_copy.path(), self.a_dir.path());
        copy_tree(self.b_copy.path(), self.b_dir.path());
        let recorder = Recorder::default();
        let a_fs = Arc::new(RecordingFs::from_image(
            self.a_dir.path(),
            &same_image(&self.a_image),
            recorder.clone(),
        ));
        let a_store = store_of(self.a_session.clone(), "crash-a-run");
        let a = engine_on(
            self.a_dir.path(),
            a_store.clone(),
            a_fs.clone(),
            watched(self.a_dir.path(), &recorder),
            "Mac A",
        );
        if let Some(k) = crash_at {
            recorder.crash_at(recorder.boundaries() + k);
        }
        if let Some(k) = fail_at {
            recorder.fail_at(recorder.boundaries() + k);
        }
        let b_store = store_of(self.b_session.clone(), "crash-b-run");
        let b = engine_on(
            self.b_dir.path(),
            b_store.clone(),
            Arc::new(RealFs),
            Box::new(FileKeyStore::new(self.b_dir.path())),
            "Mac B",
        );
        Live {
            a,
            a_store,
            a_fs,
            recorder,
            b,
            b_store,
        }
    }

    fn relaunch(&self, live: &Live, variant: Variant, session: BrowserState) -> Relaunched {
        live.a.shutdown();
        let image = live.a_fs.image(variant);
        let recorder = Recorder::default();
        let fs = Arc::new(RecordingFs::from_image(
            self.a_dir.path(),
            &image,
            recorder.clone(),
        ));
        let store = store_of(session, "crash-a-again");
        let a = engine_on(
            self.a_dir.path(),
            store.clone(),
            fs,
            watched(self.a_dir.path(), &recorder),
            "Mac A",
        );
        Relaunched { a, store }
    }

    fn key_kept(&self) -> bool {
        self.a_dir
            .path()
            .join(format!("sync-key-{}", self.device))
            .exists()
    }
}

struct Relaunched {
    a: Arc<SyncEngine>,
    store: Arc<BrowserStore>,
}

type Step<'a> = &'a dyn Fn(&Live);
type Check<'a> = &'a dyn Fn(&str, &Saved, &Live, &Relaunched);

fn every_crash(saved: &Saved, step: Step, sessions: &[&str], check: Check) -> usize {
    let probe = saved.start(None, None);
    let before = probe.recorder.boundaries();
    step(&probe);
    let points = probe.recorder.boundaries() - before;
    probe.finish();
    let mut runs = 0;
    for k in 0..points {
        let first = saved.start(Some(k), None);
        step(&first);
        let dead = first.recorder.is_dead();
        let variants = first.a_fs.variants();
        first.finish();
        if !dead {
            continue;
        }
        for variant in variants {
            for which in sessions {
                let live = saved.start(Some(k), None);
                step(&live);
                let session = match *which {
                    "before" => saved.a_session.clone(),
                    _ => (*live.a_store.snapshot()).clone(),
                };
                let again = saved.relaunch(&live, variant, session);
                let at = format!("crash at step op {k} of {points}, {variant:?}, session {which}");
                if let Some(head) = again.a.inner.lock().writer.head() {
                    invariants::after_commit(&head).unwrap_or_else(|b| panic!("{at}: {b:?}"));
                }
                cycles(&again.a, 1);
                cycles(&live.b, 1);
                check(&at, saved, &live, &again);
                if let Some(head) = again.a.inner.lock().writer.head() {
                    invariants::after_commit(&head).unwrap_or_else(|b| panic!("{at}: {b:?}"));
                }
                again.a.shutdown();
                live.finish();
                runs += 1;
            }
        }
    }
    runs
}

fn every_failure(saved: &Saved, step: Step, check: Check) -> usize {
    let probe = saved.start(None, None);
    let before = probe.recorder.boundaries();
    step(&probe);
    let points = probe.recorder.boundaries() - before;
    probe.finish();
    for k in 0..points {
        let live = saved.start(None, Some(k));
        step(&live);
        cycles(&live.a, 1);
        live.a.save();
        let at = format!("failed write at step op {k} of {points}");
        {
            let inner = live.a.inner.lock();
            let head = inner.writer.head().unwrap();
            invariants::after_commit(&head).unwrap_or_else(|b| panic!("{at}: {b:?}"));
            for (name, working) in inner.scopes.iter() {
                let durable = head
                    .scopes
                    .get(name)
                    .unwrap_or_else(|| panic!("{at}: {name} never reached the disk"));
                assert_eq!(
                    durable.records, working.records,
                    "{at}: {name} records in memory and on disk differ"
                );
                assert_eq!(
                    durable.base, working.base,
                    "{at}: {name} base in memory and on disk differs"
                );
            }
        }
        let again = Relaunched {
            a: live.a.clone(),
            store: live.a_store.clone(),
        };
        check(&at, saved, &live, &again);
        live.finish();
    }
    points
}

fn pins_survive(at: &str, saved: &Saved, live: &Live, again: &Relaunched) {
    let b_now = pinned(&live.b_store, &default_profile());
    assert!(
        saved.b_pins.is_subset(&b_now),
        "{at}: Mac B lost pins {:?}",
        saved.b_pins.difference(&b_now).collect::<Vec<_>>()
    );
    let a_now = pinned(&again.store, &default_profile());
    assert!(
        saved.b_pins.is_subset(&a_now),
        "{at}: Mac A never got Mac B's pins {:?}",
        saved.b_pins.difference(&a_now).collect::<Vec<_>>()
    );
}

fn b_pins_new() -> Saved {
    let (built, _) = building(false);
    pin(
        &built.b_store,
        &built.b,
        &default_profile(),
        &["https://b-one.example/", "https://b-two.example/"],
    );
    cycles(&built.b, 2);
    built.save(None)
}

#[test]
#[cfg(unix)]
fn a_crash_anywhere_in_a_cycle_that_applies_pins_publishes_no_deletion_after_relaunch() {
    let _quiet = crate::telemetry::test_client::quiet_unless_counting();
    let saved = b_pins_new();
    let step = |live: &Live| cycles(&live.a, 1);
    let runs = every_crash(&saved, &step, &["before", "after"], &pins_survive);
    assert!(runs > 0, "the cycle wrote nothing to crash in");
}

#[test]
#[cfg(unix)]
fn a_failed_write_anywhere_in_a_cycle_keeps_every_key_owed_until_it_lands() {
    let _quiet = crate::telemetry::test_client::quiet_unless_counting();
    let saved = b_pins_new();
    let step = |live: &Live| cycles(&live.a, 1);
    let points = every_failure(&saved, &step, &pins_survive);
    assert!(points > 0);
}

fn dormant_work() -> Saved {
    let (built, work) = building(true);
    let work = work.unwrap();
    let work_sync = sync_id(&built.a, &work);
    let session = without(&built.a_store.snapshot(), &work);
    built.a.shutdown();
    let a_store = store_of(session, "crash-a-dormant");
    let a = engine_on(
        built.a_dir.path(),
        a_store.clone(),
        built.a_fs.clone(),
        watched(built.a_dir.path(), &built.recorder),
        "Mac A",
    );
    {
        let mut inner = a.inner.lock();
        let stale = inner.scopes.entry(profile_scope(&work_sync)).or_default();
        stale.records.insert(
            format!("{PIN_TAB}ghost"),
            ardia_state::sync_engine::scope::SyncRecord {
                h: "0000000000001-0000-ghost".into(),
                v: serde_json::json!({"u": "https://ghost.example/"}),
                o: ("ghost".into(), 1),
            },
        );
        stale.base.insert(
            format!("{PIN_TAB}ghost"),
            "{\"u\":\"https://ghost.example/\"}".into(),
        );
    }
    a.save();
    let built = Building {
        a,
        a_store,
        ..built
    };
    built.save(Some((work, work_sync)))
}

fn readd_kept_no_old_base(at: &str, saved: &Saved, _live: &Live, again: &Relaunched) {
    let (work, work_sync) = saved.work.clone().unwrap();
    let ghost = format!("{PIN_TAB}ghost");
    let head = head_of(&again.a);
    let scope = head.scopes.get(&profile_scope(&work_sync));
    if again.store.snapshot().profiles.contains_key(&work) {
        let scope = scope.unwrap_or_else(|| panic!("{at}: Work exists but has no scope"));
        assert!(
            !scope.records.contains_key(&ghost) && !scope.base.contains_key(&ghost),
            "{at}: Work came back on its old scope"
        );
        let tombstones = scope
            .records
            .iter()
            .filter(|(k, r)| k.starts_with(PIN_TAB) && r.v.is_null())
            .count();
        assert_eq!(tombstones, 0, "{at}: Work published pin deletions");
    }
    let links = head
        .doc
        .profiles
        .values()
        .filter(|link| link.sync_id == work_sync)
        .count();
    assert!(links <= 1, "{at}: {links} links point at Work's scope");
}

#[test]
#[cfg(unix)]
fn a_crash_anywhere_in_adding_a_profile_back_never_pairs_it_with_its_old_scope() {
    let _quiet = crate::telemetry::test_client::quiet_unless_counting();
    let saved = dormant_work();
    let work_sync = saved.work.clone().unwrap().1;
    let step = move |live: &Live| {
        live.a.add_remote_profile(&work_sync);
        cycles(&live.a, 1);
    };
    let runs = every_crash(&saved, &step, &["after"], &readd_kept_no_old_base);
    assert!(runs > 0);
}

#[test]
#[cfg(unix)]
fn a_failed_write_anywhere_in_adding_a_profile_back_creates_no_profile_on_the_old_scope() {
    let _quiet = crate::telemetry::test_client::quiet_unless_counting();
    let saved = dormant_work();
    let work_sync = saved.work.clone().unwrap().1;
    let step = move |live: &Live| {
        live.a.add_remote_profile(&work_sync);
    };
    let points = every_failure(&saved, &step, &readd_kept_no_old_base);
    assert!(points > 0);
}

fn stop_kept_key_with_setup(at: &str, saved: &Saved, _live: &Live, again: &Relaunched) {
    let head = head_of(&again.a);
    if head.enabled() {
        assert!(
            saved.key_kept(),
            "{at}: sync is still on but its key is gone"
        );
        assert_ne!(
            again.a.status().state,
            ardia_ui::sync_api::SyncState::Locked,
            "{at}: sync came back locked"
        );
    } else {
        assert!(
            !saved.key_kept(),
            "{at}: sync is off but the key is still kept"
        );
        assert!(head.scopes.is_empty(), "{at}: a stopped head kept scopes");
    }
}

#[test]
#[cfg(unix)]
fn a_crash_anywhere_in_stop_keeps_the_key_exactly_while_sync_is_on() {
    let _quiet = crate::telemetry::test_client::quiet_unless_counting();
    let (built, _) = building(false);
    let saved = built.save(None);
    let step = |live: &Live| live.a.stop(false);
    let runs = every_crash(&saved, &step, &["after"], &stop_kept_key_with_setup);
    assert!(runs > 0);
}

#[test]
#[cfg(unix)]
fn a_failed_write_anywhere_in_stop_keeps_the_key_exactly_while_sync_is_on() {
    let _quiet = crate::telemetry::test_client::quiet_unless_counting();
    let (built, _) = building(false);
    let saved = built.save(None);
    let step = |live: &Live| live.a.stop(false);
    let check = |at: &str, saved: &Saved, _live: &Live, again: &Relaunched| {
        let head = head_of(&again.a);
        if head.enabled() {
            assert!(
                saved.key_kept(),
                "{at}: sync is still on but its key is gone"
            );
        } else {
            assert!(head.scopes.is_empty(), "{at}: a stopped head kept scopes");
        }
    };
    assert!(every_failure(&saved, &step, &check) > 0);
}

fn shared_work() -> (Building, ProfileId, String) {
    let (built, work) = building(true);
    let work = work.unwrap();
    let work_sync = sync_id(&built.a, &work);
    let on_b = built
        .b
        .add_remote_profile(&work_sync)
        .expect("Mac B adds Work");
    built
        .b_store
        .dispatch(Action::OpenWindow {
            kind: ardia_state::windows::WindowKind::Main,
            profile: Some(on_b.clone()),
            url: None,
            frame: None,
        })
        .unwrap();
    cycles(&built.b, 2);
    assert_eq!(
        pinned(&built.b_store, &on_b).len(),
        2,
        "Work's pins reached Mac B"
    );
    (built, on_b, work_sync)
}

#[test]
#[cfg(unix)]
fn a_profile_deleted_after_the_cycle_took_its_snapshot_publishes_no_pin_deletions() {
    let _quiet = crate::telemetry::test_client::quiet_unless_counting();
    let (built, work_on_b, _) = shared_work();
    let work = built
        .a_store
        .snapshot()
        .profiles
        .keys()
        .find(|id| id.as_str() != "default")
        .cloned()
        .unwrap();
    let store = built.a_store.clone();
    let doomed = work.clone();
    built.a.hooks.lock().snapshot_taken = Some(Box::new(move || {
        let _ = store.dispatch(Action::DeleteProfile {
            profile: doomed.clone(),
        });
    }));
    cycles(&built.a, 1);
    built.a.hooks.lock().snapshot_taken = None;
    cycles(&built.a, 1);
    cycles(&built.b, 2);
    assert!(!built.a_store.snapshot().profiles.contains_key(&work));
    assert_eq!(
        pinned(&built.b_store, &work_on_b).len(),
        2,
        "deleting Work on Mac A mid-cycle never deletes its pins on Mac B"
    );
}

#[test]
#[cfg(unix)]
fn a_profile_deleted_while_its_pins_apply_publishes_no_pin_deletions() {
    let _quiet = crate::telemetry::test_client::quiet_unless_counting();
    let (built, work_on_b, _) = shared_work();
    let work = built
        .a_store
        .snapshot()
        .profiles
        .keys()
        .find(|id| id.as_str() != "default")
        .cloned()
        .unwrap();
    pin(
        &built.b_store,
        &built.b,
        &work_on_b,
        &["https://work-three.example/"],
    );
    cycles(&built.b, 2);
    let doomed = work.clone();
    let store = built.a_store.clone();
    let once = AtomicBool::new(false);
    built.a.inner.lock().writer.wrote_ahead = Some(Box::new(move || {
        if !once.swap(true, Ordering::SeqCst) {
            let _ = store.dispatch(Action::DeleteProfile {
                profile: doomed.clone(),
            });
        }
    }));
    cycles(&built.a, 1);
    built.a.inner.lock().writer.wrote_ahead = None;
    cycles(&built.a, 1);
    cycles(&built.b, 2);
    assert!(!built.a_store.snapshot().profiles.contains_key(&work));
    assert_eq!(
        pinned(&built.b_store, &work_on_b).len(),
        3,
        "Work deleted on Mac A while its pins applied deletes none of them on Mac B"
    );
}

#[test]
fn a_deletion_is_acknowledged_only_once_a_saved_step_drops_its_link() {
    let _quiet = crate::telemetry::test_client::quiet_unless_counting();
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().to_string_lossy().into_owned();
    let dir = tempfile::tempdir().unwrap();
    let disk = Arc::new(FaultFs::default());
    let store = store_of(fresh_state(), "acks");
    let work = create_profile(&store, "Work");
    let a = engine_on(
        dir.path(),
        store.clone(),
        disk.clone(),
        Box::new(FileKeyStore::new(dir.path())),
        "Mac A",
    );
    a.turn_on(&path).unwrap();
    cycles(&a, 2);
    store
        .dispatch(Action::DeleteProfile {
            profile: work.clone(),
        })
        .unwrap();
    assert!(
        store
            .snapshot()
            .sync_retired()
            .contains(&work.as_str().to_owned())
    );
    disk.fail(true);
    cycles(&a, 3);
    assert!(
        store
            .snapshot()
            .sync_retired()
            .contains(&work.as_str().to_owned()),
        "the deletion stays listed while no saved step has dropped the link"
    );
    disk.fail(false);
    cycles(&a, 3);
    assert!(
        !store
            .snapshot()
            .sync_retired()
            .contains(&work.as_str().to_owned()),
        "a saved step without the link acknowledges it"
    );
    assert!(
        !stored_doc(dir.path())["profiles"]
            .as_object()
            .is_some_and(|links| links.contains_key(work.as_str()))
    );
}

#[test]
#[cfg(unix)]
fn a_session_mark_moves_only_after_the_step_that_holds_it_is_saved() {
    let _quiet = crate::telemetry::test_client::quiet_unless_counting();
    let saved = b_pins_new();
    let probe = saved.start(None, None);
    let before = probe.recorder.boundaries();
    let old = probe.a_store.snapshot().sync_mark().to_owned();
    cycles(&probe.a, 1);
    let points = probe.recorder.boundaries() - before;
    let moved = probe.a_store.snapshot().sync_mark() != old;
    probe.finish();
    assert!(moved, "applying Mac B's pins moves the session mark");
    for k in 0..points {
        let live = saved.start(Some(k), None);
        let old = live.a_store.snapshot().sync_mark().to_owned();
        cycles(&live.a, 1);
        let image = live.a_fs.image(Variant::Durable);
        let disk = RecordingFs::from_image(saved.a_dir.path(), &image, Recorder::default());
        let held = store::read_head_doc(&disk, saved.a_dir.path())
            .ok()
            .flatten()
            .and_then(|doc| doc.extra.get("sessionMark").cloned())
            .and_then(|mark| mark.as_str().map(str::to_owned));
        let now = live.a_store.snapshot().sync_mark().to_owned();
        assert!(
            now == old || Some(&now) == held.as_ref(),
            "crash at op {k} of {points}: the session took mark {now} that nothing on disk holds"
        );
        live.finish();
    }
}

#[test]
fn a_new_setup_never_starts_from_the_previous_setups_records() {
    let _quiet = crate::telemetry::test_client::quiet_unless_counting();
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let store = store_of(fresh_state(), "setup-a");
    let a = engine_on(
        dir.path(),
        store.clone(),
        Arc::new(RealFs),
        Box::new(FileKeyStore::new(dir.path())),
        "Mac A",
    );
    pin(&store, &a, &default_profile(), &["https://old.example/"]);
    a.turn_on(&first.path().to_string_lossy()).unwrap();
    cycles(&a, 2);
    let old_device = a.doc.lock().device_id.clone().unwrap();
    a.stop(false);
    a.turn_on(&second.path().to_string_lossy()).unwrap();
    let fresh = head_of(&a);
    assert!(fresh.scopes.is_empty(), "a new setup starts with no scopes");
    drop(fresh);
    cycles(&a, 2);
    let head = head_of(&a);
    let carried: Vec<String> = head
        .scopes
        .values()
        .flat_map(|scope| scope.records.iter())
        .filter(|(_, r)| r.o.0 == old_device)
        .map(|(k, _)| k.clone())
        .collect();
    assert!(
        carried.is_empty(),
        "records from the old setup: {carried:?}"
    );
    assert!(head.scopes.contains_key(APP_SCOPE));
}

#[test]
fn a_phrase_for_a_vanished_sync_folder_is_unavailable_not_empty() {
    let _quiet = crate::telemetry::test_client::quiet_unless_counting();
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().to_string_lossy().into_owned();
    let a_dir = tempfile::tempdir().unwrap();
    let a = engine_on(
        a_dir.path(),
        store_of(fresh_state(), "vanished-a"),
        Arc::new(RealFs),
        Box::new(FileKeyStore::new(a_dir.path())),
        "Mac A",
    );
    a.turn_on(&path).unwrap();
    let words = a.recovery_words().unwrap().join(" ");
    let b_dir = tempfile::tempdir().unwrap();
    let b = engine_on(
        b_dir.path(),
        store_of(fresh_state(), "vanished-b"),
        Arc::new(RealFs),
        Box::new(FileKeyStore::new(b_dir.path())),
        "Mac B",
    );
    let gone = folder
        .path()
        .join("unplugged-drive")
        .to_string_lossy()
        .into_owned();
    assert!(matches!(
        b.enter_phrase(&gone, &words),
        Err(ardia_ui::sync_api::PhraseProblem::Unavailable)
    ));
    let empty = tempfile::tempdir().unwrap();
    assert!(matches!(
        b.enter_phrase(&empty.path().to_string_lossy(), &words),
        Err(ardia_ui::sync_api::PhraseProblem::NoData)
    ));
    assert!(!b.enabled());
}

#[test]
fn a_join_that_cant_save_its_setup_keeps_the_previous_state_and_forgets_the_key() {
    let _quiet = crate::telemetry::test_client::quiet_unless_counting();
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().to_string_lossy().into_owned();
    let a_dir = tempfile::tempdir().unwrap();
    let a_store = store_of(fresh_state(), "join-a");
    let a = engine_on(
        a_dir.path(),
        a_store,
        Arc::new(RealFs),
        Box::new(FileKeyStore::new(a_dir.path())),
        "Mac A",
    );
    a.turn_on(&path).unwrap();
    cycles(&a, 2);
    let dir = tempfile::tempdir().unwrap();
    let disk = Arc::new(FaultFs::default());
    let b = engine_on(
        dir.path(),
        store_of(fresh_state(), "join-b"),
        disk.clone(),
        Box::new(FileKeyStore::new(dir.path())),
        "Mac B",
    );
    let before = head_of(&b).id;
    disk.fail(true);
    let words = a.recovery_words().unwrap().join(" ");
    assert!(b.enter_phrase(&path, &words).is_err());
    assert_eq!(
        head_of(&b).id,
        before,
        "nothing of the old state was cleared"
    );
    assert!(!b.enabled());
    let keys: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("sync-key-"))
        .collect();
    assert!(keys.is_empty(), "the key of the failed join is forgotten");
    disk.fail(false);
    b.enter_phrase(&path, &words).unwrap();
    assert!(b.enabled());
}

#[test]
fn a_save_racing_stop_never_brings_sync_back_on() {
    let _quiet = crate::telemetry::test_client::quiet_unless_counting();
    let folder = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let store = store_of(fresh_state(), "race-stop");
    let a = engine_on(
        dir.path(),
        store,
        Arc::new(RealFs),
        Box::new(FileKeyStore::new(dir.path())),
        "Mac A",
    );
    a.turn_on(&folder.path().to_string_lossy()).unwrap();
    cycles(&a, 2);
    let device = a.doc.lock().device_id.clone().unwrap();
    let weak = Arc::downgrade(&a);
    a.hooks.lock().retired = Some(Box::new(move || {
        let Some(racer) = weak.upgrade() else { return };
        let saving = std::thread::spawn(move || {
            for _ in 0..20 {
                racer.doc.lock().types.insert("history".into(), false);
                racer.save();
            }
        });
        saving.join().unwrap();
    }));
    a.stop(false);
    for _ in 0..5 {
        a.save();
    }
    assert!(!a.enabled());
    assert_eq!(stored_doc(dir.path())["enabled"], Value::Bool(false));
    assert_eq!(
        stored_doc(dir.path())["types"]["history"],
        Value::Bool(false)
    );
    assert!(head_of(&a).setup.is_none());
    assert!(!dir.path().join(format!("sync-key-{device}")).exists());
}

#[test]
fn a_stop_chosen_before_sync_starts_keeps_the_key_until_the_stop_is_saved() {
    let _quiet = crate::telemetry::test_client::quiet_unless_counting();
    let folder = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let store = store_of(fresh_state(), "cold-stop");
    let a = engine_on(
        dir.path(),
        store.clone(),
        Arc::new(RealFs),
        Box::new(FileKeyStore::new(dir.path())),
        "Mac A",
    );
    a.turn_on(&folder.path().to_string_lossy()).unwrap();
    cycles(&a, 2);
    let device = a.doc.lock().device_id.clone().unwrap();
    a.shutdown();
    drop(a);
    let key = dir.path().join(format!("sync-key-{device}"));
    let disk = Arc::new(FaultFs::default());
    disk.fail(true);
    let stop = [super::ui_bridge::SyncChoice::Stop];
    let keys = || -> Arc<dyn KeyStore> { Arc::new(FileKeyStore::new(dir.path())) };
    super::ui_bridge::write_choices_on(&store, keys(), disk.clone(), dir.path(), &stop, false);
    assert!(key.exists(), "the key stays while the stop isn't saved");
    assert_eq!(stored_doc(dir.path())["enabled"], Value::Bool(true));
    disk.fail(false);
    super::ui_bridge::write_choices_on(&store, keys(), disk, dir.path(), &stop, true);
    assert_eq!(stored_doc(dir.path())["enabled"], Value::Bool(false));
    assert!(!key.exists(), "the saved stop forgets the key");
}

#[test]
#[cfg(unix)]
fn a_crash_anywhere_after_a_deletion_forgets_it_only_once_the_saved_doc_dropped_its_link() {
    let _quiet = crate::telemetry::test_client::quiet_unless_counting();
    let (built, work) = building(true);
    let work = work.unwrap();
    let saved = built.save(None);
    let doomed = work.clone();
    let step = move |live: &Live| {
        let _ = live.a_store.dispatch(Action::DeleteProfile {
            profile: doomed.clone(),
        });
        cycles(&live.a, 2);
    };
    let probe = saved.start(None, None);
    let before = probe.recorder.boundaries();
    step(&probe);
    let points = probe.recorder.boundaries() - before;
    let forgotten = !probe
        .a_store
        .snapshot()
        .sync_retired()
        .contains(&work.as_str().to_owned());
    probe.finish();
    assert!(forgotten, "two cycles take the deletion and forget it");
    for k in 0..points {
        let live = saved.start(Some(k), None);
        step(&live);
        let still_listed = live
            .a_store
            .snapshot()
            .sync_retired()
            .contains(&work.as_str().to_owned());
        let image = live.a_fs.image(Variant::Durable);
        let disk = RecordingFs::from_image(saved.a_dir.path(), &image, Recorder::default());
        let linked = store::read_head_doc(&disk, saved.a_dir.path())
            .ok()
            .flatten()
            .is_some_and(|doc| doc.profiles.contains_key(work.as_str()));
        assert!(
            still_listed || !linked,
            "crash at op {k} of {points}: the session forgot the deletion while the saved doc still links it"
        );
        live.finish();
    }
}

struct StubbornKeys {
    keys: FileKeyStore,
    refuse: AtomicBool,
}

impl KeyStore for StubbornKeys {
    fn load(&self, account: &str) -> Option<Zeroizing<Vec<u8>>> {
        self.keys.load(account)
    }

    fn save(&self, secret: &[u8], account: &str) -> bool {
        self.keys.save(secret, account)
    }

    fn delete(&self, account: &str) {
        if !self.refuse.load(Ordering::Acquire) {
            self.keys.delete(account);
        }
    }
}

fn plain_engine(dir: &Path, store: Arc<BrowserStore>, name: &str) -> Arc<SyncEngine> {
    engine_on(
        dir,
        store,
        Arc::new(RealFs),
        Box::new(FileKeyStore::new(dir)),
        name,
    )
}

#[test]
fn rejoining_a_folder_whose_deletion_was_still_waiting_keeps_its_data_and_the_new_key() {
    let _quiet = crate::telemetry::test_client::quiet_unless_counting();
    let parent = tempfile::tempdir().unwrap();
    let folder = parent.path().join("Ardia Sync");
    let away = parent.path().join("moved away");
    let path = folder.to_string_lossy().into_owned();
    let dir = tempfile::tempdir().unwrap();
    let a = plain_engine(dir.path(), store_of(fresh_state(), "rejoin-a"), "Mac A");
    a.turn_on(&path).unwrap();
    cycles(&a, 2);
    let words = a.recovery_words().unwrap().join(" ");
    std::fs::rename(&folder, &away).unwrap();
    a.stop(true);
    assert!(!a.enabled());
    std::fs::rename(&away, &folder).unwrap();
    a.enter_phrase(&path, &words).unwrap();
    cycles(&a, 2);
    assert!(
        super::vault::has_sync_data(&folder),
        "the vault rejoined after a waiting deletion is kept"
    );
    assert!(a.enabled());
    assert!(a.keys.keys().is_some(), "the new setup keeps its key");
    a.shutdown();
    let again = plain_engine(dir.path(), store_of(fresh_state(), "rejoin-a2"), "Mac A");
    cycles(&again, 1);
    assert!(super::vault::has_sync_data(&folder));
    assert_ne!(again.status().state, ardia_ui::sync_api::SyncState::Locked);
}

#[test]
fn a_choice_made_after_another_writer_moved_the_saved_state_is_replayed_not_lost() {
    let _quiet = crate::telemetry::test_client::quiet_unless_counting();
    let folder = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let a = plain_engine(dir.path(), store_of(fresh_state(), "replay-a"), "Mac A");
    a.turn_on(&folder.path().to_string_lossy()).unwrap();
    cycles(&a, 2);
    edit_stored_doc(dir.path(), |doc| {
        doc.types.insert("history".into(), false);
    });
    a.set_type_synced("bookmarks", false);
    cycles(&a, 2);
    let saved = stored_doc(dir.path());
    assert_eq!(saved["types"]["bookmarks"], Value::Bool(false), "{saved}");
    assert_eq!(saved["types"]["history"], Value::Bool(false), "{saved}");
}

#[test]
fn a_profile_add_replayed_at_launch_finishes_the_steps_a_crash_cut_short() {
    let _quiet = crate::telemetry::test_client::quiet_unless_counting();
    let store = store_of(fresh_state(), "replay-add");
    let work = create_profile(&store, "Work");
    let side = create_profile(&store, "Side");
    let host = super::host::SyncHost::detached(store.clone());
    let directory = tempfile::tempdir().unwrap();
    let outside = super::outside::EngineOutside::new(
        host,
        Arc::new(FileKeyStore::new(directory.path())),
        Arc::new(super::keys::KeyState::default()),
        Arc::new(PlainFolders),
        directory.path(),
    );
    let effect = store::Effect::CreateProfile {
        profile: side.as_str().to_owned(),
        sync_id: "S".into(),
        details: serde_json::json!({
            "name": "Side", "color": "blue", "shareWith": work.as_str(),
            "topApps": false, "openTabs": true,
        }),
    };
    use super::store::Outside;
    assert_eq!(outside.run(&effect, true), store::EffectOutcome::Done);
    let state = store.snapshot();
    assert!(
        state.profiles[&side].data_id.is_some(),
        "the share step ran"
    );
    assert!(state.profiles[&side].sync_tabs, "the open tabs step ran");
}

#[test]
fn a_stop_the_disk_hasnt_confirmed_keeps_the_key_until_it_does() {
    let _quiet = crate::telemetry::test_client::quiet_unless_counting();
    let folder = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let disk = Arc::new(FaultFs::default());
    let a = engine_on(
        dir.path(),
        store_of(fresh_state(), "unsynced-stop"),
        disk.clone(),
        Box::new(FileKeyStore::new(dir.path())),
        "Mac A",
    );
    a.turn_on(&folder.path().to_string_lossy()).unwrap();
    cycles(&a, 2);
    let device = a.doc.lock().device_id.clone().unwrap();
    let key = dir.path().join(format!("sync-key-{device}"));
    disk.failing_dirs.store(true, Ordering::Release);
    assert!(
        a.stop_checked(false).is_err(),
        "an unconfirmed stop isn't reported as done"
    );
    assert!(key.exists(), "the key stays until the stop is confirmed");
    disk.failing_dirs.store(false, Ordering::Release);
    if head_of(&a).enabled() {
        assert!(a.enabled(), "a stop that didn't land leaves sync on");
        a.stop_checked(false).unwrap();
    } else {
        a.save();
    }
    a.shutdown();
    let again = engine_on(
        dir.path(),
        store_of(fresh_state(), "unsynced-stop-2"),
        disk,
        Box::new(FileKeyStore::new(dir.path())),
        "Mac A",
    );
    assert!(!again.enabled());
    assert!(!key.exists(), "once confirmed, the stop forgets the key");
}

#[test]
fn a_key_the_keychain_refused_to_delete_is_deleted_at_the_next_launch() {
    let _quiet = crate::telemetry::test_client::quiet_unless_counting();
    let folder = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let keys = StubbornKeys {
        keys: FileKeyStore::new(dir.path()),
        refuse: AtomicBool::new(true),
    };
    let a = engine_on(
        dir.path(),
        store_of(fresh_state(), "stubborn"),
        Arc::new(RealFs),
        Box::new(keys),
        "Mac A",
    );
    a.turn_on(&folder.path().to_string_lossy()).unwrap();
    cycles(&a, 2);
    let device = a.doc.lock().device_id.clone().unwrap();
    let key = dir.path().join(format!("sync-key-{device}"));
    a.stop(false);
    assert!(key.exists(), "the refused deletion leaves the key");
    a.shutdown();
    let again = plain_engine(dir.path(), store_of(fresh_state(), "stubborn-2"), "Mac A");
    assert!(!again.enabled());
    assert!(!key.exists(), "the next launch deletes it");
}

#[test]
fn turning_sync_on_gives_the_session_the_mark_the_saved_doc_holds() {
    let _quiet = crate::telemetry::test_client::quiet_unless_counting();
    let folder = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let store = store_of(fresh_state(), "first-mark");
    let a = plain_engine(dir.path(), store.clone(), "Mac A");
    a.turn_on(&folder.path().to_string_lossy()).unwrap();
    let saved = stored_doc(dir.path());
    let mark = saved["sessionMark"].as_str().unwrap().to_owned();
    assert_eq!(store.snapshot().sync_mark(), mark);
}

#[test]
fn a_waiting_cleanup_of_another_setup_in_the_same_folder_still_runs() {
    let _quiet = crate::telemetry::test_client::quiet_unless_counting();
    let parent = tempfile::tempdir().unwrap();
    let folder = parent.path().join("Ardia Sync");
    let away = parent.path().join("moved away");
    let path = folder.to_string_lossy().into_owned();
    let dir = tempfile::tempdir().unwrap();
    let a = plain_engine(dir.path(), store_of(fresh_state(), "two-chains"), "Mac A");
    a.turn_on(&path).unwrap();
    cycles(&a, 2);
    let old_chain = {
        let keys = a.keys.keys().unwrap();
        super::vault::Vault::new(&folder, keys, Arc::new(PlainFolders)).chain_path()
    };
    std::fs::rename(&folder, &away).unwrap();
    a.stop(true);
    std::fs::rename(&away, &folder).unwrap();
    a.turn_on(&path).unwrap();
    cycles(&a, 2);
    let new_chain = {
        let keys = a.keys.keys().unwrap();
        super::vault::Vault::new(&folder, keys, Arc::new(PlainFolders)).chain_path()
    };
    assert_ne!(old_chain, new_chain, "a new setup makes a new chain");
    assert!(new_chain.exists(), "the new setup's data stays");
    assert!(
        !old_chain.exists(),
        "the old setup's data the user asked to delete is gone once its folder is back"
    );
}

#[test]
fn stopping_again_before_the_first_stop_is_confirmed_reports_it_unconfirmed() {
    let _quiet = crate::telemetry::test_client::quiet_unless_counting();
    let folder = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let disk = Arc::new(FaultFs::default());
    let a = engine_on(
        dir.path(),
        store_of(fresh_state(), "stop-twice"),
        disk.clone(),
        Box::new(FileKeyStore::new(dir.path())),
        "Mac A",
    );
    a.turn_on(&folder.path().to_string_lossy()).unwrap();
    cycles(&a, 2);
    disk.failing_current_flush.store(true, Ordering::Release);
    let first = a.stop_checked(false);
    assert!(!a.enabled(), "the stop's generation landed");
    assert!(first.is_err(), "but it isn't confirmed");
    assert!(
        a.stop_checked(false).is_err(),
        "a second stop doesn't claim the unconfirmed first one is done"
    );
    disk.failing_current_flush.store(false, Ordering::Release);
    if a.enabled() {
        a.stop_checked(false).unwrap();
    }
    assert!(
        a.stop_checked(false).is_ok(),
        "once confirmed, stopping again is done"
    );
}

#[test]
fn a_cleanup_left_waiting_for_the_data_now_in_use_never_runs_at_launch() {
    let _quiet = crate::telemetry::test_client::quiet_unless_counting();
    let folder = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let a = plain_engine(
        dir.path(),
        store_of(fresh_state(), "launch-cleanup"),
        "Mac A",
    );
    a.turn_on(&folder.path().to_string_lossy()).unwrap();
    cycles(&a, 2);
    let device = a.doc.lock().device_id.clone().unwrap();
    let chain = super::vault::Vault::new(
        folder.path(),
        a.keys.keys().unwrap(),
        Arc::new(PlainFolders),
    )
    .chain_path();
    a.shutdown();
    drop(a);
    {
        let handle = store::shared(dir.path(), Arc::new(RealFs)).unwrap();
        let mut sync = handle.lock();
        let base = sync.head().id;
        let setup = sync.head().setup.clone();
        sync.commit(
            base,
            Txn {
                setup,
                effects: vec![store::Effect::DeleteChain {
                    folder: folder.path().to_string_lossy().into_owned(),
                    device,
                }],
                ..Txn::default()
            },
        )
        .unwrap();
        sync.close();
    }
    let again = plain_engine(
        dir.path(),
        store_of(fresh_state(), "launch-cleanup-2"),
        "Mac A",
    );
    assert!(again.enabled());
    assert!(chain.exists(), "the data this setup uses stays");
}

#[test]
fn a_stale_reload_keeps_the_rebase_that_protects_the_pins() {
    let _quiet = crate::telemetry::test_client::quiet_unless_counting();
    let folder = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let a = plain_engine(dir.path(), store_of(fresh_state(), "stale-rebase"), "Mac A");
    a.turn_on(&folder.path().to_string_lossy()).unwrap();
    cycles(&a, 2);
    {
        let mut inner = a.inner.lock();
        let names = vec![APP_SCOPE.to_owned()];
        let super::Inner { doc, scopes, .. } = &mut *inner;
        super::session_marks::owe_rebase(&mut doc.lock(), scopes, &names);
    }
    edit_stored_doc(dir.path(), |doc| {
        doc.types.insert("history".into(), false);
    });
    a.save();
    let inner = a.inner.lock();
    assert!(
        inner.scopes[APP_SCOPE].rebase.is_some(),
        "the scope still rebases after the reload"
    );
    assert!(
        !super::session_marks::rebase_scopes(&inner.doc.lock()).is_empty() || {
            let head = inner.writer.head().unwrap();
            head.scopes[APP_SCOPE].rebase.is_some()
        }
    );
}

#[test]
fn a_choice_saved_at_quit_never_runs_a_cleanup_for_the_data_in_use() {
    let _quiet = crate::telemetry::test_client::quiet_unless_counting();
    let folder = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let store = store_of(fresh_state(), "quit-cleanup");
    let a = plain_engine(dir.path(), store.clone(), "Mac A");
    a.turn_on(&folder.path().to_string_lossy()).unwrap();
    cycles(&a, 2);
    let device = a.doc.lock().device_id.clone().unwrap();
    let chain = super::vault::Vault::new(
        folder.path(),
        a.keys.keys().unwrap(),
        Arc::new(PlainFolders),
    )
    .chain_path();
    a.shutdown();
    drop(a);
    {
        let handle = store::shared(dir.path(), Arc::new(RealFs)).unwrap();
        let mut sync = handle.lock();
        let base = sync.head().id;
        let setup = sync.head().setup.clone();
        sync.commit(
            base,
            Txn {
                setup,
                effects: vec![store::Effect::DeleteChain {
                    folder: folder.path().to_string_lossy().into_owned(),
                    device,
                }],
                ..Txn::default()
            },
        )
        .unwrap();
        sync.close();
    }
    let choice = [super::ui_bridge::SyncChoice::Type("history".into(), false)];
    super::ui_bridge::write_choices_on(
        &store,
        Arc::new(FileKeyStore::new(dir.path())),
        Arc::new(RealFs),
        dir.path(),
        &choice,
        true,
    );
    assert!(
        chain.exists(),
        "saving a choice at quit leaves the data in use alone"
    );
    assert_eq!(
        stored_doc(dir.path())["types"]["history"],
        Value::Bool(false)
    );
}

#[test]
fn a_cycle_that_outlived_its_setup_writes_nothing_into_the_new_one() {
    let _quiet = crate::telemetry::test_client::quiet_unless_counting();
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let a = plain_engine(dir.path(), store_of(fresh_state(), "outlived"), "Mac A");
    a.turn_on(&first.path().to_string_lossy()).unwrap();
    cycles(&a, 2);
    let old_device = a.doc.lock().device_id.clone().unwrap();
    let weak = Arc::downgrade(&a);
    let second_path = second.path().to_string_lossy().into_owned();
    a.hooks.lock().vault_taken = Some(Box::new(move || {
        let Some(engine) = weak.upgrade() else { return };
        let path = second_path.clone();
        std::thread::spawn(move || engine.turn_on(&path).unwrap())
            .join()
            .unwrap();
    }));
    cycles(&a, 1);
    a.hooks.lock().vault_taken = None;
    let new_device = a.doc.lock().device_id.clone().unwrap();
    let head = head_of(&a);
    let carried: Vec<String> = head
        .scopes
        .values()
        .flat_map(|scope| scope.records.iter())
        .filter(|(_, r)| r.o.0 != new_device)
        .map(|(k, _)| k.clone())
        .collect();
    assert!(
        carried.is_empty(),
        "records from an earlier setup ({old_device}) reached the new one: {carried:?}"
    );
}

#[test]
#[cfg(unix)]
fn a_rejected_re_add_keeps_the_choices_still_waiting_to_be_saved() {
    let _quiet = crate::telemetry::test_client::quiet_unless_counting();
    let folder = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let disk = Arc::new(FaultFs::default());
    let store = store_of(fresh_state(), "readd-keep");
    let work = create_profile(&store, "Work");
    let a = engine_on(
        dir.path(),
        store.clone(),
        disk.clone(),
        Box::new(FileKeyStore::new(dir.path())),
        "Mac A",
    );
    a.turn_on(&folder.path().to_string_lossy()).unwrap();
    cycles(&a, 2);
    let work_sync = sync_id(&a, &work);
    let session = without(&store.snapshot(), &work);
    a.shutdown();
    drop(a);
    let store = store_of(session, "readd-keep-2");
    let a = engine_on(
        dir.path(),
        store,
        disk.clone(),
        Box::new(FileKeyStore::new(dir.path())),
        "Mac A",
    );
    cycles(&a, 1);
    disk.fail(true);
    a.edit_doc(|doc, _| doc.types.insert("bookmarks".into(), false) != Some(false));
    disk.fail(false);
    edit_stored_doc(dir.path(), |doc| {
        doc.types.insert("history".into(), false);
    });
    let _ = a.add_remote_profile(&work_sync);
    a.save();
    let saved = stored_doc(dir.path());
    assert_eq!(saved["types"]["bookmarks"], Value::Bool(false), "{saved}");
    assert_eq!(saved["types"]["history"], Value::Bool(false), "{saved}");
}

#[test]
fn replaying_a_link_choice_keeps_the_other_choice_saved_on_that_link() {
    let link = |enabled: bool, retire: bool| {
        let mut extra = serde_json::Map::new();
        if retire {
            extra.insert("tabsRetire".into(), Value::Bool(true));
        }
        ardia_state::sync::ProfileLink {
            sync_id: "S".into(),
            enabled,
            extra,
        }
    };
    let doc = |enabled: bool, retire: bool| {
        let mut doc = SyncDoc::default();
        doc.profiles.insert("p".into(), link(enabled, retire));
        doc
    };
    let out = super::commits::replay_edits(&doc(true, false), &doc(false, false), &doc(true, true));
    let merged = &out.profiles["p"];
    assert!(!merged.enabled, "my choice is replayed");
    assert_eq!(
        merged.extra.get("tabsRetire"),
        Some(&Value::Bool(true)),
        "the newer saved choice on the same link stays"
    );
    let gone =
        super::commits::replay_edits(&doc(true, false), &doc(false, false), &SyncDoc::default());
    assert!(
        gone.profiles.is_empty(),
        "a link the newer state removed stays removed"
    );
}

#[test]
fn a_stop_overlapping_one_that_fails_reports_the_failure() {
    let _quiet = crate::telemetry::test_client::quiet_unless_counting();
    let folder = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let disk = Arc::new(FaultFs::default());
    let a = engine_on(
        dir.path(),
        store_of(fresh_state(), "overlap-stop"),
        disk.clone(),
        Box::new(FileKeyStore::new(dir.path())),
        "Mac A",
    );
    a.turn_on(&folder.path().to_string_lossy()).unwrap();
    cycles(&a, 2);
    let second = Arc::new(parking_lot::Mutex::new(None));
    {
        let weak = Arc::downgrade(&a);
        let second = second.clone();
        let disk = disk.clone();
        a.hooks.lock().retired = Some(Box::new(move || {
            let Some(engine) = weak.upgrade() else { return };
            disk.fail(true);
            *second.lock() = Some(std::thread::spawn(move || engine.stop_checked(false)));
            std::thread::sleep(std::time::Duration::from_millis(100));
        }));
    }
    let first = a.stop_checked(false);
    let second = second.lock().take().unwrap().join().unwrap();
    disk.fail(false);
    assert!(first.is_err());
    assert!(a.enabled(), "the failed stop leaves sync on");
    assert!(
        second.is_err(),
        "the overlapping stop doesn't claim success"
    );
}
