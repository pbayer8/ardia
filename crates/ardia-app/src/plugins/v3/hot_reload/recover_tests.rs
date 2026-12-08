use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant};

use ardia_ui::plugins::disclosure::AccessToggle;
use parking_lot::{Condvar, Mutex};
use serde_json::json;

use super::super::fake_engine::{FakeEngine, PLUGIN, WAIT, manager, plugin};
use super::tests::{started, tracked};
use super::*;

fn approved(manager: &Arc<Manager>, id: &str) {
    manager.discover();
    assert_eq!(manager.set_grant(id, AccessToggle::Enabled, true), Ok(true));
}

fn watched(manager: &Arc<Manager>) -> Arc<HotReloader> {
    let hot = HotReloader::new(manager);
    hot.track(manager.hot_targets());
    assert!(hot.idle(WAIT));
    hot
}

#[test]
fn a_plugin_that_never_started_comes_up_when_the_fix_is_saved() {
    let data = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    plugin(data.path(), json!({}));
    let dir = data.path().join("Plugins").join(PLUGIN);
    std::fs::write(dir.join("main.ts"), "throw new Error('typo');\n").unwrap();
    let engine = FakeEngine::with_profiles(&["Default"]);
    let manager = manager(data.path(), config.path(), &engine, false);
    approved(&manager, PLUGIN);
    assert!(manager.enable(PLUGIN).is_err());
    let hot = watched(&manager);
    assert_eq!(hot.tracked(), vec![PLUGIN.to_owned()]);

    std::fs::write(dir.join("main.ts"), "export const fixed = 1;\n").unwrap();
    let plan = hot.rescan(PLUGIN).expect("the fix is seen");
    assert_eq!(apply(&manager, PLUGIN, &plan), Ok(()));
    assert!(manager.is_running(PLUGIN));
    assert!(manager.settle_extensions(WAIT));
    manager.shutdown();
}

#[test]
fn a_manifest_that_stops_parsing_stays_watched_until_it_parses_again() {
    let data = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    plugin(data.path(), json!({}));
    let engine = FakeEngine::with_profiles(&["Default"]);
    let manager = manager(data.path(), config.path(), &engine, false);
    started(&manager, PLUGIN);
    let hot = watched(&manager);
    let dir = manager.running(PLUGIN).unwrap().dir.clone();
    let good = std::fs::read_to_string(dir.join("plugin.json")).unwrap();

    std::fs::write(dir.join("plugin.json"), "{ not json").unwrap();
    let plan = hot.rescan(PLUGIN).expect("the broken save is seen");
    assert!(apply(&manager, PLUGIN, &plan).is_err());
    assert!(!manager.is_running(PLUGIN));
    hot.track(manager.hot_targets());
    assert!(hot.idle(WAIT));
    assert_eq!(
        hot.tracked(),
        vec![PLUGIN.to_owned()],
        "an enabled plugin with a broken plugin.json is still watched"
    );

    std::fs::write(dir.join("plugin.json"), good).unwrap();
    let plan = hot.rescan(PLUGIN).expect("the fix is seen");
    assert!(plan.restarts_runtime());
    assert_eq!(apply(&manager, PLUGIN, &plan), Ok(()));
    assert!(manager.is_running(PLUGIN));
    assert!(manager.settle_extensions(WAIT));
    manager.shutdown();
}

struct Gate {
    closed: Mutex<bool>,
    opened: Condvar,
    blocking: Mutex<bool>,
    entered: Mutex<Option<Sender<String>>>,
}

impl Gate {
    fn scanner(self: &Arc<Self>) -> Scanner {
        let gate = Arc::clone(self);
        Arc::new(move |dir: &Path| {
            if *gate.blocking.lock() {
                if let Some(entered) = gate.entered.lock().as_ref() {
                    let name = std::thread::current().name().unwrap_or("").to_owned();
                    let _ = entered.send(name);
                }
                let mut closed = gate.closed.lock();
                while *closed {
                    gate.opened.wait(&mut closed);
                }
            }
            Fingerprint::scan(dir)
        })
    }

    fn open(&self) {
        *self.closed.lock() = false;
        self.opened.notify_all();
    }
}

#[test]
fn scans_run_on_the_worker_and_stopping_never_waits_for_one() {
    let data = tempfile::tempdir().unwrap();
    let config = tempfile::tempdir().unwrap();
    plugin(data.path(), json!({}));
    let engine = FakeEngine::with_profiles(&["Default"]);
    let manager = manager(data.path(), config.path(), &engine, false);
    started(&manager, PLUGIN);
    let (entered, inside) = channel();
    let gate = Arc::new(Gate {
        closed: Mutex::new(true),
        opened: Condvar::new(),
        blocking: Mutex::new(false),
        entered: Mutex::new(Some(entered)),
    });
    let hot = HotReloader::build(&manager, true, gate.scanner());
    hot.track(vec![tracked(&manager, PLUGIN)]);
    assert!(hot.idle(WAIT));
    manager.install_hot(Arc::clone(&hot));
    *gate.blocking.lock() = true;
    let dir = manager.running(PLUGIN).unwrap().dir.clone();
    std::fs::write(dir.join("main.ts"), "export const v = 3;\n").unwrap();
    hot.noticed(&[shown(&dir)], Instant::now());

    let thread = inside.recv_timeout(WAIT).expect("the rescan starts");
    assert_eq!(thread, WORKER, "the timer thread never scans");
    assert!(hot.working());
    let stopping = Instant::now();
    hot.stop();
    assert!(
        hot.settle(Instant::now() + Duration::from_secs(1))
            .is_empty()
    );
    hot.track(vec![tracked(&manager, PLUGIN)]);
    let closing = Instant::now();
    manager.shutdown();
    assert!(
        stopping.elapsed() < Duration::from_secs(2),
        "stop and shutdown took {:?} while a scan was busy",
        stopping.elapsed()
    );
    assert!(closing.elapsed() < super::super::manager::SHUTDOWN_BUDGET);

    gate.open();
    let deadline = Instant::now() + WAIT;
    while hot.working() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(!hot.working(), "the worker lets go once its scan ends");
    assert!(hot.tracked().is_empty());
}
