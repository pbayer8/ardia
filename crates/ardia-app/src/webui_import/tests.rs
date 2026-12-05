use super::*;
use std::os::unix::fs::MetadataExt;

const NOW: i64 = 1_795_660_000_000;

fn session(version: Option<u64>) -> String {
    let mut doc: serde_json::Value = serde_json::from_str(include_str!(
        "../../../ardia-state/tests/fixtures/session-v11.json"
    ))
    .unwrap();
    for key in ["windows", "tabs", "groups", "splits"] {
        let listed = doc[key].as_array().cloned().unwrap_or_default();
        doc[key] = serde_json::Value::Object(
            listed
                .into_iter()
                .map(|row| (row["id"].as_str().unwrap().to_owned(), row))
                .collect(),
        );
    }
    match version {
        Some(version) => doc["version"] = version.into(),
        None => {
            doc.as_object_mut().unwrap().remove("version");
        }
    }
    doc.to_string()
}

fn webui_profile(files: &[(&str, &str)]) -> tempfile::TempDir {
    let engine = tempfile::tempdir().unwrap();
    std::fs::write(engine.path().join("Local State"), "{}").unwrap();
    let documents = documents_of(engine.path());
    std::fs::create_dir_all(&documents).unwrap();
    for (name, body) in files {
        std::fs::write(documents.join(name), body).unwrap();
    }
    engine
}

fn read(dir: &Path, name: &str) -> String {
    std::fs::read_to_string(dir.join(name)).unwrap()
}

fn snapshot(dir: &Path) -> Vec<(String, Option<Vec<u8>>)> {
    let mut seen = Vec::new();
    let mut folders = vec![dir.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            let relative = path
                .strip_prefix(dir)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            if path.is_dir() {
                seen.push((relative, None));
                folders.push(path);
            } else {
                seen.push((relative, Some(std::fs::read(&path).unwrap())));
            }
        }
    }
    seen.sort();
    seen
}

fn loads_primary(data: &Path) -> ardia_state::persistence::session::LoadReport {
    let (_, report, _) = ardia_state::store::load_state(
        &ardia_state::persistence::DataDir::new(data),
        ardia_state::persistence::session::LoadOptions::default(),
        NOW,
    );
    report
}

#[test]
fn only_listed_documents_are_carried_and_the_session_is_renamed() {
    let current = session(Some(11));
    let engine = webui_profile(&[
        (WEBUI_SESSION, &current),
        ("onboarding.json", r#"{"done":true}"#),
        ("live.canonical.json", r#"{"payload":{}}"#),
        ("sync-state.nns", "state"),
        ("pins-backup-1795660000000.json", "{}"),
        ("shell-recovery.json", "{}"),
        ("linux-fresh-profile.json", "{}"),
        (".hidden.json", "{}"),
        ("ardia.lock", "legacy lock"),
        ("gpui-adopted.json", "{}"),
        (MARKER_FILE, "{}"),
        (JOURNAL_FILE, "{}"),
    ]);
    let data = tempfile::tempdir().unwrap();
    assert_eq!(
        import(engine.path(), data.path(), 7).unwrap(),
        Imported::Done {
            files: 5,
            kept_aside: None
        }
    );
    assert_eq!(read(data.path(), SESSION), current);
    assert_eq!(read(data.path(), "onboarding.json"), r#"{"done":true}"#);
    assert_eq!(read(data.path(), "sync-state.nns"), "state");
    assert_eq!(read(data.path(), "pins-backup-1795660000000.json"), "{}");
    for left in [
        WEBUI_SESSION,
        "shell-recovery.json",
        "linux-fresh-profile.json",
        ".hidden.json",
        "ardia.lock",
        "gpui-adopted.json",
        JOURNAL_FILE,
    ] {
        assert!(!data.path().join(left).exists(), "{left} was carried");
    }
    assert!(imported(data.path()));
    let marker: serde_json::Value = serde_json::from_str(&read(data.path(), MARKER_FILE)).unwrap();
    assert_eq!(marker["importedAt"], 7);
    assert_eq!(marker["files"].as_array().unwrap().len(), 5);
    assert_eq!(read(&documents_of(engine.path()), WEBUI_SESSION), current);
    assert!(std::fs::read_dir(data.path()).unwrap().all(|entry| {
        !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(STAGING_PREFIX)
    }));
}

#[test]
fn a_legacy_ardia_lock_never_replaces_the_live_one() {
    let engine = webui_profile(&[
        (WEBUI_SESSION, &session(Some(11))),
        ("ardia.lock", "legacy lock"),
    ]);
    let data = tempfile::tempdir().unwrap();
    let lock = data.path().join(crate::instance::LOCK_FILE);
    std::fs::write(&lock, "live lock").unwrap();
    let inode = std::fs::metadata(&lock).unwrap().ino();
    assert!(matches!(
        import(engine.path(), data.path(), 3).unwrap(),
        Imported::Done { files: 1, .. }
    ));
    assert_eq!(std::fs::metadata(&lock).unwrap().ino(), inode);
    assert_eq!(read(data.path(), crate::instance::LOCK_FILE), "live lock");
    assert!(!data.path().join(crate::adopt::BACKUPS_DIR).exists());
}

#[test]
fn a_versionless_earlier_session_is_stamped_as_version_9_and_loads() {
    let engine = webui_profile(&[(WEBUI_SESSION, &session(None))]);
    let data = tempfile::tempdir().unwrap();
    assert!(matches!(
        import(engine.path(), data.path(), 4).unwrap(),
        Imported::Done { files: 1, .. }
    ));
    let saved: serde_json::Value = serde_json::from_str(&read(data.path(), SESSION)).unwrap();
    assert_eq!(saved["version"], UNSTAMPED_SESSION_VERSION);
    let report = loads_primary(data.path());
    assert_eq!(
        report.source,
        ardia_state::persistence::session::SessionSource::Primary
    );
    assert_eq!(report.from_version, Some(UNSTAMPED_SESSION_VERSION));
    assert_eq!(report.dropped_rows, 0);
}

#[test]
fn a_session_this_app_would_reject_stops_the_import_before_anything_moves() {
    for broken in [
        r#"{"version":11,"windows":"not rows"}"#,
        r#"{"version":99,"windows":{}}"#,
        "not json",
        "[]",
    ] {
        let engine = webui_profile(&[(WEBUI_SESSION, broken), ("onboarding.json", "{}")]);
        let data = tempfile::tempdir().unwrap();
        std::fs::write(data.path().join(SESSION), "fresh session").unwrap();
        std::fs::write(data.path().join("onboarding.json"), "fresh onboarding").unwrap();
        let before = snapshot(data.path());
        let result = import(engine.path(), data.path(), 5);
        assert!(
            matches!(result, Err(Failure::Untouched(_))),
            "{broken}: {result:?}"
        );
        assert_eq!(snapshot(data.path()), before, "{broken} changed the folder");
        assert!(!imported(data.path()));
    }
}

#[test]
fn a_real_shaped_linux_session_loads_whole_after_the_import() {
    let engine = webui_profile(&[(WEBUI_SESSION, &session(Some(11)))]);
    let data = tempfile::tempdir().unwrap();
    import(engine.path(), data.path(), 6).unwrap();
    let (state, report, _) = ardia_state::store::load_state(
        &ardia_state::persistence::DataDir::new(data.path()),
        ardia_state::persistence::session::LoadOptions::default(),
        NOW,
    );
    assert_eq!(report.dropped_rows, 0);
    assert!(state.persisted.row_tables);
}

#[test]
fn a_fresh_start_of_the_new_app_is_kept_aside_not_lost_and_the_import_runs_once() {
    let current = session(Some(11));
    let engine = webui_profile(&[
        (WEBUI_SESSION, &current),
        ("onboarding.json", r#"{"done":true}"#),
    ]);
    let data = tempfile::tempdir().unwrap();
    std::fs::write(data.path().join(SESSION), r#"{"version":11,"fresh":true}"#).unwrap();
    std::fs::write(data.path().join("onboarding.json"), r#"{"fresh":true}"#).unwrap();
    std::fs::write(data.path().join("downloads.json"), "[]").unwrap();
    let Imported::Done { files, kept_aside } = import(engine.path(), data.path(), 9).unwrap()
    else {
        panic!("the import must run over a fresh start");
    };
    assert_eq!(files, 2);
    let aside = kept_aside.unwrap();
    assert_eq!(
        aside,
        std::fs::canonicalize(data.path())
            .unwrap()
            .join(crate::adopt::BACKUPS_DIR)
            .join(format!("{KEPT_ASIDE_PREFIX}9"))
    );
    assert_eq!(read(&aside, SESSION), r#"{"version":11,"fresh":true}"#);
    assert_eq!(read(&aside, "onboarding.json"), r#"{"fresh":true}"#);
    assert_eq!(read(data.path(), SESSION), current);
    assert_eq!(read(data.path(), "downloads.json"), "[]");
    std::fs::write(data.path().join(SESSION), "later").unwrap();
    assert_eq!(
        import(engine.path(), data.path(), 10).unwrap(),
        Imported::AlreadyImported
    );
    assert_eq!(read(data.path(), SESSION), "later");
}

#[test]
fn a_profile_without_a_saved_session_imports_nothing_and_leaves_no_marker() {
    let engine = webui_profile(&[("onboarding.json", "{}")]);
    let data = tempfile::tempdir().unwrap();
    assert_eq!(
        import(engine.path(), data.path(), 1).unwrap(),
        Imported::NothingToImport
    );
    assert!(!imported(data.path()));
    assert_eq!(std::fs::read_dir(data.path()).unwrap().count(), 0);
    let none = tempfile::tempdir().unwrap();
    assert_eq!(
        import(&none.path().join("missing"), data.path(), 1).unwrap(),
        Imported::NothingToImport
    );
}

#[test]
fn a_document_that_cant_be_read_leaves_both_folders_as_they_were_and_the_next_start_retries() {
    use std::os::unix::fs::PermissionsExt;
    let current = session(Some(11));
    let engine = webui_profile(&[(WEBUI_SESSION, &current), ("telemetry.json", "{}")]);
    let blocked = documents_of(engine.path()).join("telemetry.json");
    std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::File::open(&blocked).is_ok() {
        return;
    }
    let data = tempfile::tempdir().unwrap();
    std::fs::write(data.path().join(SESSION), "mine").unwrap();
    let before = snapshot(data.path());
    assert!(matches!(
        import(engine.path(), data.path(), 3),
        Err(Failure::Untouched(_))
    ));
    assert_eq!(snapshot(data.path()), before);
    std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert!(matches!(
        import(engine.path(), data.path(), 4).unwrap(),
        Imported::Done { files: 2, .. }
    ));
    assert_eq!(read(data.path(), SESSION), current);
}

#[test]
fn a_linked_document_or_documents_folder_is_not_followed() {
    let engine = webui_profile(&[(WEBUI_SESSION, &session(Some(11)))]);
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret"), "outside").unwrap();
    std::os::unix::fs::symlink(
        outside.path().join("secret"),
        documents_of(engine.path()).join("telemetry.json"),
    )
    .unwrap();
    let data = tempfile::tempdir().unwrap();
    assert!(matches!(
        import(engine.path(), data.path(), 5).unwrap(),
        Imported::Done { files: 1, .. }
    ));
    assert!(!data.path().join("telemetry.json").exists());

    let linked_engine = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(linked_engine.path().join(HOST_PROFILE)).unwrap();
    std::os::unix::fs::symlink(
        documents_of(engine.path()),
        documents_of(linked_engine.path()),
    )
    .unwrap();
    let other = tempfile::tempdir().unwrap();
    assert_eq!(
        import(linked_engine.path(), other.path(), 6).unwrap(),
        Imported::NothingToImport
    );
}

#[test]
fn a_data_folder_that_resolves_into_the_earlier_profile_is_refused_before_anything_changes() {
    let current = session(Some(11));
    let engine = webui_profile(&[(WEBUI_SESSION, &current), ("onboarding.json", "{}")]);
    let links = tempfile::tempdir().unwrap();
    for (name, target) in [
        ("into-documents", documents_of(engine.path())),
        ("into-profile", engine.path().join("Default")),
        ("the-profile", engine.path().to_path_buf()),
    ] {
        let linked = links.path().join(name);
        std::os::unix::fs::symlink(&target, &linked).unwrap();
        let before = snapshot(engine.path());
        assert!(overlapping(engine.path(), &linked), "{name}");
        let result = import(engine.path(), &linked, 8);
        assert!(
            matches!(result, Err(Failure::Untouched(_))),
            "{name}: {result:?}"
        );
        assert_eq!(snapshot(engine.path()), before, "{name} changed the source");
    }
    let apart = tempfile::tempdir().unwrap();
    assert!(!overlapping(engine.path(), apart.path()));
    assert!(overlapping(engine.path(), &engine.path().join("gpui-data")));
}

#[test]
fn a_staging_folder_no_journal_owns_is_left_alone_and_the_import_goes_on() {
    let current = session(Some(11));
    let engine = webui_profile(&[(WEBUI_SESSION, &current)]);
    let data = tempfile::tempdir().unwrap();
    let stale = data.path().join(format!("{STAGING_PREFIX}1"));
    std::fs::create_dir(&stale).unwrap();
    std::fs::write(stale.join(SESSION), "half").unwrap();
    assert!(matches!(
        import(engine.path(), data.path(), 2).unwrap(),
        Imported::Done { files: 1, .. }
    ));
    assert_eq!(read(&stale, SESSION), "half");
    assert_eq!(read(data.path(), SESSION), current);
}

fn three_documents() -> (tempfile::TempDir, String) {
    let current = session(Some(11));
    let engine = webui_profile(&[
        (WEBUI_SESSION, &current),
        ("onboarding.json", r#"{"done":true}"#),
        ("sync-state.nns", "state"),
    ]);
    (engine, current)
}

fn fresh_nightly_start() -> tempfile::TempDir {
    let data = tempfile::tempdir().unwrap();
    std::fs::write(data.path().join(SESSION), "fresh session").unwrap();
    std::fs::write(data.path().join("onboarding.json"), "fresh onboarding").unwrap();
    std::fs::write(data.path().join("downloads.json"), "[]").unwrap();
    data
}

const ASIDE_MOVES: usize = 2;
const MOVES_IN: usize = 3;
const MARKER_STEP: usize = ASIDE_MOVES + MOVES_IN + 1;
const MARKER_NOT_DURABLE: usize = MARKER_STEP + 1;
const AFTER_MARKER: usize = MARKER_NOT_DURABLE + 1;

#[test]
fn a_failure_at_any_move_or_the_marker_puts_the_folder_back_exactly_and_the_next_start_retries() {
    let (engine, current) = three_documents();
    for failing in 1..=MARKER_STEP {
        let data = fresh_nightly_start();
        let before = snapshot(data.path());
        let hook = |step: usize| {
            if step == failing {
                Err(std::io::Error::other("the disk filled"))
            } else {
                Ok(())
            }
        };
        let result = imp::import_with(engine.path(), data.path(), 11, &hook);
        assert!(
            matches!(result, Err(Failure::Untouched(_))),
            "step {failing}: {result:?}"
        );
        assert_eq!(snapshot(data.path()), before, "step {failing} left changes");
        assert!(matches!(
            import(engine.path(), data.path(), 12).unwrap(),
            Imported::Done { files: 3, .. }
        ));
        assert_eq!(read(data.path(), SESSION), current);
    }
}

#[test]
fn a_crash_at_any_step_is_undone_or_finished_from_the_journal_before_the_next_start_opens_the_store()
 {
    let (engine, current) = three_documents();
    for crashing in 1..=AFTER_MARKER {
        let data = fresh_nightly_start();
        let before = snapshot(data.path());
        let hook = |step: usize| -> std::io::Result<()> {
            if step == crashing {
                panic!("the machine lost power at step {step}");
            }
            Ok(())
        };
        let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            imp::import_with(engine.path(), data.path(), 21, &hook)
        }));
        assert!(crashed.is_err(), "step {crashing} didn't crash");
        assert!(
            data.path().join(JOURNAL_FILE).is_file(),
            "step {crashing} left no journal"
        );
        let recovered = recover_in(data.path()).unwrap();
        assert!(!data.path().join(JOURNAL_FILE).exists());
        if crashing >= MARKER_NOT_DURABLE {
            assert_eq!(recovered, Recovered::Committed);
            assert_eq!(read(data.path(), SESSION), current);
            assert!(imported(data.path()));
            assert_eq!(
                import(engine.path(), data.path(), 22).unwrap(),
                Imported::AlreadyImported
            );
        } else {
            assert_eq!(recovered, Recovered::RolledBack, "step {crashing}");
            assert_eq!(
                snapshot(data.path()),
                before,
                "step {crashing} wasn't undone"
            );
            assert!(matches!(
                import(engine.path(), data.path(), 22).unwrap(),
                Imported::Done { files: 3, .. }
            ));
            assert_eq!(read(data.path(), SESSION), current);
        }
    }
}

#[test]
fn a_journal_this_app_couldnt_have_written_stops_the_start() {
    let data = tempfile::tempdir().unwrap();
    for (journal, refused_for) in [
        ("not json".to_owned(), "can't be read"),
        (
            journal_with(|j| j["staging"] = "../outside".into()),
            "a staging folder that isn't its own",
        ),
        (
            journal_with(|j| {
                j["targets"] = serde_json::json!([SESSION, "onboarding.json", "ardia.lock"]);
                j["digests"]["ardia.lock"] = "c".repeat(64).into();
                j["identities"]["ardia.lock"] = serde_json::json!([5, 6]);
            }),
            "files it doesn't carry",
        ),
    ] {
        std::fs::write(data.path().join(JOURNAL_FILE), &journal).unwrap();
        match recover_in(data.path()) {
            Err(Failure::Stranded { problem, .. }) => assert!(
                problem.to_string().contains(refused_for),
                "{journal} was refused for another reason: {problem}"
            ),
            other => panic!("{journal} wasn't refused: {other:?}"),
        }
    }
    std::fs::remove_file(data.path().join(JOURNAL_FILE)).unwrap();
    assert_eq!(recover_in(data.path()).unwrap(), Recovered::Nothing);
}

#[test]
fn only_supported_document_names_are_importable() {
    for name in [
        WEBUI_SESSION,
        "onboarding.json",
        "sync-state.nns",
        "bangs.txt",
        "pins-backup.json",
        "pins-backup-1795660000000.json",
        "pins-backup-1795660000000-3.json",
    ] {
        assert!(importable(name), "{name}");
    }
    for name in [
        SESSION,
        "ardia.lock",
        "ardia.lock.pid",
        MARKER_FILE,
        JOURNAL_FILE,
        "gpui-adopted.json",
        crate::adopt::BACKUPS_DIR,
        "shell-recovery.json",
        "linux-fresh-profile.json",
        "pins-backup-.json",
        "pins-backup-1x.json",
        "pins-backup-1-.json",
        "pins-backup--3.json",
        "pins-backup-1-2-3.json",
        "session.json.tmp",
        ".linux-session.json",
    ] {
        assert!(!importable(name), "{name}");
    }
    assert_eq!(target_name(WEBUI_SESSION), SESSION);
    assert_eq!(target_name("onboarding.json"), "onboarding.json");
}

fn journal_with(edit: impl FnOnce(&mut serde_json::Value)) -> String {
    let mut journal = serde_json::json!({
        "version": 1,
        "stamp": 5,
        "staging": format!("{STAGING_PREFIX}5"),
        "aside": format!("{KEPT_ASIDE_PREFIX}5"),
        "backupsMade": true,
        "backupsIdentity": [1, 2],
        "targets": [SESSION, "onboarding.json"],
        "inTheWay": [SESSION],
        "digests": { SESSION: "a".repeat(64), "onboarding.json": "b".repeat(64) },
        "identities": { SESSION: [1, 2], "onboarding.json": [3, 4] },
    });
    edit(&mut journal);
    journal.to_string()
}

#[test]
fn a_journal_must_name_exactly_what_its_own_import_could_have_written() {
    let data = tempfile::tempdir().unwrap();
    let valid = journal_with(|_| {});
    let parsed: imp::Journal = serde_json::from_str(&valid).unwrap();
    assert_eq!(imp::journal_problem(&parsed), None);
    let broken: Vec<(&str, String)> = vec![
        (
            "staging of another stamp",
            journal_with(|j| j["staging"] = format!("{STAGING_PREFIX}6").into()),
        ),
        (
            "aside of another stamp",
            journal_with(|j| j["aside"] = format!("{KEPT_ASIDE_PREFIX}6").into()),
        ),
        (
            "aside with nothing set aside",
            journal_with(|j| j["inTheWay"] = serde_json::json!([])),
        ),
        (
            "nothing set aside but backups made",
            journal_with(|j| {
                j["inTheWay"] = serde_json::json!([]);
                j["aside"] = serde_json::Value::Null;
            }),
        ),
        (
            "set aside without an aside",
            journal_with(|j| {
                j["aside"] = serde_json::Value::Null;
                j["backupsMade"] = false.into();
                j["backupsIdentity"] = serde_json::Value::Null;
            }),
        ),
        (
            "staged files without their identities",
            journal_with(|j| j["identities"] = serde_json::json!({ SESSION: [1, 2] })),
        ),
        (
            "backups made without knowing which folder",
            journal_with(|j| j["backupsIdentity"] = serde_json::Value::Null),
        ),
        (
            "duplicate target",
            journal_with(|j| j["targets"] = serde_json::json!([SESSION, SESSION])),
        ),
        (
            "duplicate set aside",
            journal_with(|j| j["inTheWay"] = serde_json::json!([SESSION, SESSION])),
        ),
        (
            "set aside but not carried",
            journal_with(|j| j["inTheWay"] = serde_json::json!(["telemetry.json"])),
        ),
        (
            "the source name as a target",
            journal_with(|j| j["targets"] = serde_json::json!([WEBUI_SESSION])),
        ),
        (
            "a lock as a target",
            journal_with(|j| j["targets"] = serde_json::json!(["ardia.lock"])),
        ),
        (
            "no targets",
            journal_with(|j| {
                j["targets"] = serde_json::json!([]);
                j["inTheWay"] = serde_json::json!([]);
                j["aside"] = serde_json::Value::Null;
                j["backupsMade"] = false.into();
                j["backupsIdentity"] = serde_json::Value::Null;
            }),
        ),
        (
            "an unknown version",
            journal_with(|j| j["version"] = 2.into()),
        ),
        (
            "no session",
            journal_with(|j| {
                j["targets"] = serde_json::json!(["onboarding.json"]);
                j["inTheWay"] = serde_json::json!([]);
                j["aside"] = serde_json::Value::Null;
                j["backupsMade"] = false.into();
                j["backupsIdentity"] = serde_json::Value::Null;
                j["digests"] = serde_json::json!({ "onboarding.json": "b".repeat(64) });
            }),
        ),
        (
            "more files than an import carries",
            journal_with(|j| {
                let mut targets = vec![SESSION.to_owned()];
                targets.extend((0..MAX_FILES).map(|n| format!("pins-backup-{n}.json")));
                let digests: serde_json::Map<String, serde_json::Value> = targets
                    .iter()
                    .map(|name| (name.clone(), "c".repeat(64).into()))
                    .collect();
                j["targets"] = serde_json::json!(targets);
                j["inTheWay"] = serde_json::json!([]);
                j["aside"] = serde_json::Value::Null;
                j["backupsMade"] = false.into();
                j["backupsIdentity"] = serde_json::Value::Null;
                j["digests"] = serde_json::Value::Object(digests);
            }),
        ),
        (
            "a missing digest",
            journal_with(|j| j["digests"] = serde_json::json!({ SESSION: "a".repeat(64) })),
        ),
        (
            "a digest that isn't one",
            journal_with(|j| j["digests"][SESSION] = "not hex".into()),
        ),
    ];
    for (why, journal) in broken {
        std::fs::write(data.path().join(JOURNAL_FILE), &journal).unwrap();
        assert!(
            matches!(recover_in(data.path()), Err(Failure::Stranded { .. })),
            "{why} was accepted"
        );
        assert!(
            data.path().join(JOURNAL_FILE).exists(),
            "{why} lost the journal"
        );
    }
}

#[test]
fn a_backups_folder_that_cant_be_read_keeps_the_journal_and_touches_nothing() {
    use std::os::unix::fs::PermissionsExt;
    let (engine, current) = three_documents();
    let data = fresh_nightly_start();
    let before = snapshot(data.path());
    let hook = |step: usize| -> std::io::Result<()> {
        if step == ASIDE_MOVES + 2 {
            panic!("the machine lost power at step {step}");
        }
        Ok(())
    };
    let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        imp::import_with(engine.path(), data.path(), 31, &hook)
    }));
    assert!(crashed.is_err());
    let backups = data.path().join(crate::adopt::BACKUPS_DIR);
    std::fs::set_permissions(&backups, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read_dir(&backups).is_ok() {
        std::fs::set_permissions(&backups, std::fs::Permissions::from_mode(0o755)).unwrap();
        return;
    }
    let mid_crash = (
        read(data.path(), SESSION).len(),
        data.path().join("sync-state.nns").exists(),
    );
    let result = recover_in(data.path());
    std::fs::set_permissions(&backups, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(
        matches!(result, Err(Failure::Stranded { .. })),
        "{result:?}"
    );
    assert!(data.path().join(JOURNAL_FILE).exists());
    assert_eq!(
        (
            read(data.path(), SESSION).len(),
            data.path().join("sync-state.nns").exists()
        ),
        mid_crash
    );
    assert_eq!(recover_in(data.path()).unwrap(), Recovered::RolledBack);
    assert_eq!(snapshot(data.path()), before);
    assert!(matches!(
        import(engine.path(), data.path(), 32).unwrap(),
        Imported::Done { files: 3, .. }
    ));
    assert_eq!(read(data.path(), SESSION), current);
}

#[test]
fn a_linked_data_folder_is_opened_once_and_judged_by_where_it_really_is() {
    let real = tempfile::tempdir().unwrap();
    let links = tempfile::tempdir().unwrap();
    let linked = links.path().join("ardia-gpui");
    std::os::unix::fs::symlink(real.path(), &linked).unwrap();
    let (data, resolved) = imp::open_folder(&linked).unwrap();
    assert_eq!(resolved, std::fs::canonicalize(real.path()).unwrap());
    let identity = data.identity().unwrap();
    let meta = std::fs::metadata(real.path()).unwrap();
    assert_eq!(identity, (meta.dev(), meta.ino()));
}

#[test]
fn a_forged_journal_never_deletes_documents_the_import_didnt_put_there() {
    let data = tempfile::tempdir().unwrap();
    std::fs::write(data.path().join(SESSION), "the user's own session").unwrap();
    std::fs::write(
        data.path().join("onboarding.json"),
        "the user's own onboarding",
    )
    .unwrap();
    for forged in [
        journal_with(|j| {
            j["targets"] = serde_json::json!(["onboarding.json"]);
            j["inTheWay"] = serde_json::json!([]);
            j["aside"] = serde_json::Value::Null;
            j["backupsMade"] = false.into();
            j["backupsIdentity"] = serde_json::Value::Null;
            j["digests"] = serde_json::json!({ "onboarding.json": "b".repeat(64) });
        }),
        journal_with(|j| {
            j["inTheWay"] = serde_json::json!([]);
            j["aside"] = serde_json::Value::Null;
            j["backupsMade"] = false.into();
            j["backupsIdentity"] = serde_json::Value::Null;
        }),
    ] {
        let before = snapshot(data.path());
        std::fs::write(data.path().join(JOURNAL_FILE), &forged).unwrap();
        let result = recover_in(data.path());
        std::fs::remove_file(data.path().join(JOURNAL_FILE)).ok();
        assert_eq!(snapshot(data.path()), before, "{forged}: {result:?}");
        assert_eq!(read(data.path(), SESSION), "the user's own session");
        assert_eq!(
            read(data.path(), "onboarding.json"),
            "the user's own onboarding"
        );
    }
}

#[test]
fn a_marker_that_isnt_on_disk_yet_stops_the_start_and_the_next_start_finishes_it() {
    let (engine, current) = three_documents();
    let data = fresh_nightly_start();
    let hook = |step: usize| {
        if step == MARKER_NOT_DURABLE {
            Err(std::io::Error::other("syncing the folder failed"))
        } else {
            Ok(())
        }
    };
    let result = imp::import_with(engine.path(), data.path(), 41, &hook);
    assert!(
        matches!(result, Err(Failure::Stranded { .. })),
        "{result:?}"
    );
    assert!(data.path().join(JOURNAL_FILE).is_file());
    assert_eq!(recover_in(data.path()).unwrap(), Recovered::Committed);
    assert!(!data.path().join(JOURNAL_FILE).exists());
    assert!(imported(data.path()));
    assert_eq!(read(data.path(), SESSION), current);
}

#[test]
fn a_data_folder_inside_the_earlier_profile_is_refused_before_any_journal_is_replayed() {
    let engine = webui_profile(&[
        (WEBUI_SESSION, &session(Some(11))),
        ("onboarding.json", "theirs"),
    ]);
    let documents = documents_of(engine.path());
    std::fs::write(
        documents.join(JOURNAL_FILE),
        journal_with(|j| {
            j["inTheWay"] = serde_json::json!([]);
            j["aside"] = serde_json::Value::Null;
            j["backupsMade"] = false.into();
            j["backupsIdentity"] = serde_json::Value::Null;
        }),
    )
    .unwrap();
    let links = tempfile::tempdir().unwrap();
    let linked = links.path().join("ardia-gpui");
    std::os::unix::fs::symlink(&documents, &linked).unwrap();
    let before = snapshot(engine.path());
    assert!(DataFolder::open_at(&linked, Some(engine.path())).is_err());
    assert_eq!(snapshot(engine.path()), before);
    let linked_engine = links.path().join("ardia");
    std::os::unix::fs::symlink(engine.path(), &linked_engine).unwrap();
    let inside = engine.path().join("gpui-data");
    assert!(DataFolder::open_at(&inside, Some(&linked_engine)).is_err());
}

#[test]
fn the_lock_is_taken_through_the_opened_data_folder() {
    let data = tempfile::tempdir().unwrap();
    let first = DataFolder::open_at(data.path(), None).unwrap();
    let crate::instance::Claim::Ours(lock) = first.claim().unwrap() else {
        panic!("the first claim must win");
    };
    assert!(data.path().join(crate::instance::LOCK_FILE).is_file());
    assert_eq!(
        lock.path(),
        std::fs::canonicalize(data.path())
            .unwrap()
            .join(crate::instance::LOCK_FILE)
    );
    let second = DataFolder::open_at(data.path(), None).unwrap();
    assert!(matches!(
        second.claim().unwrap(),
        crate::instance::Claim::Taken { .. }
    ));
    let elsewhere = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(
        elsewhere.path().join("target"),
        elsewhere.path().join(crate::instance::LOCK_FILE),
    )
    .unwrap();
    let linked_lock = DataFolder::open_at(elsewhere.path(), None).unwrap();
    assert!(linked_lock.claim().is_err());
    assert!(first.is(data.path()));
    assert!(!first.is(elsewhere.path()));
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[test]
fn an_original_with_the_imported_content_is_never_taken_for_the_imported_copy() {
    let current = session(Some(11));
    let engine = webui_profile(&[(WEBUI_SESSION, &current), ("onboarding.json", "theirs")]);
    let data = tempfile::tempdir().unwrap();
    std::fs::write(data.path().join(SESSION), &current).unwrap();
    std::fs::write(data.path().join("onboarding.json"), "theirs").unwrap();
    let before = snapshot(data.path());
    let hook = |step: usize| -> std::io::Result<()> {
        if step == 1 {
            panic!("the machine lost power before anything was set aside");
        }
        Ok(())
    };
    let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        imp::import_with(engine.path(), data.path(), 51, &hook)
    }));
    assert!(crashed.is_err());
    assert_eq!(recover_in(data.path()).unwrap(), Recovered::RolledBack);
    assert_eq!(snapshot(data.path()), before);
    assert_eq!(read(data.path(), SESSION), current);
}

#[test]
fn an_original_already_put_back_survives_a_crash_before_the_journal_was_cleared() {
    let current = session(Some(11));
    let data = tempfile::tempdir().unwrap();
    std::fs::write(data.path().join(SESSION), &current).unwrap();
    let aside = format!("{KEPT_ASIDE_PREFIX}61");
    std::fs::create_dir_all(data.path().join(crate::adopt::BACKUPS_DIR).join(&aside)).unwrap();
    let backups = std::fs::metadata(data.path().join(crate::adopt::BACKUPS_DIR)).unwrap();
    let set_aside_folder =
        std::fs::metadata(data.path().join(crate::adopt::BACKUPS_DIR).join(&aside)).unwrap();
    let journal = serde_json::json!({
        "version": 1,
        "stamp": 61,
        "staging": format!("{STAGING_PREFIX}61"),
        "aside": aside,
        "backupsMade": true,
        "backupsIdentity": [backups.dev(), backups.ino()],
        "asideIdentity": [set_aside_folder.dev(), set_aside_folder.ino()],
        "targets": [SESSION],
        "inTheWay": [SESSION],
        "digests": { SESSION: sha256_hex(current.as_bytes()) },
        "identities": { SESSION: [1, 2] },
    });
    std::fs::write(data.path().join(JOURNAL_FILE), journal.to_string()).unwrap();
    assert_eq!(recover_in(data.path()).unwrap(), Recovered::RolledBack);
    assert_eq!(read(data.path(), SESSION), current);
    assert!(!data.path().join(JOURNAL_FILE).exists());
    assert!(!data.path().join(crate::adopt::BACKUPS_DIR).exists());
}

#[test]
fn a_journal_that_isnt_on_disk_is_cleared_before_the_start_goes_on_or_the_start_stops() {
    let (engine, current) = three_documents();
    let data = fresh_nightly_start();
    let before = snapshot(data.path());
    let unsynced = |step: usize| {
        if step == imp::JOURNAL_WRITTEN {
            Err(std::io::Error::other("syncing the journal failed"))
        } else {
            Ok(())
        }
    };
    let result = imp::import_with(engine.path(), data.path(), 71, &unsynced);
    assert!(matches!(result, Err(Failure::Untouched(_))), "{result:?}");
    assert!(!data.path().join(JOURNAL_FILE).exists());
    assert_eq!(snapshot(data.path()), before);

    let uncleared = |step: usize| {
        if step == imp::JOURNAL_WRITTEN || step == imp::JOURNAL_CLEARED {
            Err(std::io::Error::other("the folder went read-only"))
        } else {
            Ok(())
        }
    };
    let result = imp::import_with(engine.path(), data.path(), 72, &uncleared);
    assert!(
        matches!(result, Err(Failure::Stranded { .. })),
        "{result:?}"
    );
    assert!(data.path().join(JOURNAL_FILE).is_file());
    assert_eq!(recover_in(data.path()).unwrap(), Recovered::RolledBack);
    assert_eq!(snapshot(data.path()), before);
    assert!(matches!(
        import(engine.path(), data.path(), 73).unwrap(),
        Imported::Done { files: 3, .. }
    ));
    assert_eq!(read(data.path(), SESSION), current);
}

#[test]
fn the_lock_knows_the_folder_it_locked_after_the_path_moves() {
    let root = tempfile::tempdir().unwrap();
    let data_dir = root.path().join("ardia-gpui");
    std::fs::create_dir(&data_dir).unwrap();
    let folder = DataFolder::open_at(&data_dir, None).unwrap();
    let crate::instance::Claim::Ours(lock) = folder.claim().unwrap() else {
        panic!("the claim must win");
    };
    assert!(lock.holds(&data_dir));
    let moved = root.path().join("moved");
    std::fs::rename(&data_dir, &moved).unwrap();
    std::fs::create_dir(&data_dir).unwrap();
    assert!(!lock.holds(&data_dir));
    assert!(lock.holds(&moved));
}

#[test]
fn a_file_replaced_while_rollback_takes_it_out_is_put_back_not_lost() {
    let (engine, _) = three_documents();
    let data = fresh_nightly_start();
    let crashing = |step: usize| -> std::io::Result<()> {
        if step == MARKER_STEP {
            panic!("the machine lost power before the marker");
        }
        Ok(())
    };
    let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        imp::import_with(engine.path(), data.path(), 81, &crashing)
    }));
    assert!(crashed.is_err());
    let replaced = std::cell::Cell::new(false);
    let replacing = |step: usize| -> std::io::Result<()> {
        if step == imp::ROLLBACK_TAKING && !replaced.get() {
            replaced.set(true);
            std::fs::write(
                data.path().join("sync-state.nns"),
                "written by the user meanwhile",
            )?;
        }
        Ok(())
    };
    let (dir, _) = imp::open_folder(data.path()).unwrap();
    assert_eq!(
        imp::recover_with(&dir, &replacing).unwrap(),
        Recovered::RolledBack
    );
    assert!(replaced.get());
    assert_eq!(
        read(data.path(), "sync-state.nns"),
        "written by the user meanwhile"
    );
    assert_eq!(read(data.path(), SESSION), "fresh session");
    assert_eq!(read(data.path(), "onboarding.json"), "fresh onboarding");
    assert!(!data.path().join(JOURNAL_FILE).exists());
}

#[test]
fn a_held_file_from_an_earlier_rollback_is_never_cleared() {
    let (engine, _) = three_documents();
    let data = fresh_nightly_start();
    let crashing = |step: usize| -> std::io::Result<()> {
        if step == MARKER_STEP {
            panic!("the machine lost power before the marker");
        }
        Ok(())
    };
    let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        imp::import_with(engine.path(), data.path(), 82, &crashing)
    }));
    assert!(crashed.is_err());
    let staging = data.path().join(format!("{STAGING_PREFIX}82"));
    let held = holding_in(&staging).join("sync-state.nns");
    std::fs::write(&held, "kept by an earlier rollback").unwrap();
    assert!(matches!(
        recover_in(data.path()),
        Err(Failure::Stranded { .. })
    ));
    assert_eq!(
        std::fs::read_to_string(&held).unwrap(),
        "kept by an earlier rollback"
    );
    assert!(data.path().join(JOURNAL_FILE).exists());
}

#[cfg(target_os = "linux")]
#[test]
fn the_store_path_keeps_reaching_the_locked_folder_after_the_path_is_swapped() {
    let root = tempfile::tempdir().unwrap();
    let data_dir = root.path().join("ardia-gpui");
    std::fs::create_dir(&data_dir).unwrap();
    let folder = DataFolder::open_at(&data_dir, None).unwrap();
    let pinned = folder.pinned_path().unwrap();
    let moved = root.path().join("moved");
    std::fs::rename(&data_dir, &moved).unwrap();
    std::fs::create_dir(&data_dir).unwrap();
    std::fs::write(pinned.join(SESSION), "through the pinned folder").unwrap();
    assert_eq!(
        std::fs::read_to_string(moved.join(SESSION)).unwrap(),
        "through the pinned folder"
    );
    assert!(!data_dir.join(SESSION).exists());
}

fn crashed_before_the_marker(stamp: u128) -> (tempfile::TempDir, tempfile::TempDir) {
    let (engine, _) = three_documents();
    let data = fresh_nightly_start();
    let crashing = |step: usize| -> std::io::Result<()> {
        if step == MARKER_STEP {
            panic!("the machine lost power before the marker");
        }
        Ok(())
    };
    let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        imp::import_with(engine.path(), data.path(), stamp, &crashing)
    }));
    assert!(crashed.is_err());
    (engine, data)
}

fn holding_in(staging: &Path) -> std::path::PathBuf {
    let holding = staging.join(format!("{}crashed", imp::HOLDING_PREFIX));
    std::fs::create_dir_all(&holding).unwrap();
    holding
}

fn set_aside(data: &Path, stamp: u128) -> std::path::PathBuf {
    data.join(crate::adopt::BACKUPS_DIR)
        .join(format!("{KEPT_ASIDE_PREFIX}{stamp}"))
}

#[test]
fn an_original_already_linked_back_keeps_its_backup_name_and_the_rollback_finishes() {
    let (engine, data) = crashed_before_the_marker(91);
    let aside = set_aside(data.path(), 91);
    std::fs::remove_file(data.path().join(SESSION)).unwrap();
    std::fs::hard_link(aside.join(SESSION), data.path().join(SESSION)).unwrap();
    assert_eq!(recover_in(data.path()).unwrap(), Recovered::RolledBack);
    assert_eq!(read(data.path(), SESSION), "fresh session");
    assert_eq!(read(&aside, SESSION), "fresh session");
    assert_eq!(read(data.path(), "onboarding.json"), "fresh onboarding");
    assert!(!aside.join("onboarding.json").exists());
    assert!(!data.path().join("sync-state.nns").exists());
    assert!(!data.path().join(format!("{STAGING_PREFIX}91")).exists());
    assert!(!data.path().join(JOURNAL_FILE).exists());
    assert!(matches!(
        import(engine.path(), data.path(), 92).unwrap(),
        Imported::Done { files: 3, .. }
    ));
}

#[test]
fn an_imported_copy_held_by_a_rollback_that_crashed_is_dropped_and_the_rollback_finishes() {
    let (_engine, data) = crashed_before_the_marker(93);
    let staging = data.path().join(format!("{STAGING_PREFIX}93"));
    std::fs::rename(
        data.path().join("sync-state.nns"),
        holding_in(&staging).join("sync-state.nns"),
    )
    .unwrap();
    assert_eq!(recover_in(data.path()).unwrap(), Recovered::RolledBack);
    assert!(!data.path().join("sync-state.nns").exists());
    assert!(!staging.exists());
    assert_eq!(read(data.path(), SESSION), "fresh session");
    assert!(!data.path().join(JOURNAL_FILE).exists());
}

#[test]
fn a_changed_file_already_linked_back_keeps_its_held_name_and_the_rollback_finishes() {
    let (_engine, data) = crashed_before_the_marker(94);
    let staging = data.path().join(format!("{STAGING_PREFIX}94"));
    let held = holding_in(&staging).join("sync-state.nns");
    std::fs::remove_file(data.path().join("sync-state.nns")).unwrap();
    std::fs::write(&held, "written by the user meanwhile").unwrap();
    std::fs::hard_link(&held, data.path().join("sync-state.nns")).unwrap();
    assert_eq!(recover_in(data.path()).unwrap(), Recovered::RolledBack);
    assert_eq!(
        read(data.path(), "sync-state.nns"),
        "written by the user meanwhile"
    );
    assert_eq!(
        std::fs::read_to_string(&held).unwrap(),
        "written by the user meanwhile"
    );
    assert!(!data.path().join(JOURNAL_FILE).exists());
}

#[test]
fn a_folder_held_by_a_rollback_that_crashed_goes_back_to_its_name() {
    let (_engine, data) = crashed_before_the_marker(96);
    let staging = data.path().join(format!("{STAGING_PREFIX}96"));
    let holding = holding_in(&staging);
    let held = holding.join("sync-state.nns");
    std::fs::remove_file(data.path().join("sync-state.nns")).unwrap();
    std::fs::create_dir(&held).unwrap();
    std::fs::write(held.join("inside"), "the user's").unwrap();
    assert_eq!(recover_in(data.path()).unwrap(), Recovered::RolledBack);
    assert_eq!(
        read(&data.path().join("sync-state.nns"), "inside"),
        "the user's"
    );
    assert!(!holding.exists());
    assert!(!data.path().join(JOURNAL_FILE).exists());
}

#[test]
fn rollback_removes_only_staged_files_it_can_verify_and_leaves_anything_else_in_place() {
    let (engine, data) = crashed_before_the_marker(95);
    let staging = data.path().join(format!("{STAGING_PREFIX}95"));
    std::fs::create_dir_all(&staging).unwrap();
    std::fs::write(staging.join("notes.txt"), "not the import's").unwrap();
    std::fs::write(staging.join("onboarding.json"), r#"{"done":true}"#).unwrap();
    std::fs::write(staging.join("sync-state.nns"), "same name, other bytes").unwrap();
    assert_eq!(recover_in(data.path()).unwrap(), Recovered::RolledBack);
    assert_eq!(read(&staging, "notes.txt"), "not the import's");
    assert_eq!(read(&staging, "sync-state.nns"), "same name, other bytes");
    assert_eq!(read(&staging, "onboarding.json"), r#"{"done":true}"#);
    assert!(!data.path().join(JOURNAL_FILE).exists());
    assert!(matches!(
        import(engine.path(), data.path(), 100).unwrap(),
        Imported::Done { files: 3, .. }
    ));
    assert_eq!(read(&staging, "notes.txt"), "not the import's");
    assert_eq!(read(&staging, "sync-state.nns"), "same name, other bytes");
}

#[test]
fn rollback_clears_the_staging_folder_it_opened_never_one_swapped_in_at_its_name() {
    let (_engine, data) = crashed_before_the_marker(97);
    let staging = data.path().join(format!("{STAGING_PREFIX}97"));
    std::fs::create_dir_all(&staging).unwrap();
    let moved = data.path().join("moved-staging");
    let swapped = std::cell::Cell::new(false);
    let swapping = |step: usize| -> std::io::Result<()> {
        if step == imp::ROLLBACK_TAKING && !swapped.get() {
            swapped.set(true);
            std::fs::rename(&staging, &moved)?;
            std::fs::create_dir(&staging)?;
            std::fs::write(staging.join(SESSION), session(Some(11)))?;
        }
        Ok(())
    };
    let (dir, _) = imp::open_folder(data.path()).unwrap();
    assert_eq!(
        imp::recover_with(&dir, &swapping).unwrap(),
        Recovered::RolledBack
    );
    assert!(swapped.get());
    assert_eq!(read(&staging, SESSION), session(Some(11)));
    assert!(moved.is_dir());
    assert_eq!(std::fs::read_dir(&moved).unwrap().count(), 0);
    assert_eq!(read(data.path(), SESSION), "fresh session");
    assert!(!data.path().join(JOURNAL_FILE).exists());
}

fn folder_in_the_way() -> tempfile::TempDir {
    let data = fresh_nightly_start();
    std::fs::create_dir(data.path().join("sync-state.nns")).unwrap();
    std::fs::write(data.path().join("sync-state.nns").join("inside"), "kept").unwrap();
    data
}

#[test]
fn a_folder_in_the_way_is_never_moved_where_it_couldnt_be_moved_back_without_replacing() {
    let (engine, _) = three_documents();
    let data = folder_in_the_way();
    let before = snapshot(data.path());
    let result = at::without_exclusive_rename(|| import(engine.path(), data.path(), 98));
    assert!(matches!(result, Err(Failure::Untouched(_))), "{result:?}");
    assert_eq!(snapshot(data.path()), before);
    assert!(!data.path().join(JOURNAL_FILE).exists());
}

#[test]
fn a_folder_in_the_way_is_set_aside_and_put_back_whole_where_moves_never_replace() {
    let (engine, _) = three_documents();
    let data = folder_in_the_way();
    let before = snapshot(data.path());
    let crashing = |step: usize| -> std::io::Result<()> {
        if step == MARKER_STEP + 1 {
            panic!("the machine lost power before the marker");
        }
        Ok(())
    };
    let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        imp::import_with(engine.path(), data.path(), 99, &crashing)
    }));
    assert!(crashed.is_err());
    assert_eq!(recover_in(data.path()).unwrap(), Recovered::RolledBack);
    assert_eq!(snapshot(data.path()), before);
}

#[test]
fn an_imported_copy_left_under_two_names_by_a_crashed_take_out_is_removed_from_both() {
    let (_engine, data) = crashed_before_the_marker(101);
    let staging = data.path().join(format!("{STAGING_PREFIX}101"));
    let holding = holding_in(&staging);
    std::fs::hard_link(
        data.path().join("sync-state.nns"),
        holding.join("sync-state.nns"),
    )
    .unwrap();
    assert_eq!(recover_in(data.path()).unwrap(), Recovered::RolledBack);
    assert!(!data.path().join("sync-state.nns").exists());
    assert!(!holding.exists());
    assert!(!staging.exists());
    assert_eq!(read(data.path(), SESSION), "fresh session");
    assert!(!data.path().join(JOURNAL_FILE).exists());
}

#[test]
fn a_held_imported_copy_that_cant_be_read_keeps_the_journal_until_it_can_be_checked() {
    use std::os::unix::fs::PermissionsExt;
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let (_engine, data) = crashed_before_the_marker(102);
    let staging = data.path().join(format!("{STAGING_PREFIX}102"));
    let held = holding_in(&staging).join(SESSION);
    std::fs::rename(data.path().join(SESSION), &held).unwrap();
    std::fs::set_permissions(&held, std::fs::Permissions::from_mode(0o000)).unwrap();
    assert!(matches!(
        recover_in(data.path()),
        Err(Failure::Stranded { .. })
    ));
    assert!(data.path().join(JOURNAL_FILE).is_file());
    assert!(held.exists());
    assert!(!data.path().join(SESSION).exists());
    std::fs::set_permissions(&held, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(recover_in(data.path()).unwrap(), Recovered::RolledBack);
    assert_eq!(read(data.path(), SESSION), "fresh session");
    assert_eq!(read(data.path(), "onboarding.json"), "fresh onboarding");
    assert!(!data.path().join("sync-state.nns").exists());
    assert!(!data.path().join(JOURNAL_FILE).exists());
}

#[test]
fn a_held_file_that_isnt_the_imported_copy_goes_back() {
    let (_engine, data) = crashed_before_the_marker(116);
    let staging = data.path().join(format!("{STAGING_PREFIX}116"));
    let held = holding_in(&staging).join(SESSION);
    std::fs::remove_file(data.path().join(SESSION)).unwrap();
    std::fs::write(&held, "a session the user saved meanwhile").unwrap();
    assert_eq!(recover_in(data.path()).unwrap(), Recovered::RolledBack);
    assert_eq!(
        read(data.path(), SESSION),
        "a session the user saved meanwhile"
    );
    assert_eq!(read(&set_aside(data.path(), 116), SESSION), "fresh session");
    assert!(!data.path().join(JOURNAL_FILE).exists());
}

#[test]
fn a_backup_folder_swapped_in_at_its_name_during_rollback_is_never_removed() {
    let (_engine, data) = crashed_before_the_marker(108);
    let backups = data.path().join(crate::adopt::BACKUPS_DIR);
    let aside = set_aside(data.path(), 108);
    let moved = backups.join("moved-aside");
    let swapped = std::cell::Cell::new(false);
    let swapping = |step: usize| -> std::io::Result<()> {
        if step == imp::ROLLBACK_TAKING && !swapped.get() {
            swapped.set(true);
            std::fs::rename(&aside, &moved)?;
            std::fs::create_dir(&aside)?;
        }
        Ok(())
    };
    let (dir, _) = imp::open_folder(data.path()).unwrap();
    assert_eq!(
        imp::recover_with(&dir, &swapping).unwrap(),
        Recovered::RolledBack
    );
    assert!(swapped.get());
    assert_eq!(read(data.path(), SESSION), "fresh session");
    assert_eq!(read(data.path(), "onboarding.json"), "fresh onboarding");
    assert!(aside.is_dir());
    assert!(moved.is_dir());
    assert!(std::fs::read_dir(data.path()).unwrap().all(|entry| {
        !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".retiring-")
    }));
    assert!(!data.path().join(JOURNAL_FILE).exists());
}

#[test]
fn a_file_restored_or_taken_out_never_replaces_one_already_at_its_name() {
    let data = tempfile::tempdir().unwrap();
    let (dir, _) = imp::open_folder(data.path()).unwrap();
    std::fs::create_dir(data.path().join("held")).unwrap();
    std::fs::write(data.path().join("held").join("a"), "held").unwrap();
    std::fs::write(data.path().join("a"), "live").unwrap();
    let held = dir.child("held").unwrap();
    let refused = held.rename_new("a", &dir, "a").unwrap_err();
    assert_eq!(refused.kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(read(data.path(), "a"), "live");
    assert_eq!(read(&data.path().join("held"), "a"), "held");
    std::fs::remove_file(data.path().join("a")).unwrap();
    held.rename_new("a", &dir, "a").unwrap();
    assert_eq!(read(data.path(), "a"), "held");
    assert!(!data.path().join("held").join("a").exists());
}

#[test]
fn a_move_never_falls_back_to_linking_and_unlinking_a_name_it_hasnt_checked() {
    let data = tempfile::tempdir().unwrap();
    let (dir, _) = imp::open_folder(data.path()).unwrap();
    std::fs::create_dir(data.path().join("held")).unwrap();
    std::fs::write(data.path().join("a"), "live").unwrap();
    let held = dir.child("held").unwrap();
    let refused = at::without_exclusive_rename(|| dir.rename_new("a", &held, "a")).unwrap_err();
    assert!(at::Dir::unsupported_move(&refused), "{refused:?}");
    assert_eq!(read(data.path(), "a"), "live");
    assert!(!data.path().join("held").join("a").exists());
}

#[test]
fn a_changed_staged_file_caught_mid_check_goes_back_to_staging_never_to_the_profile() {
    let (_engine, data) = crashed_before_the_marker(103);
    let staging = data.path().join(format!("{STAGING_PREFIX}103"));
    let checking = staging.join(format!("{}crashed", imp::CHECKING_PREFIX));
    std::fs::create_dir_all(&checking).unwrap();
    std::fs::write(checking.join("sync-state.nns"), "same name, other bytes").unwrap();
    assert_eq!(recover_in(data.path()).unwrap(), Recovered::RolledBack);
    assert!(!data.path().join("sync-state.nns").exists());
    assert_eq!(read(&staging, "sync-state.nns"), "same name, other bytes");
    assert!(!checking.exists());
    assert!(!data.path().join(JOURNAL_FILE).exists());
}

#[test]
fn a_changed_file_put_back_survives_a_second_crash_with_its_original_kept() {
    let (_engine, data) = crashed_before_the_marker(104);
    let staging = data.path().join(format!("{STAGING_PREFIX}104"));
    std::fs::remove_file(data.path().join(SESSION)).unwrap();
    std::fs::write(
        holding_in(&staging).join(SESSION),
        "a session the user saved meanwhile",
    )
    .unwrap();
    let crashing = |step: usize| -> std::io::Result<()> {
        if step == imp::ROLLBACK_TAKING {
            panic!("the machine lost power while replay took files out");
        }
        Ok(())
    };
    let (dir, _) = imp::open_folder(data.path()).unwrap();
    let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        imp::recover_with(&dir, &crashing)
    }));
    assert!(crashed.is_err());
    assert_eq!(
        read(data.path(), SESSION),
        "a session the user saved meanwhile"
    );
    assert_eq!(recover_in(data.path()).unwrap(), Recovered::RolledBack);
    assert_eq!(
        read(data.path(), SESSION),
        "a session the user saved meanwhile"
    );
    assert_eq!(read(&set_aside(data.path(), 104), SESSION), "fresh session");
    assert_eq!(read(data.path(), "onboarding.json"), "fresh onboarding");
    assert!(!data.path().join("sync-state.nns").exists());
    assert!(!data.path().join(JOURNAL_FILE).exists());
}

#[test]
fn a_folder_is_removed_through_a_fresh_folder_even_without_exclusive_moves() {
    let (engine, _) = three_documents();
    let data = fresh_nightly_start();
    let crashing = |step: usize| -> std::io::Result<()> {
        if step == AFTER_MARKER {
            panic!("the machine lost power after the marker");
        }
        Ok(())
    };
    let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        imp::import_with(engine.path(), data.path(), 105, &crashing)
    }));
    assert!(crashed.is_err());
    let staging = data.path().join(format!("{STAGING_PREFIX}105"));
    assert!(staging.is_dir());
    assert_eq!(
        at::without_exclusive_rename(|| recover_in(data.path())).unwrap(),
        Recovered::Committed
    );
    assert!(!staging.exists());
    assert!(std::fs::read_dir(data.path()).unwrap().all(|entry| {
        !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".retiring-")
    }));
    assert!(!data.path().join(JOURNAL_FILE).exists());
}

#[test]
fn a_failed_import_removes_only_the_staged_files_it_made_itself() {
    let (engine, _) = three_documents();
    let data = fresh_nightly_start();
    let staging = data.path().join(format!("{STAGING_PREFIX}106"));
    let swapping = |step: usize| -> std::io::Result<()> {
        if step == imp::JOURNAL_WRITTEN {
            std::fs::remove_file(staging.join("onboarding.json"))?;
            std::fs::write(staging.join("onboarding.json"), "written by someone else")?;
            return Err(std::io::Error::other("syncing the journal failed"));
        }
        Ok(())
    };
    let result = imp::import_with(engine.path(), data.path(), 106, &swapping);
    assert!(matches!(result, Err(Failure::Untouched(_))), "{result:?}");
    assert_eq!(read(&staging, "onboarding.json"), "written by someone else");
    assert!(!staging.join(SESSION).exists());
    assert!(!staging.join("sync-state.nns").exists());
    assert!(!data.path().join(JOURNAL_FILE).exists());
}

#[test]
fn an_imported_file_that_cant_be_read_keeps_the_journal_until_it_can_be_checked() {
    use std::os::unix::fs::PermissionsExt;
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let (_engine, data) = crashed_before_the_marker(107);
    let imported_file = data.path().join("sync-state.nns");
    std::fs::set_permissions(&imported_file, std::fs::Permissions::from_mode(0o000)).unwrap();
    assert!(matches!(
        recover_in(data.path()),
        Err(Failure::Stranded { .. })
    ));
    assert!(data.path().join(JOURNAL_FILE).is_file());
    assert!(imported_file.exists());
    std::fs::set_permissions(&imported_file, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(recover_in(data.path()).unwrap(), Recovered::RolledBack);
    assert!(!imported_file.exists());
    assert_eq!(read(data.path(), SESSION), "fresh session");
    assert_eq!(read(data.path(), "onboarding.json"), "fresh onboarding");
    assert!(!data.path().join(JOURNAL_FILE).exists());
}

fn oversized(path: &Path) {
    let file = std::fs::File::create(path).unwrap();
    file.set_len(MAX_FILE + 1).unwrap();
}

#[test]
fn a_held_file_too_large_to_be_the_imported_copy_goes_back_and_the_rollback_finishes() {
    let (_engine, data) = crashed_before_the_marker(109);
    let staging = data.path().join(format!("{STAGING_PREFIX}109"));
    std::fs::remove_file(data.path().join("sync-state.nns")).unwrap();
    oversized(&holding_in(&staging).join("sync-state.nns"));
    assert_eq!(recover_in(data.path()).unwrap(), Recovered::RolledBack);
    assert_eq!(
        std::fs::metadata(data.path().join("sync-state.nns"))
            .unwrap()
            .len(),
        MAX_FILE + 1
    );
    assert_eq!(read(data.path(), SESSION), "fresh session");
    assert!(!data.path().join(JOURNAL_FILE).exists());
}

#[test]
fn a_set_aside_folder_stays_at_its_journaled_name_when_a_file_in_it_cant_go_back() {
    let (_engine, data) = crashed_before_the_marker(110);
    let aside = set_aside(data.path(), 110);
    std::fs::remove_file(data.path().join("onboarding.json")).unwrap();
    let written = std::cell::Cell::new(false);
    let writing = |step: usize| -> std::io::Result<()> {
        if step == imp::ROLLBACK_TAKING && !written.get() {
            written.set(true);
            std::fs::write(data.path().join("onboarding.json"), "written meanwhile")?;
        }
        Ok(())
    };
    let (dir, _) = imp::open_folder(data.path()).unwrap();
    assert!(matches!(
        imp::recover_with(&dir, &writing),
        Err(Failure::Stranded { .. })
    ));
    assert!(written.get());
    assert_eq!(read(&aside, "onboarding.json"), "fresh onboarding");
    assert_eq!(read(data.path(), "onboarding.json"), "written meanwhile");
    assert!(data.path().join(JOURNAL_FILE).is_file());
    for folder in [
        data.path().to_path_buf(),
        data.path().join(crate::adopt::BACKUPS_DIR),
    ] {
        assert!(
            std::fs::read_dir(&folder).unwrap().all(|entry| !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".retiring-")),
            "{folder:?}"
        );
    }
}

#[test]
fn a_folder_with_anything_in_it_is_never_moved_aside_to_be_removed() {
    let data = tempfile::tempdir().unwrap();
    let (dir, _) = imp::open_folder(data.path()).unwrap();
    std::fs::create_dir(data.path().join("full")).unwrap();
    std::fs::write(data.path().join("full").join("kept"), "kept").unwrap();
    let full = dir.child("full").unwrap();
    imp::retire_dir(&dir, "full", &full).unwrap();
    assert_eq!(read(&data.path().join("full"), "kept"), "kept");
    assert_eq!(std::fs::read_dir(data.path()).unwrap().count(), 1);
}

#[test]
fn a_document_too_large_to_carry_leaves_no_staged_copy_behind() {
    let current = session(Some(11));
    let engine = webui_profile(&[(WEBUI_SESSION, &current)]);
    oversized(&documents_of(engine.path()).join("onboarding.json"));
    let data = fresh_nightly_start();
    let before = snapshot(data.path());
    let result = import(engine.path(), data.path(), 111);
    assert!(matches!(result, Err(Failure::Untouched(_))), "{result:?}");
    assert_eq!(snapshot(data.path()), before);
}

#[test]
fn a_backups_folder_made_by_someone_else_after_the_check_is_never_removed() {
    let (engine, _) = three_documents();
    let data = fresh_nightly_start();
    let backups = data.path().join(crate::adopt::BACKUPS_DIR);
    let reached_the_marker = std::cell::Cell::new(false);
    let racing = |step: usize| -> std::io::Result<()> {
        if step == imp::JOURNAL_WRITTEN {
            std::fs::create_dir(&backups)?;
        }
        if step == MARKER_STEP {
            reached_the_marker.set(true);
            panic!("the machine lost power before the marker");
        }
        Ok(())
    };
    let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        imp::import_with(engine.path(), data.path(), 112, &racing)
    }));
    assert!(crashed.is_err(), "{crashed:?}");
    assert!(reached_the_marker.get());
    assert!(data.path().join(JOURNAL_FILE).is_file());
    assert_eq!(recover_in(data.path()).unwrap(), Recovered::RolledBack);
    assert!(backups.is_dir());
    assert_eq!(std::fs::read_dir(&backups).unwrap().count(), 0);
    assert_eq!(read(data.path(), SESSION), "fresh session");
    assert_eq!(read(data.path(), "onboarding.json"), "fresh onboarding");
    assert!(!data.path().join(JOURNAL_FILE).exists());
}

#[test]
fn a_file_another_writer_put_at_a_target_before_the_install_is_never_removed() {
    let (engine, _) = three_documents();
    let data = fresh_nightly_start();
    let raced = data.path().join("sync-state.nns");
    let racing = |step: usize| -> std::io::Result<()> {
        if step == ASIDE_MOVES + MOVES_IN {
            std::fs::write(&raced, "state")?;
        }
        Ok(())
    };
    let result = imp::import_with(engine.path(), data.path(), 113, &racing);
    assert!(matches!(result, Err(Failure::Untouched(_))), "{result:?}");
    assert_eq!(read(data.path(), "sync-state.nns"), "state");
    assert_eq!(read(data.path(), SESSION), "fresh session");
    assert_eq!(read(data.path(), "onboarding.json"), "fresh onboarding");
    assert!(!data.path().join(format!("{STAGING_PREFIX}113")).exists());
    assert!(!data.path().join(JOURNAL_FILE).exists());
}

#[test]
fn a_folder_already_at_the_set_aside_name_is_never_read_or_removed() {
    let (engine, _) = three_documents();
    let data = fresh_nightly_start();
    let decoy = set_aside(data.path(), 114);
    std::fs::create_dir_all(&decoy).unwrap();
    std::fs::write(decoy.join(SESSION), "a decoy").unwrap();
    let before = snapshot(data.path());
    let result = import(engine.path(), data.path(), 114);
    assert!(matches!(result, Err(Failure::Untouched(_))), "{result:?}");
    assert_eq!(snapshot(data.path()), before);
}

#[test]
fn a_retiring_folder_no_journal_names_is_left_alone() {
    let data = fresh_nightly_start();
    let stray = data.path().join(".retiring-crashed").join(JOURNAL_FILE);
    std::fs::create_dir_all(data.path().join(".retiring-crashed")).unwrap();
    std::fs::write(&stray, "not a journal this import wrote").unwrap();
    let before = snapshot(data.path());
    assert_eq!(recover_in(data.path()).unwrap(), Recovered::Nothing);
    assert_eq!(snapshot(data.path()), before);
    assert!(!data.path().join(JOURNAL_FILE).exists());
}

fn add_to_journal(data: &Path, field: &str, value: serde_json::Value) {
    let path = data.join(JOURNAL_FILE);
    let mut journal: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    journal[field] = value;
    std::fs::write(&path, journal.to_string()).unwrap();
}

#[test]
fn a_journaled_removal_that_cant_put_a_folder_back_keeps_the_journal() {
    let (_engine, data) = crashed_before_the_marker(118);
    let staging_name = format!("{STAGING_PREFIX}118");
    let holder = data.path().join(".retiring-crashed");
    std::fs::create_dir_all(holder.join(&staging_name)).unwrap();
    std::fs::write(holder.join(&staging_name).join("inside"), "someone's").unwrap();
    add_to_journal(
        data.path(),
        "retiring",
        serde_json::json!({
            "within": "data",
            "holder": ".retiring-crashed",
            "name": staging_name,
            "identity": [1, 2],
        }),
    );
    assert!(matches!(
        recover_in(data.path()),
        Err(Failure::Stranded { .. })
    ));
    assert!(data.path().join(JOURNAL_FILE).is_file());
    assert_eq!(read(&holder.join(&staging_name), "inside"), "someone's");
    assert_eq!(
        journal_field(data.path(), "retiring")["holder"],
        ".retiring-crashed"
    );
}

fn journal_field(data: &Path, field: &str) -> serde_json::Value {
    let journal: serde_json::Value =
        serde_json::from_slice(&std::fs::read(data.join(JOURNAL_FILE)).unwrap()).unwrap();
    journal[field].clone()
}

#[test]
fn a_set_aside_folder_removal_cut_short_by_a_crash_finishes_on_the_next_start() {
    let (_engine, data) = crashed_before_the_marker(122);
    let crashing = |step: usize| -> std::io::Result<()> {
        if step == imp::ASIDE_RETIRED {
            panic!("the machine lost power right after the set-aside folder went");
        }
        Ok(())
    };
    let (dir, _) = imp::open_folder(data.path()).unwrap();
    let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        imp::recover_with(&dir, &crashing)
    }));
    assert!(crashed.is_err());
    assert!(data.path().join(JOURNAL_FILE).is_file());
    assert!(journal_field(data.path(), "retiring").is_null());
    assert!(journal_field(data.path(), "asideIdentity").is_null());
    assert!(!set_aside(data.path(), 122).exists());
    assert_eq!(recover_in(data.path()).unwrap(), Recovered::RolledBack);
    assert_eq!(read(data.path(), SESSION), "fresh session");
    assert_eq!(read(data.path(), "onboarding.json"), "fresh onboarding");
    assert!(!data.path().join("sync-state.nns").exists());
    assert!(!data.path().join(crate::adopt::BACKUPS_DIR).exists());
    assert!(!data.path().join(JOURNAL_FILE).exists());
}

#[test]
fn an_unrelated_recorded_removal_never_forgets_a_missing_set_aside_folder() {
    let (_engine, data) = crashed_before_the_marker(123);
    let aside = set_aside(data.path(), 123);
    let moved = data
        .path()
        .join(crate::adopt::BACKUPS_DIR)
        .join("moved-away");
    std::fs::rename(&aside, &moved).unwrap();
    add_to_journal(
        data.path(),
        "retiring",
        serde_json::json!({
            "within": "staging",
            "holder": ".retiring-gone",
            "name": ".holding-gone",
            "identity": [1, 2],
        }),
    );
    assert!(matches!(
        recover_in(data.path()),
        Err(Failure::Stranded { .. })
    ));
    assert!(!journal_field(data.path(), "asideIdentity").is_null());
    assert_eq!(read(&moved, SESSION), "fresh session");
}

#[test]
fn a_committed_import_finishes_a_recorded_staging_removal_without_opening_backups() {
    let (engine, current) = three_documents();
    let data = fresh_nightly_start();
    let crashing = |step: usize| -> std::io::Result<()> {
        if step == AFTER_MARKER {
            panic!("the machine lost power after the marker");
        }
        Ok(())
    };
    let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        imp::import_with(engine.path(), data.path(), 124, &crashing)
    }));
    assert!(crashed.is_err());
    add_to_journal(
        data.path(),
        "retiring",
        serde_json::json!({
            "within": "data",
            "holder": ".retiring-gone",
            "name": format!("{STAGING_PREFIX}124"),
            "identity": [1, 2],
        }),
    );
    let backups = data.path().join(crate::adopt::BACKUPS_DIR);
    std::fs::rename(&backups, data.path().join("Backups-moved")).unwrap();
    std::fs::write(&backups, "a file, not a folder").unwrap();
    assert_eq!(recover_in(data.path()).unwrap(), Recovered::Committed);
    assert_eq!(read(data.path(), SESSION), current);
    assert_eq!(
        read(data.path(), crate::adopt::BACKUPS_DIR),
        "a file, not a folder"
    );
    assert!(!data.path().join(JOURNAL_FILE).exists());
}

#[test]
fn a_set_aside_folder_that_is_gone_keeps_the_journal_and_the_import_in_place() {
    let (_engine, data) = crashed_before_the_marker(117);
    let aside = set_aside(data.path(), 117);
    let moved = data
        .path()
        .join(crate::adopt::BACKUPS_DIR)
        .join("moved-away");
    std::fs::rename(&aside, &moved).unwrap();
    assert!(matches!(
        recover_in(data.path()),
        Err(Failure::Stranded { .. })
    ));
    assert!(data.path().join(JOURNAL_FILE).is_file());
    assert_eq!(read(&moved, SESSION), "fresh session");
    assert_eq!(read(&moved, "onboarding.json"), "fresh onboarding");
    assert!(data.path().join("sync-state.nns").exists());
}

#[test]
fn a_folder_swapped_in_right_after_the_set_aside_mkdir_is_never_used() {
    let (engine, _) = three_documents();
    let data = fresh_nightly_start();
    let aside = set_aside(data.path(), 119);
    let swapping = |step: usize| -> std::io::Result<()> {
        if step == imp::ASIDE_MADE {
            std::fs::remove_dir(&aside)?;
            std::fs::create_dir(&aside)?;
            std::fs::write(aside.join(SESSION), "a decoy")?;
        }
        Ok(())
    };
    let result = imp::import_with(engine.path(), data.path(), 119, &swapping);
    assert!(matches!(result, Err(Failure::Untouched(_))), "{result:?}");
    assert_eq!(read(&aside, SESSION), "a decoy");
    assert_eq!(read(data.path(), SESSION), "fresh session");
    assert_eq!(read(data.path(), "onboarding.json"), "fresh onboarding");
    assert!(!data.path().join("sync-state.nns").exists());
    assert!(!data.path().join(JOURNAL_FILE).exists());
}

#[test]
fn a_crash_before_any_install_never_takes_a_live_file_out() {
    let (engine, _) = three_documents();
    let data = fresh_nightly_start();
    let raced = data.path().join("sync-state.nns");
    let crashing = |step: usize| -> std::io::Result<()> {
        if step == ASIDE_MOVES {
            std::fs::write(&raced, "state")?;
            panic!("the machine lost power while setting files aside");
        }
        Ok(())
    };
    let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        imp::import_with(engine.path(), data.path(), 120, &crashing)
    }));
    assert!(crashed.is_err());
    assert_eq!(recover_in(data.path()).unwrap(), Recovered::RolledBack);
    assert_eq!(read(data.path(), "sync-state.nns"), "state");
    assert_eq!(read(data.path(), SESSION), "fresh session");
    assert_eq!(read(data.path(), "onboarding.json"), "fresh onboarding");
    assert!(!data.path().join(JOURNAL_FILE).exists());
}

#[test]
fn a_committed_import_finishes_even_with_a_file_named_backups() {
    let (engine, current) = three_documents();
    let data = tempfile::tempdir().unwrap();
    std::fs::write(
        data.path().join(crate::adopt::BACKUPS_DIR),
        "a file, not a folder",
    )
    .unwrap();
    let after_marker = MOVES_IN + 3;
    let crashing = |step: usize| -> std::io::Result<()> {
        if step == after_marker {
            panic!("the machine lost power after the marker");
        }
        Ok(())
    };
    let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        imp::import_with(engine.path(), data.path(), 121, &crashing)
    }));
    assert!(crashed.is_err());
    assert!(data.path().join(JOURNAL_FILE).is_file());
    assert_eq!(recover_in(data.path()).unwrap(), Recovered::Committed);
    assert_eq!(read(data.path(), SESSION), current);
    assert_eq!(
        read(data.path(), crate::adopt::BACKUPS_DIR),
        "a file, not a folder"
    );
    assert!(!data.path().join(JOURNAL_FILE).exists());
}

#[cfg(target_os = "linux")]
#[test]
fn a_folder_holding_a_name_that_isnt_utf8_counts_as_full() {
    use std::os::unix::ffi::OsStrExt;
    let data = tempfile::tempdir().unwrap();
    let (dir, _) = imp::open_folder(data.path()).unwrap();
    std::fs::create_dir(data.path().join("full")).unwrap();
    std::fs::write(
        data.path()
            .join("full")
            .join(std::ffi::OsStr::from_bytes(b"\xff")),
        "kept",
    )
    .unwrap();
    let full = dir.child("full").unwrap();
    assert!(!full.is_empty().unwrap());
    imp::retire_dir(&dir, "full", &full).unwrap();
    assert_eq!(
        std::fs::read_dir(data.path().join("full")).unwrap().count(),
        1
    );
    assert_eq!(std::fs::read_dir(data.path()).unwrap().count(), 1);
}

#[test]
fn a_versionless_session_that_stamping_would_push_over_the_cap_leaves_nothing_behind() {
    let padding = usize::try_from(MAX_FILE).unwrap() - 11;
    let mut versionless = String::with_capacity(padding + 10);
    versionless.push_str("{\"pad\":\"");
    versionless.extend(std::iter::repeat_n('a', padding));
    versionless.push_str("\"}");
    assert_eq!(versionless.len() as u64, MAX_FILE - 1);
    let engine = webui_profile(&[(WEBUI_SESSION, &versionless)]);
    drop(versionless);
    let data = fresh_nightly_start();
    let before = snapshot(data.path());
    let result = import(engine.path(), data.path(), 115);
    assert!(matches!(result, Err(Failure::Untouched(_))), "{result:?}");
    assert_eq!(snapshot(data.path()), before);
}

#[test]
fn a_file_named_backups_never_blocks_an_import_that_set_nothing_aside() {
    let (engine, current) = three_documents();
    let data = tempfile::tempdir().unwrap();
    std::fs::write(
        data.path().join(crate::adopt::BACKUPS_DIR),
        "a file, not a folder",
    )
    .unwrap();
    assert_eq!(
        import(engine.path(), data.path(), 125).unwrap(),
        Imported::Done {
            files: 3,
            kept_aside: None
        }
    );
    assert_eq!(
        read(data.path(), crate::adopt::BACKUPS_DIR),
        "a file, not a folder"
    );
    assert_eq!(read(data.path(), SESSION), current);
    assert!(imported(data.path()));
}

#[test]
fn a_file_named_backups_stops_an_import_that_must_set_files_aside_and_changes_nothing() {
    let (engine, _) = three_documents();
    let data = fresh_nightly_start();
    std::fs::write(
        data.path().join(crate::adopt::BACKUPS_DIR),
        "a file, not a folder",
    )
    .unwrap();
    let before = snapshot(data.path());
    let result = import(engine.path(), data.path(), 126);
    assert!(matches!(result, Err(Failure::Untouched(_))), "{result:?}");
    assert_eq!(snapshot(data.path()), before);
}

fn crashed_after_the_marker(stamp: u128) -> (tempfile::TempDir, tempfile::TempDir, String) {
    let (engine, current) = three_documents();
    let data = fresh_nightly_start();
    let crashing = |step: usize| -> std::io::Result<()> {
        if step == AFTER_MARKER {
            panic!("the machine lost power after the marker");
        }
        Ok(())
    };
    let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        imp::import_with(engine.path(), data.path(), stamp, &crashing)
    }));
    assert!(crashed.is_err());
    assert!(data.path().join(JOURNAL_FILE).is_file());
    (engine, data, current)
}

#[test]
fn a_marker_that_cant_be_read_stops_the_start_and_undoes_nothing() {
    let (_engine, data, current) = crashed_after_the_marker(126);
    std::fs::write(data.path().join(MARKER_FILE), "not json").unwrap();
    assert!(matches!(
        recover_in(data.path()),
        Err(Failure::Stranded { .. })
    ));
    assert!(data.path().join(JOURNAL_FILE).is_file());
    assert_eq!(read(data.path(), SESSION), current);
    assert_eq!(read(data.path(), MARKER_FILE), "not json");
    assert!(data.path().join("sync-state.nns").exists());
}

#[test]
fn a_folder_put_at_the_staging_name_after_a_commit_is_left_alone() {
    let (_engine, data, current) = crashed_after_the_marker(127);
    let staging = data.path().join(format!("{STAGING_PREFIX}127"));
    let moved = data.path().join("moved-staging");
    std::fs::rename(&staging, &moved).unwrap();
    std::fs::create_dir(&staging).unwrap();
    assert_eq!(recover_in(data.path()).unwrap(), Recovered::Committed);
    assert!(staging.is_dir());
    assert!(moved.is_dir());
    assert_eq!(read(data.path(), SESSION), current);
    assert!(!data.path().join(JOURNAL_FILE).exists());
}

#[test]
fn a_folder_put_at_the_staging_name_before_a_rollback_stops_the_start() {
    let (_engine, data) = crashed_before_the_marker(128);
    let staging = data.path().join(format!("{STAGING_PREFIX}128"));
    let moved = data.path().join("moved-staging");
    std::fs::rename(&staging, &moved).unwrap();
    std::fs::create_dir(&staging).unwrap();
    assert!(matches!(
        recover_in(data.path()),
        Err(Failure::Stranded { .. })
    ));
    assert!(staging.is_dir());
    assert!(moved.is_dir());
    assert!(data.path().join(JOURNAL_FILE).is_file());
}

struct ReadableAgain(Option<std::path::PathBuf>);

impl Drop for ReadableAgain {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        if let Some(path) = &self.0 {
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
        }
    }
}

fn committed_with_staging_replaced_by(
    stamp: u128,
    replace: impl FnOnce(&Path) -> Option<std::path::PathBuf>,
) {
    let (_engine, data, current) = crashed_after_the_marker(stamp);
    let staging = data.path().join(format!("{STAGING_PREFIX}{stamp}"));
    std::fs::rename(&staging, data.path().join("moved-staging")).unwrap();
    let _readable_again = ReadableAgain(replace(&staging));
    let before = std::fs::symlink_metadata(&staging).unwrap();
    assert_eq!(recover_in(data.path()).unwrap(), Recovered::Committed);
    let after = std::fs::symlink_metadata(&staging).unwrap();
    assert_eq!((before.dev(), before.ino()), (after.dev(), after.ino()));
    assert_eq!(read(data.path(), SESSION), current);
    assert!(!data.path().join(JOURNAL_FILE).exists());
}

#[test]
fn a_file_at_the_staging_name_is_left_alone_and_a_committed_import_finishes() {
    committed_with_staging_replaced_by(129, |staging| {
        std::fs::write(staging, "a file, not a folder").unwrap();
        None
    });
}

#[test]
fn a_link_at_the_staging_name_is_left_alone_and_a_committed_import_finishes() {
    let elsewhere = tempfile::tempdir().unwrap();
    committed_with_staging_replaced_by(130, |staging| {
        std::os::unix::fs::symlink(elsewhere.path(), staging).unwrap();
        None
    });
    assert!(elsewhere.path().is_dir());
}

#[test]
fn an_unreadable_folder_at_the_staging_name_is_left_alone_and_a_committed_import_finishes() {
    use std::os::unix::fs::PermissionsExt;
    committed_with_staging_replaced_by(131, |staging| {
        std::fs::create_dir(staging).unwrap();
        std::fs::set_permissions(staging, std::fs::Permissions::from_mode(0o000)).unwrap();
        Some(staging.to_path_buf())
    });
}

#[test]
fn a_staging_folder_rollback_remakes_survives_a_crash_before_the_journal_names_it() {
    let (_engine, data) = crashed_before_the_marker(132);
    let staging = data.path().join(format!("{STAGING_PREFIX}132"));
    std::fs::remove_dir(&staging).unwrap();
    let crashing = |step: usize| -> std::io::Result<()> {
        if step == imp::STAGING_REMADE {
            panic!("the machine lost power right after the staging folder was made again");
        }
        Ok(())
    };
    let (dir, _) = imp::open_folder(data.path()).unwrap();
    let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        imp::recover_with(&dir, &crashing)
    }));
    assert!(crashed.is_err());
    assert!(staging.is_dir());
    assert_eq!(recover_in(data.path()).unwrap(), Recovered::RolledBack);
    assert_eq!(read(data.path(), SESSION), "fresh session");
    assert_eq!(read(data.path(), "onboarding.json"), "fresh onboarding");
    assert!(!data.path().join("sync-state.nns").exists());
    assert!(!data.path().join(JOURNAL_FILE).exists());
}

#[test]
fn a_versionless_session_rejected_after_stamping_leaves_no_staged_copy() {
    let engine = webui_profile(&[(WEBUI_SESSION, r#"{"windows":"not a list"}"#)]);
    let data = fresh_nightly_start();
    let before = snapshot(data.path());
    let result = import(engine.path(), data.path(), 133);
    assert!(matches!(result, Err(Failure::Untouched(_))), "{result:?}");
    assert_eq!(snapshot(data.path()), before);
}

#[test]
fn a_telemetry_choice_the_new_app_already_has_is_never_replaced_by_the_earlier_one() {
    let current = session(Some(11));
    let engine = webui_profile(&[
        (WEBUI_SESSION, &current),
        ("telemetry.json", r#"{"version":2,"sharing":true}"#),
        ("telemetry-queue.json", "events the earlier app queued"),
        ("telemetry-daily.json", "the earlier app's daily state"),
        ("onboarding.json", r#"{"done":true}"#),
    ]);
    let data = fresh_nightly_start();
    std::fs::write(
        data.path().join("telemetry.json"),
        r#"{"version":2,"sharing":false}"#,
    )
    .unwrap();
    std::fs::write(
        data.path().join("telemetry-queue.json"),
        "the new app's queue",
    )
    .unwrap();
    assert!(matches!(
        import(engine.path(), data.path(), 134).unwrap(),
        Imported::Done { .. }
    ));
    assert_eq!(
        read(data.path(), "telemetry.json"),
        r#"{"version":2,"sharing":false}"#
    );
    assert_eq!(
        read(data.path(), "telemetry-queue.json"),
        "the new app's queue"
    );
    assert!(!data.path().join("telemetry-daily.json").exists());
    let aside = set_aside(data.path(), 134);
    assert!(!aside.join("telemetry.json").exists());
    assert!(!aside.join("telemetry-queue.json").exists());
    assert_eq!(read(data.path(), SESSION), current);
}

#[test]
fn staged_files_that_cant_be_cleared_keep_the_journal_for_the_next_start() {
    use std::os::unix::fs::PermissionsExt;
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let (engine, _) = three_documents();
    let data = fresh_nightly_start();
    let staging = data.path().join(format!("{STAGING_PREFIX}135"));
    let _readable_again = ReadableAgain(Some(staging.clone()));
    let locking = |step: usize| -> std::io::Result<()> {
        if step == imp::JOURNAL_WRITTEN {
            std::fs::set_permissions(&staging, std::fs::Permissions::from_mode(0o500))?;
            return Err(std::io::Error::other("syncing the journal failed"));
        }
        Ok(())
    };
    let result = imp::import_with(engine.path(), data.path(), 135, &locking);
    assert!(
        matches!(result, Err(Failure::Stranded { .. })),
        "{result:?}"
    );
    assert!(data.path().join(JOURNAL_FILE).is_file());
    assert!(staging.join(SESSION).exists());
    std::fs::set_permissions(&staging, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(recover_in(data.path()).unwrap(), Recovered::RolledBack);
    assert!(!staging.exists());
    assert!(!data.path().join(JOURNAL_FILE).exists());
    assert_eq!(read(data.path(), SESSION), "fresh session");
}

#[test]
fn a_second_name_for_the_earlier_documents_folder_counts_as_overlapping() {
    let root = tempfile::tempdir().unwrap();
    let engine = root.path().join("engine");
    let documents = documents_of(&engine);
    std::fs::create_dir_all(&documents).unwrap();
    let alias = root.path().join("alias");
    std::os::unix::fs::symlink(&documents, &alias).unwrap();
    assert!(imp::overlap(&engine, &alias).is_some());
}

#[test]
fn folders_that_are_one_folder_by_identity_count_as_overlapping() {
    let root = tempfile::tempdir().unwrap();
    let engine = root.path().join("engine");
    let documents = documents_of(&engine);
    std::fs::create_dir_all(&documents).unwrap();
    let elsewhere = root.path().join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    let alias = root.path().join("alias");
    std::os::unix::fs::symlink(&documents, &alias).unwrap();
    let parent_alias = root.path().join("parent-alias");
    std::os::unix::fs::symlink(&engine, &parent_alias).unwrap();
    assert!(imp::same_folder_chain(&alias, &documents));
    assert!(imp::same_folder_chain(&documents, &parent_alias));
    assert!(!imp::same_folder_chain(&engine, &elsewhere));
    assert!(imp::overlap(&engine, &alias).is_some());
    assert!(imp::overlap(&engine, &elsewhere).is_none());
}

fn files_named(folder: &Path, name: &str) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(files_named(&path, name));
        } else if path.file_name().is_some_and(|file| file == name) {
            found.push(path);
        }
    }
    found
}

#[test]
fn a_staged_file_that_cant_be_read_keeps_the_journal_until_it_can_be_checked() {
    use std::os::unix::fs::PermissionsExt;
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let (engine, _) = three_documents();
    let data = fresh_nightly_start();
    let crashing = |step: usize| -> std::io::Result<()> {
        if step == 1 {
            panic!("the machine lost power before anything was set aside");
        }
        Ok(())
    };
    let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        imp::import_with(engine.path(), data.path(), 136, &crashing)
    }));
    assert!(crashed.is_err());
    let staging = data.path().join(format!("{STAGING_PREFIX}136"));
    let staged = staging.join(SESSION);
    std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o000)).unwrap();
    assert!(matches!(
        recover_in(data.path()),
        Err(Failure::Stranded { .. })
    ));
    assert!(data.path().join(JOURNAL_FILE).is_file());
    let held = files_named(&staging, SESSION);
    assert_eq!(held.len(), 1);
    std::fs::set_permissions(&held[0], std::fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(recover_in(data.path()).unwrap(), Recovered::RolledBack);
    assert!(!staging.exists());
    assert!(!data.path().join(JOURNAL_FILE).exists());
    assert_eq!(read(data.path(), SESSION), "fresh session");
}

#[test]
fn an_original_gone_from_both_names_during_rollback_keeps_the_journal() {
    let (_engine, data) = crashed_before_the_marker(140);
    let original = set_aside(data.path(), 140).join(SESSION);
    let losing = |step: usize| -> std::io::Result<()> {
        if step == imp::ROLLBACK_RESTORING && original.exists() {
            std::fs::remove_file(&original)?;
        }
        Ok(())
    };
    let (dir, _) = imp::open_folder(data.path()).unwrap();
    match imp::recover_with(&dir, &losing) {
        Err(Failure::Stranded { undo, .. }) => {
            assert!(undo.contains(&format!("putting {SESSION} back")), "{undo}")
        }
        other => panic!("rollback finished without the original: {other:?}"),
    }
    assert!(!data.path().join(SESSION).exists());
    assert!(data.path().join(JOURNAL_FILE).is_file());
}

#[test]
fn an_original_already_back_at_its_name_lets_the_rollback_finish() {
    let (_engine, data) = crashed_before_the_marker(141);
    let original = set_aside(data.path(), 141).join(SESSION);
    let live = data.path().join(SESSION);
    let returning = |step: usize| -> std::io::Result<()> {
        if step == imp::ROLLBACK_RESTORING && original.exists() && !live.exists() {
            std::fs::rename(&original, &live)?;
        }
        Ok(())
    };
    let (dir, _) = imp::open_folder(data.path()).unwrap();
    assert_eq!(
        imp::recover_with(&dir, &returning).unwrap(),
        Recovered::RolledBack
    );
    assert_eq!(read(data.path(), SESSION), "fresh session");
    assert_eq!(read(data.path(), "onboarding.json"), "fresh onboarding");
    assert!(!data.path().join(JOURNAL_FILE).exists());
}

#[test]
fn an_entry_at_the_marker_name_that_isnt_a_marker_is_reported_and_left_alone() {
    let (engine, _) = three_documents();
    let as_folder = tempfile::tempdir().unwrap();
    std::fs::create_dir(as_folder.path().join(MARKER_FILE)).unwrap();
    let unreadable = tempfile::tempdir().unwrap();
    std::fs::write(unreadable.path().join(MARKER_FILE), "not json").unwrap();
    for data in [&as_folder, &unreadable] {
        let before = snapshot(data.path());
        let result = import(engine.path(), data.path(), 142);
        assert!(matches!(result, Err(Failure::Untouched(_))), "{result:?}");
        assert_eq!(snapshot(data.path()), before);
    }
}

#[test]
fn a_start_decides_its_backup_only_after_an_interrupted_import_is_put_back() {
    let (engine, _) = three_documents();
    let data = fresh_nightly_start();
    let crashing = |step: usize| -> std::io::Result<()> {
        if step == ASIDE_MOVES + 1 {
            panic!("the machine lost power after setting the earlier files aside");
        }
        Ok(())
    };
    let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        imp::import_with(engine.path(), data.path(), 143, &crashing)
    }));
    assert!(crashed.is_err());
    assert!(data.path().join(JOURNAL_FILE).is_file());
    assert!(!data.path().join(SESSION).exists());
    assert_eq!(
        crate::adopt::decide(data.path(), true),
        crate::adopt::Prepared::Fresh
    );
    assert_eq!(recover_in(data.path()).unwrap(), Recovered::RolledBack);
    assert_eq!(read(data.path(), SESSION), "fresh session");
    assert!(matches!(
        crate::adopt::decide(data.path(), true),
        crate::adopt::Prepared::Needed(_)
    ));
}

#[test]
fn a_committed_import_counts_as_adopted_on_the_next_start() {
    let (engine, _) = three_documents();
    let data = tempfile::tempdir().unwrap();
    assert!(matches!(
        import(engine.path(), data.path(), 144).unwrap(),
        Imported::Done { files: 3, .. }
    ));
    assert!(has_valid_marker(data.path()));
    assert_eq!(
        crate::adopt::decide(data.path(), true),
        crate::adopt::Prepared::AlreadyAdopted
    );
}
