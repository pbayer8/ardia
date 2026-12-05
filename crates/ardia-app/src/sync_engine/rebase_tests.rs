use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use ardia_state::actions::Action;
use ardia_state::ids::IdGen;
use ardia_state::model::TabPin;
use ardia_state::persistence::session::{LoadOptions, SessionData};
use ardia_state::{BrowserState, BrowserStore, ProfileId};
use ardia_ui::sync_api::SyncState;
use serde_json::Value;

use super::SyncEngine;
use super::adapters::DeviceDetails;
use super::adapters::pinned::PIN_TAB;
use super::crash_tests::{FaultFs, edit_stored_doc, stored_doc};
use super::keys::FileKeyStore;
use super::profile_scope;
use super::session_marks::session_mark;
use super::store::codec::LOCK;
use super::store::{Durable, RealFs, store_root};
use super::vault::PlainFolders;

struct Mac {
    engine: Arc<SyncEngine>,
    store: Arc<BrowserStore>,
    data: tempfile::TempDir,
    name: String,
    _quiet: Option<ardia_telemetry::counts::CountingNothing>,
}

pub(super) fn store_of(state: BrowserState, launch: &str) -> Arc<BrowserStore> {
    Arc::new(BrowserStore::in_memory(state, IdGen::with_launch(launch)))
}

pub(super) fn fresh_state() -> BrowserState {
    BrowserState::from_session(
        SessionData::fresh(LoadOptions::default()),
        1_795_000_000_000,
    )
}

fn engine_for(data: &std::path::Path, store: Arc<BrowserStore>, name: &str) -> Arc<SyncEngine> {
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

fn shut_down(engine: &SyncEngine, wait: Duration) -> Result<(), String> {
    let again = engine.quitting.load(Ordering::Acquire);
    let settled = engine.shutdown_by(Instant::now() + wait);
    if settled.finished && (settled.succeeded || again) {
        return Ok(());
    }
    Err(format!(
        "the engine didn't shut down cleanly within {wait:?}: settled and closed its store {}, saved its state {}, so its sync store may still be open",
        settled.finished, settled.succeeded,
    ))
}

fn reopened(engine: &SyncEngine) -> Result<(), String> {
    let status = engine.status();
    if status.state != SyncState::Stalled {
        return Ok(());
    }
    Err(format!(
        "the relaunched engine stalled opening its saved sync state: {}",
        status.error.as_deref().unwrap_or("no reason given"),
    ))
}

fn mac(name: &str) -> Mac {
    let quiet = crate::telemetry::test_client::quiet_unless_counting();
    let data = tempfile::tempdir().unwrap();
    let store = store_of(fresh_state(), name);
    let engine = engine_for(data.path(), store.clone(), name);
    Mac {
        engine,
        store,
        data,
        name: name.to_owned(),
        _quiet: quiet,
    }
}

impl Mac {
    fn cycle(&self) {
        self.engine.run_cycle_now(false, false);
    }

    fn cycles(&self, n: usize) {
        for _ in 0..n {
            self.cycle();
        }
    }

    fn session(&self) -> BrowserState {
        (*self.store.snapshot()).clone()
    }

    fn relaunch(&mut self, session: BrowserState, launch: &str) {
        if let Err(why) = shut_down(&self.engine, super::QUIT_WAIT) {
            panic!("relaunching {}: {why}", self.name);
        }
        self.store = store_of(session, launch);
        self.engine = engine_for(self.data.path(), self.store.clone(), &self.name);
        if let Err(why) = reopened(&self.engine) {
            panic!("relaunching {}: {why}", self.name);
        }
    }

    fn quit(&self) {
        if let Err(why) = shut_down(&self.engine, super::QUIT_WAIT) {
            panic!("quitting {}: {why}", self.name);
        }
    }

    fn saved_state(&self) -> String {
        let status = self.engine.status();
        let inner = self.engine.inner.lock();
        format!(
            "sync state {:?}, status error {:?}, open problem {:?}, saved state initialized {}",
            status.state,
            status.error,
            inner.writer.problem(),
            inner.writer.initialized(),
        )
    }

    fn create_profile(&self, name: &str) -> ProfileId {
        self.store
            .dispatch(Action::CreateProfile {
                name: name.to_owned(),
                color: None,
                icon: None,
            })
            .unwrap()
            .profile
            .unwrap()
    }

    fn pin(&self, urls: &[&str], profile: &ProfileId) {
        for url in urls {
            let before = self.store.snapshot();
            let window = self
                .store
                .dispatch(Action::OpenWindow {
                    kind: ardia_state::windows::WindowKind::Main,
                    profile: Some(profile.clone()),
                    url: Some((*url).to_owned()),
                    frame: None,
                })
                .unwrap()
                .window
                .unwrap();
            let tab = self.store.snapshot().windows[&window]
                .tab_ids
                .iter()
                .find(|id| self.store.snapshot().tabs[*id].url == *url)
                .cloned()
                .unwrap();
            self.store
                .dispatch(Action::SetPin {
                    tab,
                    pin: Some(TabPin::Row),
                })
                .unwrap();
            self.engine
                .note_pin_choices(&before, &self.store.snapshot());
        }
    }

    fn open_window(&self, profile: &ProfileId) {
        self.store
            .dispatch(Action::OpenWindow {
                kind: ardia_state::windows::WindowKind::Main,
                profile: Some(profile.clone()),
                url: None,
                frame: None,
            })
            .unwrap();
    }

    fn pinned_urls(&self, profile: &ProfileId) -> Vec<String> {
        let state = self.store.snapshot();
        let mut urls: BTreeSet<String> = state
            .tabs
            .values()
            .filter(|t| &t.profile_id == profile && t.pin.is_some())
            .map(|t| t.pinned_url.clone().unwrap_or_else(|| t.url.clone()))
            .collect();
        if let Some(parked) = state.persisted.parked_pins.get(profile) {
            urls.extend(parked.tabs.iter().map(|t| t.snapshot.url.clone()));
        }
        urls.into_iter().collect()
    }

    fn sync_id(&self, profile: &ProfileId) -> Option<String> {
        self.engine
            .doc
            .lock()
            .profiles
            .get(profile.as_str())
            .map(|l| l.sync_id.clone())
    }

    fn pin_tombstones(&self) -> usize {
        self.engine
            .inner
            .lock()
            .scopes
            .values()
            .flat_map(|s| s.records.iter())
            .filter(|(k, r)| k.starts_with(PIN_TAB) && r.v.is_null())
            .count()
    }

    fn doc_on_disk(&self) -> Value {
        stored_doc(self.data.path())
    }

    fn remote_names(&self) -> Vec<String> {
        self.engine
            .published()
            .view
            .remote_profiles
            .iter()
            .map(|p| p.name.clone())
            .collect()
    }
}

pub(super) fn without(session: &BrowserState, profile: &ProfileId) -> BrowserState {
    let mut state = session.clone();
    Arc::make_mut(&mut state.profiles).shift_remove(profile);
    Arc::make_mut(&mut state.profile_order).retain(|p| p != profile);
    let gone: Vec<_> = state
        .tabs
        .iter()
        .filter(|(_, t)| &t.profile_id == profile)
        .map(|(id, _)| id.clone())
        .collect();
    for id in gone {
        Arc::make_mut(&mut state.tabs).shift_remove(&id);
    }
    let windows: Vec<_> = state
        .windows
        .iter()
        .filter(|(_, w)| &w.profile_id == profile)
        .map(|(id, _)| id.clone())
        .collect();
    for id in windows {
        Arc::make_mut(&mut state.windows).shift_remove(&id);
        Arc::make_mut(&mut state.window_order).retain(|w| *w != id);
        Arc::make_mut(&mut state.focus_order).retain(|w| *w != id);
    }
    state
}

fn turn_on(mac: &Mac, folder: &tempfile::TempDir) -> String {
    let path = folder.path().to_string_lossy().into_owned();
    mac.engine.turn_on(&path).unwrap();
    mac.cycles(2);
    path
}

fn join(mac: &Mac, path: &str, words: &[String]) {
    mac.engine.enter_phrase(path, &words.join(" ")).unwrap();
    mac.cycles(2);
}

fn taken(field: &str) -> u64 {
    ardia_telemetry::counts::take(ardia_telemetry::consent_now().as_ref())
        .get(field)
        .and_then(Value::as_u64)
        .unwrap_or(0)
}

pub(super) fn default_profile() -> ProfileId {
    ProfileId::new("default")
}

#[test]
#[cfg(unix)]
fn a_profile_missing_from_the_session_at_launch_keeps_its_link_is_offered_back_and_lines_up_again()
{
    let started = crate::telemetry::test_client::start(true);
    taken("sync_profiles_missing_here");
    let folder = tempfile::tempdir().unwrap();
    let mut a = mac("missing-a");
    let work = a.create_profile("Work");
    turn_on(&a, &folder);
    let work_sync = a.sync_id(&work).expect("Work is linked");
    let full = a.session();
    a.relaunch(without(&full, &work), "missing-2");
    assert_eq!(
        taken("sync_profiles_missing_here"),
        1,
        "the launch counts the synced profile missing here"
    );
    a.cycle();
    assert_eq!(
        a.doc_on_disk()["profiles"][work.as_str()]["syncId"],
        Value::String(work_sync.clone()),
        "the link stays in sync.json"
    );
    assert_eq!(
        a.remote_names(),
        vec!["Work".to_owned()],
        "Work is offered as Add to This Mac"
    );
    let mut back = full;
    let mark = a.store.snapshot().sync_mark().to_owned();
    Arc::make_mut(&mut back.persisted)
        .extra
        .insert("syncMark".into(), Value::String(mark));
    a.relaunch(back, "missing-3");
    a.cycle();
    assert_eq!(
        a.sync_id(&work).as_deref(),
        Some(work_sync.as_str()),
        "Work syncs under the same id when the session has it again"
    );
    assert!(a.remote_names().is_empty());
    drop(started);
}

#[test]
#[cfg(unix)]
fn adding_a_missing_profile_back_from_sync_gives_it_its_old_id() {
    let folder = tempfile::tempdir().unwrap();
    let mut a = mac("readd-a");
    let work = a.create_profile("Work");
    turn_on(&a, &folder);
    let work_sync = a.sync_id(&work).unwrap();
    a.relaunch(without(&a.session(), &work), "readd-2");
    a.cycle();
    let added = a.engine.add_remote_profile(&work_sync);
    assert_eq!(
        added.as_ref(),
        Some(&work),
        "the profile comes back under its old id"
    );
    assert_eq!(
        a.doc_on_disk()["profiles"][work.as_str()]["syncId"],
        Value::String(work_sync)
    );
}

#[test]
#[cfg(unix)]
fn a_profile_added_back_under_a_new_id_leaves_one_link_to_its_scope() {
    let folder = tempfile::tempdir().unwrap();
    let mut a = mac("fallback-a");
    let work = a.create_profile("Work");
    turn_on(&a, &folder);
    let work_sync = a.sync_id(&work).unwrap();
    let mut session = without(&a.session(), &work);
    Arc::make_mut(&mut session.persisted)
        .orphaned_profile_data
        .push(work.as_str().to_owned());
    a.relaunch(session, "fallback-2");
    let added = a.engine.add_remote_profile(&work_sync).unwrap();
    assert_ne!(added, work, "the old id's data is waiting to be deleted");
    let links = |a: &Mac| -> Vec<String> {
        a.engine
            .doc
            .lock()
            .profiles
            .iter()
            .filter(|(_, l)| l.sync_id == work_sync)
            .map(|(id, _)| id.clone())
            .collect()
    };
    assert_eq!(
        links(&a),
        vec![added.as_str().to_owned()],
        "one link, under the new id"
    );
    a.cycle();
    assert_eq!(links(&a), vec![added.as_str().to_owned()]);
}

#[test]
#[cfg(unix)]
fn deleting_a_profile_on_this_mac_still_takes_it_out_of_sync() {
    let folder = tempfile::tempdir().unwrap();
    let a = mac("deleted-a");
    let work = a.create_profile("Work");
    turn_on(&a, &folder);
    a.store
        .dispatch(Action::DeleteProfile {
            profile: work.clone(),
        })
        .unwrap();
    a.cycle();
    assert!(
        a.engine.doc.lock().profiles.get(work.as_str()).is_none(),
        "the link goes once the profile is deleted here"
    );
    assert!(
        a.remote_names().contains(&"Work".to_owned()),
        "and Work stays on the other devices, offered to add again"
    );
}

#[test]
#[cfg(unix)]
fn a_session_restored_from_an_older_copy_publishes_no_pin_deletions_and_gets_the_newer_pins_back() {
    let started = crate::telemetry::test_client::start(true);
    taken("sync_session_rebases");
    let folder = tempfile::tempdir().unwrap();
    let mut a = mac("older-a");
    let me = default_profile();
    a.pin(&["https://one.example/"], &me);
    let path = turn_on(&a, &folder);
    let older = a.session();
    a.relaunch(a.session(), "older-a2");
    a.pin(&["https://two.example/", "https://three.example/"], &me);
    a.cycles(2);
    let all = vec![
        "https://one.example/".to_owned(),
        "https://three.example/".to_owned(),
        "https://two.example/".to_owned(),
    ];
    assert_eq!(a.pinned_urls(&me), all);
    let b = mac("older-b");
    b.open_window(&me);
    join(&b, &path, &a.engine.recovery_words().unwrap());
    b.cycles(2);
    assert_eq!(b.pinned_urls(&me), all, "B has every pin");
    taken("sync_session_rebases");

    a.relaunch(older, "older-a3");
    assert_eq!(
        taken("sync_session_rebases"),
        1,
        "the launch counts the rebase"
    );
    a.cycles(2);
    assert_eq!(
        a.pinned_urls(&me),
        all,
        "the pins the older session lacked come back"
    );
    assert_eq!(
        a.pin_tombstones(),
        0,
        "no pin is deleted for the other Macs"
    );
    b.cycle();
    assert_eq!(b.pinned_urls(&me), all, "B keeps every pin");
    drop(started);
}

#[test]
#[cfg(unix)]
fn a_backup_from_the_same_launch_older_than_the_pins_synced_since_publishes_no_pin_deletions() {
    let folder = tempfile::tempdir().unwrap();
    let mut a = mac("same-a");
    let me = default_profile();
    a.pin(&["https://one.example/"], &me);
    let path = turn_on(&a, &folder);
    let backup = a.session();
    a.pin(&["https://two.example/", "https://three.example/"], &me);
    a.cycles(2);
    assert_ne!(
        a.store.snapshot().sync_mark(),
        backup.sync_mark(),
        "the session's mark moved on with what sync saved"
    );
    let b = mac("same-b");
    b.open_window(&me);
    join(&b, &path, &a.engine.recovery_words().unwrap());
    b.cycles(2);
    a.relaunch(backup, "same-a2");
    a.cycle();
    let all = vec![
        "https://one.example/".to_owned(),
        "https://three.example/".to_owned(),
        "https://two.example/".to_owned(),
    ];
    assert_eq!(a.pinned_urls(&me), all);
    assert_eq!(
        a.pin_tombstones(),
        0,
        "no pin is deleted for the other Macs"
    );
    b.cycle();
    assert_eq!(b.pinned_urls(&me), all);
}

#[test]
#[cfg(unix)]
fn a_rebase_cut_short_right_after_launch_still_runs_on_the_next_launch() {
    let folder = tempfile::tempdir().unwrap();
    let mut a = mac("cut-a");
    let me = default_profile();
    a.pin(&["https://one.example/"], &me);
    let path = turn_on(&a, &folder);
    let older = a.session();
    a.pin(&["https://two.example/", "https://three.example/"], &me);
    a.cycles(2);
    let b = mac("cut-b");
    b.open_window(&me);
    join(&b, &path, &a.engine.recovery_words().unwrap());
    b.cycles(2);
    a.relaunch(older.clone(), "cut-a3");
    let on_disk = a.doc_on_disk();
    assert_ne!(
        on_disk["sessionMark"].as_str(),
        Some(a.store.snapshot().sync_mark()),
        "the launch doesn't make the marks match; only the rebase's own progress does"
    );
    a.relaunch(older, "cut-a4");
    a.cycle();
    assert_eq!(
        a.pinned_urls(&me),
        vec![
            "https://one.example/".to_owned(),
            "https://three.example/".to_owned(),
            "https://two.example/".to_owned(),
        ],
        "the rebase picks up where it stopped"
    );
    assert_eq!(a.pin_tombstones(), 0);
}

#[test]
#[cfg(unix)]
fn the_first_launch_with_a_sync_base_but_no_mark_rebases_a_session_without_the_newer_pins() {
    let folder = tempfile::tempdir().unwrap();
    let mut a = mac("legacy-a");
    let me = default_profile();
    a.pin(&["https://one.example/"], &me);
    turn_on(&a, &folder);
    let older = a.session();
    a.pin(&["https://two.example/"], &me);
    a.cycles(2);
    a.quit();
    edit_stored_doc(a.data.path(), |doc| {
        doc.extra.shift_remove("sessionMark");
    });
    let mut session = older;
    Arc::make_mut(&mut session.persisted)
        .extra
        .shift_remove("syncMark");
    a.relaunch(session, "legacy-a2");
    assert!(
        session_mark(&a.engine.doc.lock()).is_some(),
        "sync.json takes a mark at once"
    );
    a.cycle();
    assert_eq!(
        a.pinned_urls(&me),
        vec![
            "https://one.example/".to_owned(),
            "https://two.example/".to_owned()
        ]
    );
    assert_eq!(a.pin_tombstones(), 0);
}

#[test]
#[cfg(unix)]
fn a_profile_added_back_keeps_its_scope_sequence_so_the_other_mac_takes_its_next_edit() {
    let folder = tempfile::tempdir().unwrap();
    let mut a = mac("queued-a");
    let work = a.create_profile("Work");
    let path = turn_on(&a, &folder);
    let work_sync = a.sync_id(&work).unwrap();
    a.pin(&["https://one.example/"], &work);
    a.cycles(2);
    let b = mac("queued-b");
    join(&b, &path, &a.engine.recovery_words().unwrap());
    let work_b = b.engine.add_remote_profile(&work_sync).unwrap();
    b.open_window(&work_b);
    b.cycles(2);
    assert_eq!(
        b.pinned_urls(&work_b),
        vec!["https://one.example/".to_owned()]
    );

    a.relaunch(without(&a.session(), &work), "queued-a2");
    a.cycle();
    assert_eq!(a.engine.add_remote_profile(&work_sync), Some(work.clone()));
    a.open_window(&work);
    a.cycles(2);
    assert_eq!(
        a.pinned_urls(&work),
        vec!["https://one.example/".to_owned()]
    );
    a.pin(&["https://two.example/"], &work);
    a.cycles(2);
    b.cycles(2);
    assert_eq!(
        b.pinned_urls(&work_b),
        vec![
            "https://one.example/".to_owned(),
            "https://two.example/".to_owned()
        ],
        "the pin made after adding Work back reaches the other Mac"
    );
    let scope = profile_scope(&work_sync);
    assert!(a.engine.inner.lock().scopes.contains_key(&scope));
}

fn links_to(mac: &Mac, sync_id: &str) -> Vec<String> {
    mac.engine
        .doc
        .lock()
        .profiles
        .iter()
        .filter(|(_, l)| l.sync_id == sync_id)
        .map(|(id, _)| id.clone())
        .collect()
}

#[test]
#[cfg(unix)]
fn a_profile_deleted_while_sync_is_busy_or_closed_reaches_sync_through_the_session() {
    let folder = tempfile::tempdir().unwrap();
    let mut a = mac("busy-a");
    let work = a.create_profile("Work");
    turn_on(&a, &folder);
    let work_sync = a.sync_id(&work).unwrap();
    let (done, finished) = std::sync::mpsc::channel();
    {
        let _busy = a.engine.inner.lock();
        let store = a.store.clone();
        let deleting = work.clone();
        std::thread::spawn(move || {
            let _ = store.dispatch(Action::DeleteProfile { profile: deleting });
            let _ = done.send(());
        });
        assert!(
            finished
                .recv_timeout(std::time::Duration::from_secs(2))
                .is_ok(),
            "deleting a profile never waits on a running cycle"
        );
    }
    a.relaunch(a.session(), "busy-a2");
    assert_eq!(links_to(&a, &work_sync).len(), 1, "no cycle has run yet");
    a.cycle();
    assert!(
        links_to(&a, &work_sync).is_empty(),
        "the deletion saved with the session retires the link on the next launch"
    );
    assert!(a.remote_names().contains(&"Work".to_owned()));
    assert!(
        a.store
            .snapshot()
            .sync_retired()
            .contains(&work.as_str().to_owned())
    );
    a.cycle();
    assert!(
        a.store.snapshot().sync_retired().is_empty(),
        "once the link is gone, the session forgets the deletion"
    );
}

#[test]
#[cfg(unix)]
fn adding_through_a_link_that_is_still_retiring_is_refused_and_keeps_one_link() {
    let folder = tempfile::tempdir().unwrap();
    let mut a = mac("retiring-a");
    let work = a.create_profile("Work");
    let side = a.create_profile("Side");
    a.store
        .dispatch(Action::ShareProfileData {
            profile: side.clone(),
            with: work.clone(),
        })
        .unwrap();
    turn_on(&a, &folder);
    a.cycles(2);
    let work_sync = a.sync_id(&work).unwrap();
    let side_sync = a.sync_id(&side).unwrap();
    a.relaunch(without(&a.session(), &side), "retiring-a2");
    a.cycle();
    assert_eq!(
        links_to(&a, &work_sync),
        vec![work.as_str().to_owned()],
        "Work's link was already missing after the relaunch and its cycle: {}",
        a.saved_state(),
    );
    a.engine.set_profile_synced(&work, false);
    assert_eq!(
        a.engine.add_remote_profile(&work_sync),
        None,
        "Work's link is still retiring"
    );
    assert_eq!(
        a.engine.add_remote_profile(&side_sync),
        None,
        "Side shares Work's data, so it waits for Work's retirement too"
    );
    assert_eq!(
        links_to(&a, &work_sync),
        vec![work.as_str().to_owned()],
        "after Work's turn-off and the refused adds: {}",
        a.saved_state(),
    );
    assert_eq!(
        links_to(&a, &side_sync),
        vec![side.as_str().to_owned()],
        "after Work's turn-off and the refused adds: {}",
        a.saved_state(),
    );
}

#[test]
#[cfg(unix)]
fn a_relaunch_that_cannot_open_the_saved_state_says_why() {
    let folder = tempfile::tempdir().unwrap();
    let a = mac("busy-store-a");
    turn_on(&a, &folder);
    assert_eq!(reopened(&a.engine), Ok(()));
    a.quit();
    let held_like_a_forked_child = RealFs.lock(&store_root(a.data.path()).join(LOCK)).unwrap();
    let relaunched = engine_for(
        a.data.path(),
        store_of(a.session(), "busy-store-a2"),
        &a.name,
    );
    let why = reopened(&relaunched).unwrap_err();
    assert!(
        why.contains("another copy of Ardia is using this sync state"),
        "{why}"
    );
    assert!(why.contains("relaunched engine stalled"), "{why}");
    drop(held_like_a_forked_child);
    relaunched.shutdown();
}

#[test]
fn a_relaunch_whose_engine_is_still_busy_says_it_did_not_shut_down() {
    let folder = tempfile::tempdir().unwrap();
    let a = mac("unsettled-a");
    turn_on(&a, &folder);
    let why = {
        let _busy = a.engine.inner.lock();
        shut_down(&a.engine, Duration::from_millis(50)).unwrap_err()
    };
    assert!(why.contains("didn't shut down cleanly"), "{why}");
    assert!(why.contains("closed its store false"), "{why}");
}

#[test]
#[cfg(unix)]
fn a_session_backed_apply_the_app_never_answered_keeps_its_rebase_open() {
    let folder = tempfile::tempdir().unwrap();
    let a = mac("unanswered-a");
    let path = turn_on(&a, &folder);
    let b = mac("unanswered-b");
    join(&b, &path, &a.engine.recovery_words().unwrap());
    b.cycles(2);
    a.store
        .dispatch(Action::UpdateSettings {
            patch: ardia_state::settings::SettingsPatch::new().set("searchEngine", "duckduckgo"),
            from_sync: false,
        })
        .unwrap();
    a.cycles(2);
    {
        let mut inner = b.engine.inner.lock();
        let names = vec![super::APP_SCOPE.to_owned()];
        let super::Inner { doc, scopes, .. } = &mut *inner;
        super::session_marks::owe_rebase(&mut doc.lock(), scopes, &names);
    }
    b.engine
        .host
        .unanswered
        .store(1_000, std::sync::atomic::Ordering::Release);
    b.cycle();
    let rebase = |mac: &Mac| {
        mac.engine
            .inner
            .lock()
            .scopes
            .get(super::APP_SCOPE)
            .and_then(|s| s.rebase.clone())
            .unwrap_or_default()
    };
    assert!(
        !rebase(&b).iter().any(|p| p == "set:"),
        "the settings rebase isn't finished by an apply the app never took"
    );
    b.engine
        .host
        .unanswered
        .store(0, std::sync::atomic::Ordering::Release);
    b.cycle();
    assert_eq!(
        b.store.snapshot().settings.get("searchEngine"),
        Some(serde_json::json!("duckduckgo"))
    );
    assert!(rebase(&b).iter().any(|p| p == "set:"));
}

#[test]
#[cfg(unix)]
fn a_profile_added_back_journals_its_scope_whole_so_a_crash_keeps_no_stale_record() {
    let folder = tempfile::tempdir().unwrap();
    let mut a = mac("whole-a");
    let work = a.create_profile("Work");
    turn_on(&a, &folder);
    let work_sync = a.sync_id(&work).unwrap();
    a.relaunch(without(&a.session(), &work), "whole-a2");
    let scope = profile_scope(&work_sync);
    {
        let mut inner = a.engine.inner.lock();
        let stale = inner.scopes.entry(scope.clone()).or_default();
        stale.records.insert(
            format!("{PIN_TAB}ghost"),
            ardia_state::sync_engine::scope::SyncRecord {
                h: "0000000000001-0000-ghost".into(),
                v: serde_json::json!({"u": "https://ghost.example/"}),
                o: ("ghost".into(), 1),
            },
        );
    }
    a.engine.save();
    assert_eq!(a.engine.add_remote_profile(&work_sync), Some(work));
    a.cycle();
    let crashed = engine_for(a.data.path(), a.store.clone(), &a.name);
    let ghost = crashed
        .inner
        .lock()
        .scopes
        .get(&scope)
        .is_some_and(|s| s.records.contains_key(&format!("{PIN_TAB}ghost")));
    assert!(
        !ghost,
        "the replaced scope's old record doesn't come back from the old checkpoint"
    );
}

#[test]
fn a_cold_start_that_finishes_after_quit_saved_sync_off_leaves_sync_json_off() {
    let folder = tempfile::tempdir().unwrap();
    let a = mac("cold-a");
    turn_on(&a, &folder);
    a.quit();
    edit_stored_doc(a.data.path(), |doc| {
        doc.extra.shift_remove("sessionMark");
    });
    let late = SyncEngine::with_parts(
        a.data.path(),
        true,
        a.store.clone(),
        None,
        Box::new(FileKeyStore::new(a.data.path())),
        Arc::new(PlainFolders),
        a.name.clone(),
        DeviceDetails::default(),
    );
    {
        let quit = super::store::shared(a.data.path(), Arc::new(super::store::RealFs)).unwrap();
        let mut sync = quit.lock();
        let base = sync.head().id;
        let off = ardia_state::sync::SyncDoc {
            folder: sync.head().doc.folder.clone(),
            ..ardia_state::sync::SyncDoc::default()
        };
        sync.stop(base, off, None).unwrap();
        sync.close();
    }
    late.prepare();
    late.save();
    assert_eq!(
        stored_doc(a.data.path())["enabled"],
        Value::Bool(false),
        "the cold start's stale copy doesn't overwrite the choice saved at quit"
    );
}

#[test]
fn a_mark_posted_while_the_app_quits_never_reaches_the_closing_session() {
    use crate::race_lab::{Lab, LabOptions};
    let lab = Lab::new(LabOptions {
        data_dir: true,
        telemetry: false,
        prepare_data: None,
    });
    let host = super::host::SyncHost::new(
        lab.app.store.clone(),
        Some(Arc::downgrade(&lab.app)),
        Arc::new(std::sync::atomic::AtomicBool::new(false)),
    );
    super::session_marks::write_store_mark(&host, "sm-before".into());
    lab.settle();
    assert_eq!(lab.app.store.snapshot().sync_mark(), "sm-before");
    super::session_marks::write_store_mark(&host, "sm-late".into());
    lab.quit();
    lab.settle();
    assert_eq!(
        lab.app.store.snapshot().sync_mark(),
        "sm-before",
        "a mark that lands after quit began isn't written into the closing session"
    );
}

#[test]
#[cfg(unix)]
fn a_crash_right_after_adding_a_profile_back_never_restores_its_old_scope() {
    let folder = tempfile::tempdir().unwrap();
    let mut a = mac("gen-a");
    let work = a.create_profile("Work");
    turn_on(&a, &folder);
    let work_sync = a.sync_id(&work).unwrap();
    a.relaunch(without(&a.session(), &work), "gen-a2");
    let scope = profile_scope(&work_sync);
    let ghost = format!("{PIN_TAB}ghost");
    {
        let mut inner = a.engine.inner.lock();
        let stale = inner.scopes.entry(scope.clone()).or_default();
        stale.records.insert(
            ghost.clone(),
            ardia_state::sync_engine::scope::SyncRecord {
                h: "0000000000001-0000-ghost".into(),
                v: serde_json::json!({"u": "https://ghost.example/"}),
                o: ("ghost".into(), 1),
            },
        );
    }
    a.engine.save();
    assert_eq!(a.engine.add_remote_profile(&work_sync), Some(work));
    let crashed = engine_for(a.data.path(), a.store.clone(), &a.name);
    let inner = crashed.inner.lock();
    let back = inner.scopes.get(&scope).expect("the scope is there");
    assert!(
        !back.records.contains_key(&ghost),
        "the old scope from the checkpoint is replaced, though no cycle ran after the re-add"
    );
    assert!(
        back.rebase.is_some(),
        "and the replacement still owes its rebase"
    );
}

#[test]
fn a_stop_that_cant_save_sync_json_keeps_the_key_and_the_state() {
    let folder = tempfile::tempdir().unwrap();
    let quiet = crate::telemetry::test_client::quiet_unless_counting();
    let data = tempfile::tempdir().unwrap();
    let store = store_of(fresh_state(), "stop-a");
    let disk = Arc::new(FaultFs::default());
    let engine = SyncEngine::with_fs(
        data.path(),
        true,
        store.clone(),
        None,
        Box::new(FileKeyStore::new(data.path())),
        Arc::new(PlainFolders),
        "stop-a".to_owned(),
        DeviceDetails::default(),
        disk.clone(),
    );
    engine.prepare();
    let a = Mac {
        engine,
        store,
        data,
        name: "stop-a".to_owned(),
        _quiet: quiet,
    };
    turn_on(&a, &folder);
    a.cycles(2);
    a.engine.save();
    let device = a.engine.doc.lock().device_id.clone().unwrap();
    let key = a.data.path().join(format!("sync-key-{device}"));
    assert!(key.exists());
    disk.fail(true);
    let stopped = a.engine.stop_checked(false);
    assert!(stopped.is_err(), "the failed stop is reported");
    assert!(
        key.exists(),
        "the key stays while the saved state still says sync is on"
    );
    assert!(a.engine.enabled(), "and sync stays on in memory");
    disk.fail(false);
    a.engine.save();
    assert_eq!(stored_doc(a.data.path())["enabled"], Value::Bool(true));
    let head = super::store::shared(a.data.path(), Arc::new(super::store::RealFs))
        .unwrap()
        .lock()
        .head()
        .clone();
    assert!(
        head.scopes.values().any(|s| !s.records.is_empty()),
        "the synced state is never erased"
    );
    drop(head);
    assert!(a.engine.stop_checked(false).is_ok());
    assert!(!key.exists());
}

#[test]
#[cfg(unix)]
fn adding_a_dependent_never_recreates_an_owner_deleted_here_before_sync_took_the_deletion() {
    let folder = tempfile::tempdir().unwrap();
    let mut a = mac("owner-a");
    let work = a.create_profile("Work");
    let side = a.create_profile("Side");
    a.store
        .dispatch(Action::ShareProfileData {
            profile: side.clone(),
            with: work.clone(),
        })
        .unwrap();
    turn_on(&a, &folder);
    a.cycles(2);
    let work_sync = a.sync_id(&work).unwrap();
    let side_sync = a.sync_id(&side).unwrap();
    a.relaunch(without(&a.session(), &side), "owner-a2");
    a.cycle();
    a.store
        .dispatch(Action::DeleteProfile {
            profile: work.clone(),
        })
        .unwrap();
    assert_eq!(a.engine.add_remote_profile(&side_sync), None);
    assert_eq!(a.engine.add_remote_profile(&work_sync), None);
    assert!(
        !a.store.snapshot().profiles.contains_key(&work),
        "Work, deleted here, isn't brought back to share its data"
    );
}

#[test]
#[cfg(unix)]
fn a_profile_from_another_device_is_neither_added_nor_removed_while_sync_stops_or_once_marked_for_removal()
 {
    let folder = tempfile::tempdir().unwrap();
    let mut a = mac("remote-guards-a");
    let work = a.create_profile("Work");
    turn_on(&a, &folder);
    let work_sync = a.sync_id(&work).unwrap();
    a.relaunch(without(&a.session(), &work), "remote-guards-2");
    a.cycle();
    assert!(
        a.remote_names().contains(&"Work".to_owned()),
        "Work is offered"
    );
    a.engine
        .stopping
        .store(true, std::sync::atomic::Ordering::Release);
    assert_eq!(
        a.engine.add_remote_profile(&work_sync),
        None,
        "no add while sync stops"
    );
    assert_eq!(
        a.engine.remove_remote_profile_saved(&work_sync),
        None,
        "no removal while sync stops"
    );
    a.engine
        .stopping
        .store(false, std::sync::atomic::Ordering::Release);
    assert_eq!(
        a.engine.remove_remote_profile_saved(&work_sync),
        Some(true),
        "the removal mark is saved"
    );
    assert_eq!(
        a.engine.add_remote_profile(&work_sync),
        None,
        "a profile marked for removal isn't added back"
    );
    assert!(!a.remote_names().contains(&"Work".to_owned()));
}

#[test]
#[cfg(unix)]
fn turning_sync_off_waits_for_a_profile_edit_from_another_device_already_under_way() {
    let folder = tempfile::tempdir().unwrap();
    let mut a = mac("remote-edit-stop-a");
    let work = a.create_profile("Work");
    turn_on(&a, &folder);
    let work_sync = a.sync_id(&work).unwrap();
    a.relaunch(without(&a.session(), &work), "remote-edit-stop-2");
    a.cycle();
    let in_flight = a.engine.remote_edits.lock();
    let engine = a.engine.clone();
    let stopping = std::thread::spawn(move || engine.stop_checked(false));
    let deadline = Instant::now() + Duration::from_secs(5);
    while !a.engine.stopping() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(a.engine.stopping(), "the stop began");
    std::thread::sleep(Duration::from_millis(200));
    assert!(
        a.engine.enabled() && !stopping.is_finished(),
        "the stop waits for the edit before it retires the document"
    );
    drop(in_flight);
    stopping.join().unwrap().unwrap();
    assert!(!a.engine.enabled());
    assert_eq!(
        a.engine.remove_remote_profile_saved(&work_sync),
        None,
        "no removal lands once sync is off"
    );
}

#[test]
#[cfg(unix)]
fn an_add_queued_behind_another_profile_edit_checks_its_request_only_once_it_may_write() {
    let folder = tempfile::tempdir().unwrap();
    let mut a = mac("remote-edit-queued-a");
    let work = a.create_profile("Work");
    turn_on(&a, &folder);
    let work_sync = a.sync_id(&work).unwrap();
    a.relaunch(without(&a.session(), &work), "remote-edit-queued-2");
    a.cycle();
    let wanted = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let in_flight = a.engine.remote_edits.lock();
    let engine = a.engine.clone();
    let asked = wanted.clone();
    let queued = std::thread::spawn(move || {
        engine.add_remote_profile_if(&work_sync, move || asked.load(Ordering::Acquire))
    });
    std::thread::sleep(Duration::from_millis(100));
    assert!(
        !queued.is_finished(),
        "the add waits for the edit under way"
    );
    wanted.store(false, Ordering::Release);
    drop(in_flight);
    assert_eq!(
        queued.join().unwrap(),
        None,
        "a request that ran out while it waited adds nothing"
    );
    assert!(
        a.remote_names().contains(&"Work".to_owned()),
        "Work is still offered"
    );
    let doc = a.engine.doc.clone();
    let work_sync = a
        .engine
        .published()
        .view
        .remote_profiles
        .iter()
        .find(|p| p.name == "Work")
        .map(|p| p.sync_id.clone())
        .unwrap();
    assert!(
        a.engine
            .add_remote_profile_if(&work_sync, || doc.try_lock().is_none())
            .is_some(),
        "the add goes, and it asks whether it's still wanted only with the document held"
    );
}
