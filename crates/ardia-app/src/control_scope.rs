use std::cell::Cell;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use parking_lot::Mutex;

static NEXT_SCOPE: AtomicU64 = AtomicU64::new(1);

thread_local! {
    static CURRENT: Cell<ControlScope> = const { Cell::new(ControlScope::PROCESS) };
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ControlScope(u64);

#[must_use = "the scope ends when this guard drops"]
pub struct Entered {
    previous: ControlScope,
}

impl Drop for Entered {
    fn drop(&mut self) {
        CURRENT.with(|current| current.set(self.previous));
    }
}

impl ControlScope {
    pub const PROCESS: Self = Self(0);

    pub fn fresh() -> Self {
        Self(NEXT_SCOPE.fetch_add(1, Ordering::Relaxed))
    }

    pub fn isolated() -> Entered {
        Self::fresh().enter()
    }

    pub fn current() -> Self {
        CURRENT.with(Cell::get)
    }

    pub fn enter(self) -> Entered {
        Entered {
            previous: CURRENT.with(|current| current.replace(self)),
        }
    }

    pub fn run<R>(self, job: impl FnOnce() -> R) -> R {
        let _entered = self.enter();
        job()
    }
}

pub(crate) struct PerScope<T> {
    books: Mutex<Option<HashMap<ControlScope, Arc<Mutex<T>>>>>,
}

impl<T: Default> PerScope<T> {
    pub const fn new() -> Self {
        Self {
            books: Mutex::new(None),
        }
    }

    pub fn with<R>(&self, run: impl FnOnce(&mut T) -> R) -> R {
        let scope = ControlScope::current();
        let book = {
            let mut books = self.books.lock();
            Arc::clone(
                books
                    .get_or_insert_with(HashMap::new)
                    .entry(scope)
                    .or_insert_with(|| Arc::new(Mutex::new(T::default()))),
            )
        };
        let mut guard = book.lock();
        run(&mut guard)
    }

    pub fn each_scoped<R>(&self, mut run: impl FnMut(ControlScope, &mut T) -> R) -> Vec<R> {
        let entries: Vec<(ControlScope, Arc<Mutex<T>>)> = {
            let mut books = self.books.lock();
            books
                .get_or_insert_with(HashMap::new)
                .iter()
                .map(|(scope, book)| (*scope, Arc::clone(book)))
                .collect()
        };
        entries
            .into_iter()
            .map(|(scope, book)| {
                let mut guard = book.lock();
                run(scope, &mut guard)
            })
            .collect()
    }

    pub fn each<R>(&self, mut run: impl FnMut(&mut T) -> R) -> Vec<R> {
        let entries: Vec<Arc<Mutex<T>>> = {
            let mut books = self.books.lock();
            books
                .get_or_insert_with(HashMap::new)
                .values()
                .cloned()
                .collect()
        };
        entries
            .into_iter()
            .map(|book| {
                let mut guard = book.lock();
                run(&mut guard)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static COUNTS: PerScope<u32> = PerScope::new();

    #[test]
    fn each_scope_keeps_its_own_book_and_threads_join_only_when_carried() {
        let _outer = ControlScope::isolated();
        COUNTS.with(|n| *n += 1);
        let outer = ControlScope::current();
        {
            let _inner = ControlScope::isolated();
            COUNTS.with(|n| *n += 10);
            assert_eq!(COUNTS.with(|n| *n), 10);
        }
        assert_eq!(ControlScope::current(), outer);
        assert_eq!(COUNTS.with(|n| *n), 1);
        let uncarried = std::thread::spawn(ControlScope::current).join().unwrap();
        assert_eq!(uncarried, ControlScope::PROCESS);
        let carried = std::thread::spawn(move || outer.run(|| COUNTS.with(|n| *n)))
            .join()
            .unwrap();
        assert_eq!(carried, 1);
    }

    #[test]
    fn holding_one_scopes_book_never_blocks_another_scope() {
        let first = ControlScope::fresh();
        let second = ControlScope::fresh();
        let (entered, waiting) = std::sync::mpsc::channel();
        let (release, done) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            first.run(|| {
                COUNTS.with(|n| {
                    *n += 1;
                    let _ = entered.send(());
                    let _ = done.recv();
                });
            });
        });
        waiting.recv().expect("first scope holds its book");
        let (got_tx, got_rx) = std::sync::mpsc::channel();
        let peer = std::thread::spawn(move || {
            let value = second.run(|| {
                COUNTS.with(|n| {
                    *n += 7;
                    *n
                })
            });
            let _ = got_tx.send(value);
        });
        let result = got_rx.recv_timeout(std::time::Duration::from_secs(2));
        let _ = release.send(());
        holder.join().expect("holder");
        peer.join().expect("peer");
        assert_eq!(
            result,
            Ok(7),
            "second scope must not wait on the first scope's book"
        );
    }

    const KNOWN_PROCESS_WIDE: &[&str] = &[
        "app_icons.rs PATHS",
        "bookmark_engine.rs READ",
        "control_events/regressions.rs NEXT",
        "control_ops/logpoints.rs NEXT_ID",
        "control_ops/logpoints.rs RETAINED_MAP_BYTES",
        "control_scope.rs NEXT_SCOPE",
        "control_signals.rs APP_ACTIVE",
        "control_signals.rs ASLEEP",
        "control_workspace.rs LAST_USAGE_READ",
        "import.rs FOLDER_SAVES",
        "library_actions.rs DOWNLOAD_FLOWS",
        "link_sources.rs SENDERS",
        "meadow.rs EVENTS",
        "plugins/official.rs VERIFIED_STAMPS",
        "telemetry_events.rs TOOLBAR_SHOWN",
        "webkit/autofill.rs BOOK",
        "webkit/logins.rs BOOK",
        "webkit/media.rs BOOK",
        "webkit/notifications.rs BOOK",
        "webkit/page_safety.rs HISTORY_HOOKS",
        "webkit/retiring.rs RETIRED",
        "webkit/site_answers.rs BOOK",
        "webkit/site_data.rs BOOK",
        "webkit/site_settings.rs BOOK",
    ];

    fn sources(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                sources(&path, out);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                out.push(path);
            }
        }
    }

    fn process_wide_collections(root: &std::path::Path) -> Vec<String> {
        let mut files = Vec::new();
        sources(root, &mut files);
        let mut found = Vec::new();
        for file in files {
            let Ok(text) = std::fs::read_to_string(&file) else {
                continue;
            };
            let relative = file
                .strip_prefix(root)
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            let control_file = relative.starts_with("control_") || relative == "ipc.rs";
            for line in text.lines() {
                let Some(rest) = ["pub(crate) static ", "pub static ", "static "]
                    .iter()
                    .find_map(|lead| line.strip_prefix(lead))
                else {
                    continue;
                };
                let Some((name, ty)) = rest.split_once(':') else {
                    continue;
                };
                let collection = [
                    "HashMap<",
                    "BTreeMap<",
                    "HashSet<",
                    "VecDeque<",
                    "Vec<",
                    "Book>",
                ]
                .iter()
                .any(|kind| ty.contains(kind));
                let immutable_lazy = ty.contains("LazyLock<")
                    && !ty.contains("Mutex<")
                    && !ty.contains("RwLock<")
                    && !ty.contains("RefCell<")
                    && !ty.contains("Cell<")
                    && !ty.contains("Atomic");
                let control_atomic = control_file && ty.contains("Atomic");
                if ((collection && !immutable_lazy) || control_atomic) && !ty.contains("PerScope<")
                {
                    found.push(format!("{relative} {}", name.trim()));
                }
            }
        }
        found.sort();
        found
    }

    #[test]
    fn process_wide_state_is_per_scope_or_belongs_to_the_coordinator() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let found = process_wide_collections(&root);
        let added: Vec<&String> = found
            .iter()
            .filter(|f| !KNOWN_PROCESS_WIDE.contains(&f.as_str()))
            .collect();
        assert!(
            added.is_empty(),
            "process-wide state is shared by every test in the binary, so parallel tests see each other's entries: {added:?}. Keep per-coordinator state in coordinator::Bridge and control state in control_scope::PerScope"
        );
        let gone: Vec<&&str> = KNOWN_PROCESS_WIDE
            .iter()
            .filter(|known| !found.iter().any(|f| f == *known))
            .collect();
        assert!(
            gone.is_empty(),
            "these are no longer process-wide, so take them off KNOWN_PROCESS_WIDE: {gone:?}"
        );
    }

    #[test]
    fn every_integration_test_that_serves_the_socket_enters_its_own_scope() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
        let mut files = Vec::new();
        sources(&root, &mut files);
        let mut unscoped: Vec<String> = files
            .iter()
            .filter(|file| {
                std::fs::read_to_string(file).is_ok_and(|text| {
                    text.contains("ControlServer::start")
                        && !text.contains("ControlScope::isolated()")
                })
            })
            .map(|file| file.display().to_string())
            .collect();
        unscoped.sort();
        assert!(
            unscoped.is_empty(),
            "a test that starts a ControlServer in the process-wide scope shares its sessions, event queues and teardown with every other such test in the binary: {unscoped:?}. Enter ControlScope::isolated() before building the coordinator and keep the guard until the server drops"
        );
    }
}
