use std::collections::HashSet;
use std::sync::{Arc, Weak};
use std::time::Duration;

use ardia_engine::{BrowserEngine, EngineTabId, OpenTab, Rect, WindowCommand};
use ardia_state::ProfileId;
use ardia_state::live::github_session::{
    PULLS_PAGE_SCRIPT, PULLS_PAGE_URL, map_pulls_page, parse_pulls_page, session_status,
};
use ardia_state::live::{GithubSessionStatus, LiveError, LiveErrorKind, LiveFilters, LiveItem};
use parking_lot::Mutex;
use serde_json::Value;

use crate::coordinator::AppCoordinator;
use crate::hidden_windows::Purpose;

const LOAD_POLL_INTERVAL: Duration = Duration::from_millis(150);
const LOAD_MAX_TRIES: usize = 100;
const EVALUATE_TIMEOUT: Duration = Duration::from_secs(30);
const SETUP_MARGIN: Duration = Duration::from_secs(10);
const TOTAL_TIMEOUT: Duration = Duration::from_millis(
    (LOAD_POLL_INTERVAL.as_millis() as u64) * (LOAD_MAX_TRIES as u64)
        + EVALUATE_TIMEOUT.as_millis() as u64
        + SETUP_MARGIN.as_millis() as u64,
);

pub trait SessionPageRunner: Send + Sync {
    fn run_session_page(
        &self,
        profile_id: &str,
        url: &str,
        script: &str,
    ) -> Result<Value, LiveError>;
}

pub struct CoordinatorSessionRunner {
    coordinator: Weak<AppCoordinator>,
    in_flight: Mutex<HashSet<String>>,
}

impl CoordinatorSessionRunner {
    pub fn new(coordinator: Weak<AppCoordinator>) -> Arc<Self> {
        Arc::new(Self {
            coordinator,
            in_flight: Mutex::new(HashSet::new()),
        })
    }
}

struct InFlightGuard<'a> {
    set: &'a Mutex<HashSet<String>>,
    key: String,
}

impl Drop for InFlightGuard<'_> {
    fn drop(&mut self) {
        self.set.lock().remove(&self.key);
    }
}

struct TabCloser {
    engine: Arc<dyn BrowserEngine>,
    tab: EngineTabId,
}

impl Drop for TabCloser {
    fn drop(&mut self) {
        let _ = self.engine.close(self.tab);
    }
}

async fn run_on_coordinator(
    coordinator: Arc<AppCoordinator>,
    profile_id: String,
    url: String,
    script: String,
) -> Result<Value, LiveError> {
    let engine = coordinator
        .engine()
        .ok_or_else(|| LiveError::new(LiveErrorKind::Other, "Browser engine unavailable"))?;
    let profile = coordinator
        .engine_profile(&ProfileId::new(profile_id))
        .ok_or_else(|| {
            LiveError::new(
                LiveErrorKind::Other,
                "Open a window in this profile to refresh GitHub",
            )
        })?;
    let mut made_error = None;
    let _reservation = coordinator
        .reserve_hidden(
            profile,
            Purpose::Offscreen,
            || match engine.create_window(Rect {
                x: 0.0,
                y: 0.0,
                width: 400.0,
                height: 300.0,
            }) {
                Ok(window) => Some(window),
                Err(problem) => {
                    made_error = Some(problem.to_string());
                    None
                }
            },
            |window| {
                engine
                    .window_command(window, WindowCommand::SetInternal { on: true })
                    .and_then(|()| {
                        engine.window_command(window, WindowCommand::SetAutomation { on: true })
                    })
                    .is_ok()
            },
        )
        .ok_or_else(|| {
            LiveError::new(
                LiveErrorKind::Other,
                made_error.unwrap_or_else(|| "Ardia couldn't make an off-screen window".to_owned()),
            )
        })?;
    let window = _reservation.window;
    let tab = engine
        .open_tab(
            window,
            OpenTab {
                url,
                profile,
                foreground: false,
            },
        )
        .map_err(|problem| LiveError::new(LiveErrorKind::Other, problem.to_string()))?;
    coordinator.hidden_tab_added(window, tab);
    let _close_tab = TabCloser {
        engine: Arc::clone(&engine),
        tab,
    };
    let mut settled = false;
    for _ in 0..LOAD_MAX_TRIES {
        match engine.tab_info(tab) {
            Ok(info) if info.closed => {
                return Err(LiveError::new(
                    LiveErrorKind::Other,
                    "The session page closed before loading",
                ));
            }
            Ok(info) if !info.loading && !info.url.is_empty() => {
                settled = true;
                break;
            }
            Ok(_) => {
                let _ = crate::counted::sleep_under("live github session load", LOAD_POLL_INTERVAL)
                    .await;
            }
            Err(problem) => {
                return Err(LiveError::new(LiveErrorKind::Other, problem.to_string()));
            }
        }
    }
    if !settled {
        return Err(LiveError::new(
            LiveErrorKind::Network,
            "GitHub took too long to load",
        ));
    }
    coordinator
        .evaluate_engine_tab(tab, &script, Some(EVALUATE_TIMEOUT))
        .await
        .ok_or_else(|| LiveError::new(LiveErrorKind::Other, "GitHub's session page had no answer"))
}

impl SessionPageRunner for CoordinatorSessionRunner {
    fn run_session_page(
        &self,
        profile_id: &str,
        url: &str,
        script: &str,
    ) -> Result<Value, LiveError> {
        if !self.in_flight.lock().insert(profile_id.to_owned()) {
            return Err(LiveError::new(
                LiveErrorKind::Other,
                "Another session page is still loading",
            ));
        }
        let _guard = InFlightGuard {
            set: &self.in_flight,
            key: profile_id.to_owned(),
        };
        let coordinator = self
            .coordinator
            .upgrade()
            .ok_or_else(|| LiveError::new(LiveErrorKind::Other, "Browser is closing"))?;
        let (tx, rx) = std::sync::mpsc::channel();
        let profile = profile_id.to_owned();
        let target_url = url.to_owned();
        let code = script.to_owned();
        let coord = Arc::clone(&coordinator);
        coordinator.post(move |_| {
            let task = run_on_coordinator(Arc::clone(&coord), profile, target_url, code);
            coord.spawn(async move {
                let _ = tx.send(task.await);
            });
        });
        rx.recv_timeout(TOTAL_TIMEOUT).map_err(|_| {
            LiveError::new(LiveErrorKind::Network, "GitHub's session page timed out")
        })?
    }
}

pub fn fetch_github_session(
    runner: &dyn SessionPageRunner,
    profile_id: &str,
    filters: LiveFilters,
) -> (
    Result<Vec<LiveItem>, LiveError>,
    Option<GithubSessionStatus>,
) {
    let raw = match runner.run_session_page(profile_id, PULLS_PAGE_URL, PULLS_PAGE_SCRIPT) {
        Ok(raw) => raw,
        Err(error) => {
            let status = Some(GithubSessionStatus::CheckFailed {
                message: error.message.clone(),
            });
            return (Err(error), status);
        }
    };
    let status = session_status(&raw);
    let page = match parse_pulls_page(&raw) {
        Ok(page) => page,
        Err(error) => {
            if error.kind == LiveErrorKind::SignedOut {
                ardia_telemetry::counts::count("live_github_session_signed_out");
                return (Err(error), Some(GithubSessionStatus::SignedOut));
            }
            let fallback = status.or_else(|| {
                Some(GithubSessionStatus::CheckFailed {
                    message: error.message.clone(),
                })
            });
            return (Err(error), fallback);
        }
    };
    let items = map_pulls_page(&page, filters);
    ardia_telemetry::counts::count("live_github_session_fetches");
    ardia_telemetry::counts::add("live_github_session_pulls", items.len() as u64);
    (Ok(items), status)
}
