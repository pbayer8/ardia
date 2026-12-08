use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ardia_app::sync_engine::ui_bridge;
use ardia_app::{AppCoordinator, CoordinatorConfig};
use ardia_engine::{BrowserEngine, MockBrowserEngine};
use ardia_state::ids::IdGen;
use ardia_state::persistence::session::{LoadOptions, SessionData};
use ardia_state::{BrowserState, BrowserStore};
use ardia_ui::UiHost;
use serde_json::json;

const HELD: Duration = Duration::from_millis(1500);

fn blocked_sync_doc(dir: &Path) -> (PathBuf, std::sync::mpsc::Sender<()>) {
    blocked_doc(dir, json!({"v": 1, "enabled": false, "deviceId": "dev"}))
}

fn blocked_doc(dir: &Path, text: serde_json::Value) -> (PathBuf, std::sync::mpsc::Sender<()>) {
    let doc = dir.join("sync.json");
    let made = std::process::Command::new("mkfifo")
        .arg(&doc)
        .status()
        .expect("mkfifo runs");
    assert!(made.success());
    let (release, released) = std::sync::mpsc::channel::<()>();
    let path = doc.clone();
    std::thread::spawn(move || {
        let _ = released.recv_timeout(HELD);
        serve_every_reader(&path, text.to_string().as_bytes());
    });
    (doc, release)
}

fn serve_every_reader(fifo: &Path, text: &[u8]) {
    use std::io::Write;
    use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        let still_fifo = std::fs::symlink_metadata(fifo).is_ok_and(|m| m.file_type().is_fifo());
        if !still_fifo {
            return;
        }
        let opened = std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(fifo);
        if let Ok(mut reader_end) = opened
            && reader_end.metadata().is_ok_and(|m| m.file_type().is_fifo())
        {
            let _ = reader_end.write_all(text);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn coordinator(dir: &Path) -> Arc<AppCoordinator> {
    let store = Arc::new(BrowserStore::in_memory(
        BrowserState::from_session(
            SessionData::fresh(LoadOptions::default()),
            1_795_000_000_000,
        ),
        IdGen::with_launch("syncinit"),
    ));
    let engine: Arc<dyn BrowserEngine> = Arc::new(MockBrowserEngine::started());
    let app = AppCoordinator::new(
        store,
        engine,
        CoordinatorConfig {
            data_dir: Some(dir.to_path_buf()),
            scratch: true,
            ..CoordinatorConfig::default()
        },
    );
    app.start();
    app.pump();
    app
}

fn pump_until(app: &AppCoordinator, done: impl Fn(&AppCoordinator) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done(app) {
        assert!(Instant::now() < deadline, "timed out waiting");
        app.pump();
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_cold_sync_start_begun_with_sharing_off_counts_nothing_after_sharing_turns_on() {
    let _scope = ardia_telemetry::scope::isolated();
    let telemetry_dir = tempfile::tempdir().unwrap();
    std::fs::write(
        telemetry_dir.path().join("telemetry.json"),
        json!({"version": 2, "sharing": false, "installId": "11111111-2222-4333-8444-555555555555", "decidedAt": 1, "askDoneAt": 1, "epoch": "sync-init-off"}).to_string(),
    )
    .unwrap();
    let (client, _) = ardia_telemetry::client::start(ardia_telemetry::Config {
        data_dir: telemetry_dir.path().to_path_buf(),
        info: ardia_telemetry::AppInfo {
            isolated: true,
            ..ardia_telemetry::AppInfo::default()
        },
        url: None,
        poster: None,
        continuing: true,
        launch_props: serde_json::Map::new(),
    });
    assert!(ardia_telemetry::consent_now().is_none());
    let dir = tempfile::tempdir().unwrap();
    let (_, release) = blocked_sync_doc(dir.path());
    let app = coordinator(dir.path());
    app.sync_command(ardia_ui::host::SyncCommand::Refresh);
    app.pump();
    client.set_sharing(true, ardia_telemetry::SharingSource::Settings, None);
    let on = ardia_telemetry::consent_now();
    assert!(on.is_some());
    drop(release);
    pump_until(&app, |app| ui_bridge::running(app).is_some());
    let fields = ardia_telemetry::counts::take(on.as_ref());
    assert!(
        fields.get("sync_cold_inits").is_none() && fields.get("sync_cold_init_ms").is_none(),
        "a cold start begun with sharing off was counted after it turned on: {fields:?}"
    );
    app.begin_shutdown();
    ardia_telemetry::client::stop();
}
