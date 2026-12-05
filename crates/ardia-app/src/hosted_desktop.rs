use std::cell::RefCell;
use std::ffi::OsString;
use std::sync::Arc;

use ardia_engine::BrowserEngine;
use futures::channel::mpsc::unbounded;

use crate::boot::{HostedBoot, QUIT_DRAIN, drain_profile_writers_within, hosted_coordinator};
use crate::cli::{self, CliOutcome, LaunchConfig};
use crate::coordinator::AppCoordinator;
use crate::shell::{self, ShellMode};

struct Hosted {
    instance: crate::instance::InstanceLock,
    coordinator: Arc<AppCoordinator>,
    app: Option<gpui::ApplicationHandle>,
    kept: Vec<Box<dyn std::any::Any>>,
}

thread_local! {
    static HOSTED: RefCell<Option<Hosted>> = const { RefCell::new(None) };
}

pub fn launch_config(args: impl IntoIterator<Item = OsString>) -> LaunchConfig {
    let env = |name: &str| std::env::var(name).ok();
    let engine_reads_env_data_dir = cfg!(target_os = "windows");
    launch_config_with(args, &env, engine_reads_env_data_dir)
}

fn launch_config_with(
    args: impl IntoIterator<Item = OsString>,
    env: &dyn Fn(&str) -> Option<String>,
    engine_reads_env_data_dir: bool,
) -> LaunchConfig {
    let args: Vec<OsString> = args.into_iter().collect();
    let args = if engine_reads_env_data_dir {
        let kept = without_data_dir_flag(args.clone());
        if kept.len() != args.len() {
            log::warn!(
                "--data-dir is ignored: this engine opens the folder ARDIA_DATA_DIR names, or the installed one"
            );
        }
        kept
    } else {
        args
    };
    let program = args
        .first()
        .cloned()
        .unwrap_or_else(|| OsString::from("ardia"));
    match cli::parse(args, env) {
        CliOutcome::Run(config) => *config,
        CliOutcome::Exit { message, .. } => {
            log::warn!(
                "the engine's command line isn't one the app reads, so only the environment counts: {}",
                message.lines().next().unwrap_or_default()
            );
            match cli::parse([program], env) {
                CliOutcome::Run(config) => *config,
                CliOutcome::Exit { message, .. } => {
                    unreachable!("a bare program name always parses: {message}")
                }
            }
        }
    }
}

fn without_data_dir_flag(args: Vec<OsString>) -> Vec<OsString> {
    let mut kept = Vec::with_capacity(args.len());
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--data-dir") => {
                args.next();
            }
            Some(text) if text.starts_with("--data-dir=") => {}
            Some(text) if text == "--single-argument" || text.starts_with("--single-argument=") => {
                kept.push(arg);
                kept.extend(args.by_ref());
            }
            _ => kept.push(arg),
        }
    }
    kept
}

pub fn is_running() -> bool {
    HOSTED.with(|slot| slot.try_borrow().map(|slot| slot.is_some()).unwrap_or(true))
}

pub fn start(
    engine: Arc<dyn BrowserEngine>,
    app: gpui::Application,
    config: LaunchConfig,
) -> anyhow::Result<()> {
    anyhow::ensure!(!is_running(), "the app already runs on this thread");
    let (instance, store_dir) = prepare_profile(&config)?;
    let mut config = config;
    config.store_dir = store_dir;
    #[cfg(target_os = "linux")]
    let native_messaging = crate::native_messaging::sync_at_launch(&config.chromium_data_dir());
    crate::telemetry_events::mark_main();
    if !engine.is_started() {
        engine.run_with_args(&config.launch_options().to_args())?;
    }
    crate::telemetry_events::mark_engine_started();
    let HostedBoot {
        coordinator,
        once_owned,
    } = {
        anyhow::ensure!(
            instance.holds(&config.data_dir),
            "Ardia didn't start because {} no longer names the folder it locked",
            config.data_dir.display()
        );
        let booted = hosted_coordinator(&config, engine, false, Vec::new())?;
        anyhow::ensure!(
            instance.holds(&config.data_dir),
            "Ardia didn't start because {} changed while its store opened",
            config.data_dir.display()
        );
        booted
    };
    let (sender, wakes) = unbounded();
    coordinator.set_waker(move || {
        let _ = sender.unbounded_send(());
    });
    let kept = once_owned();
    #[cfg(target_os = "linux")]
    let kept = {
        let mut kept = kept;
        kept.extend(native_messaging.map(|watch| Box::new(watch) as Box<dyn std::any::Any>));
        kept
    };
    let installing = coordinator.clone();
    let app = app
        .with_quit_mode(gpui::QuitMode::Explicit)
        .run_embedded(move |cx| shell::install(cx, installing, wakes, ShellMode::Hosted));
    HOSTED.with_borrow_mut(|slot| {
        *slot = Some(Hosted {
            instance,
            coordinator,
            app: Some(app),
            kept,
        })
    });
    Ok(())
}

pub fn prepare_profile(
    config: &LaunchConfig,
) -> anyhow::Result<(crate::instance::InstanceLock, Option<std::path::PathBuf>)> {
    let folder = crate::webui_import::DataFolder::open(config).map_err(anyhow::Error::msg)?;
    let instance = match folder.claim()? {
        crate::instance::Claim::Ours(lock) => lock,
        crate::instance::Claim::Taken { pid } => anyhow::bail!(
            "another Ardia{} has {} open",
            pid.map(|pid| format!(" (process {pid})"))
                .unwrap_or_default(),
            config.data_dir.display()
        ),
    };
    anyhow::ensure!(
        folder.is(&config.data_dir),
        "Ardia didn't start because {} changed while it was being claimed",
        config.data_dir.display()
    );
    let env = |name: &str| std::env::var(name).ok();
    let adopts = crate::adopt::adopts(
        config.scratch,
        cli::test_hooks_allowed(config.scratch),
        &env,
    );
    if let Some(pid) = crate::adopt::other_app_holding(&config.data_dir) {
        anyhow::bail!(
            "another Ardia app (process {pid}) is using {}",
            config.data_dir.display()
        );
    }
    adopt_before_import(
        &config.data_dir,
        adopts,
        || crate::webui_import::recover_for_start(config, &folder).map_err(anyhow::Error::msg),
        |adoption| {
            crate::boot::take_adoption(adoption, config).map_err(|refusal| {
                crate::adopt::refuse_without_backup(&refusal);
                anyhow::anyhow!(
                    "Ardia didn't start because it couldn't back up its earlier data: {refusal}"
                )
            })
        },
        || crate::webui_import::import_for_start(config, &folder).map_err(anyhow::Error::msg),
    )?;
    let store_dir = folder.pinned_path();
    Ok((instance.pinning(folder), store_dir))
}

fn adopt_before_import(
    data_dir: &std::path::Path,
    adopts: bool,
    recover: impl FnOnce() -> anyhow::Result<()>,
    take: impl FnOnce(crate::adopt::Adoption) -> anyhow::Result<()>,
    import: impl FnOnce() -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    recover()?;
    if let crate::adopt::Prepared::Needed(adoption) = crate::adopt::decide(data_dir, adopts) {
        take(adoption)?;
    }
    import()
}

pub fn request_quit() {
    let engine = HOSTED.with(|slot| {
        slot.try_borrow()
            .ok()
            .and_then(|slot| slot.as_ref().and_then(|hosted| hosted.coordinator.engine()))
    });
    match engine {
        Some(engine) => {
            if let Err(problem) = engine.quit() {
                log::warn!("the engine didn't take the quit: {problem}");
            }
        }
        None => log::debug!("a quit came before the app started or after it stopped"),
    }
}

pub fn stop() -> bool {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    let Some(hosted) = HOSTED.with_borrow_mut(Option::take) else {
        return true;
    };
    let Hosted {
        instance,
        coordinator,
        app,
        kept,
    } = hosted;
    let drained = catch_unwind(AssertUnwindSafe(|| {
        drain_profile_writers_within(&coordinator, QUIT_DRAIN)
    }))
    .unwrap_or(false);
    let instance = if drained {
        Some(instance)
    } else {
        log::warn!(
            "the profile writers weren't drained before the engine stopped; the data folder stays locked until the process ends"
        );
        std::mem::forget(instance);
        None
    };
    let step = |what: &str, run: &mut dyn FnMut()| {
        if catch_unwind(AssertUnwindSafe(run)).is_err() {
            log::error!("the app panicked while it {what}");
        }
    };
    step("detached its windows", &mut || {
        coordinator.detach_app_windows()
    });
    step("shut the coordinator down", &mut || {
        coordinator.begin_shutdown();
    });
    let mut app = app;
    step("closed its windows", &mut || {
        if let Some(app) = app.take() {
            app.update(|cx| {
                for window in cx.windows() {
                    let _ = window.update(cx, |_, window, _| window.remove_window());
                }
            });
        }
    });
    let mut kept = kept;
    step("stopped its services", &mut || {
        kept.clear();
        crate::profiling::stop();
    });
    drop(instance);
    log::info!("the engine is stopping: the app has let go of its windows and writers");
    drained
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_with_data_dir(name: &str) -> Option<String> {
        match name {
            "HOME" => Some("/Users/x".to_owned()),
            "ARDIA_DATA_DIR" => Some("/tmp/engine-folder".to_owned()),
            _ => None,
        }
    }

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    #[test]
    fn where_the_engine_reads_only_the_env_the_flag_never_picks_the_folder() {
        let both = args(&["ardia", "--data-dir", "/tmp/flag-folder", "--background"]);
        let hosted = launch_config_with(both.clone(), &env_with_data_dir, true);
        assert_eq!(
            hosted.data_dir,
            std::path::PathBuf::from("/tmp/engine-folder")
        );
        assert!(hosted.data_dir_from_env);
        assert!(hosted.background);
        assert_eq!(
            hosted.chromium_data_dir_for(true),
            std::path::PathBuf::from("/tmp/engine-folder").join("Chromium")
        );
        let inline = launch_config_with(
            args(&["ardia", "--data-dir=/tmp/flag-folder"]),
            &env_with_data_dir,
            true,
        );
        assert_eq!(
            inline.data_dir,
            std::path::PathBuf::from("/tmp/engine-folder")
        );
        let env_without_data_dir = |name: &str| (name == "HOME").then(|| "/Users/x".to_owned());
        let flag_only = launch_config_with(
            args(&["ardia", "--data-dir", "/tmp/flag-folder"]),
            &env_without_data_dir,
            true,
        );
        let installed = launch_config_with(args(&["ardia"]), &env_without_data_dir, true);
        assert_eq!(flag_only.data_dir, installed.data_dir);
        assert!(!flag_only.scratch);
        assert!(!flag_only.data_dir_from_env);
        let elsewhere = launch_config_with(both, &env_with_data_dir, false);
        assert_eq!(
            elsewhere.data_dir,
            std::path::PathBuf::from("/tmp/flag-folder")
        );
    }

    fn imported_marker(data_dir: &std::path::Path) -> std::io::Result<()> {
        std::fs::write(
            data_dir.join(crate::webui_import::MARKER_FILE),
            r#"{"version":1,"importedAt":5,"files":["session.json"]}"#,
        )
    }

    #[test]
    fn a_folder_only_the_import_filled_is_never_backed_up_on_this_or_a_later_start() {
        let fresh = tempfile::tempdir().unwrap();
        let backed_up = std::cell::Cell::new(false);
        adopt_before_import(
            fresh.path(),
            true,
            || Ok(()),
            |_| {
                backed_up.set(true);
                Ok(())
            },
            || {
                std::fs::write(fresh.path().join("session.json"), "{}")?;
                imported_marker(fresh.path()).map_err(Into::into)
            },
        )
        .unwrap();
        assert!(!backed_up.get());
        assert_eq!(
            crate::adopt::decide(fresh.path(), true),
            crate::adopt::Prepared::AlreadyAdopted
        );
    }

    #[test]
    fn only_a_valid_import_marker_stands_in_for_a_backup() {
        let earlier = tempfile::tempdir().unwrap();
        std::fs::write(earlier.path().join("session.json"), "{}").unwrap();
        let marker = earlier.path().join(crate::webui_import::MARKER_FILE);
        for unreadable in ["not json", r#"{"version":1}"#] {
            std::fs::write(&marker, unreadable).unwrap();
            assert!(
                matches!(
                    crate::adopt::decide(earlier.path(), true),
                    crate::adopt::Prepared::Needed(_)
                ),
                "{unreadable}"
            );
        }
        std::fs::remove_file(&marker).unwrap();
        std::fs::create_dir(&marker).unwrap();
        assert!(matches!(
            crate::adopt::decide(earlier.path(), true),
            crate::adopt::Prepared::Needed(_)
        ));
    }

    #[test]
    fn an_interrupted_import_is_put_back_before_the_backup_is_decided() {
        let earlier = tempfile::tempdir().unwrap();
        let session = earlier.path().join("session.json");
        let order = RefCell::new(Vec::new());
        adopt_before_import(
            earlier.path(),
            true,
            || {
                std::fs::write(&session, "earlier")?;
                order.borrow_mut().push("recover");
                Ok(())
            },
            |_| {
                assert_eq!(std::fs::read_to_string(&session)?, "earlier");
                order.borrow_mut().push("backup");
                Ok(())
            },
            || {
                std::fs::write(&session, "imported")?;
                order.borrow_mut().push("import");
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(order.into_inner(), ["recover", "backup", "import"]);
    }

    #[test]
    fn a_failed_recovery_stops_the_start_before_the_backup_and_the_import() {
        let earlier = tempfile::tempdir().unwrap();
        std::fs::write(earlier.path().join("session.json"), "earlier").unwrap();
        let went_on = std::cell::Cell::new(false);
        let stopped = adopt_before_import(
            earlier.path(),
            true,
            || Err(anyhow::anyhow!("the journal can't be replayed")),
            |_| {
                went_on.set(true);
                Ok(())
            },
            || {
                went_on.set(true);
                Ok(())
            },
        );
        assert!(stopped.is_err());
        assert!(!went_on.get());
    }

    #[test]
    fn a_refused_backup_stops_the_start_before_the_import() {
        let earlier = tempfile::tempdir().unwrap();
        std::fs::write(earlier.path().join("session.json"), "earlier").unwrap();
        let imported = std::cell::Cell::new(false);
        let refused = adopt_before_import(
            earlier.path(),
            true,
            || Ok(()),
            |_| Err(anyhow::anyhow!("no room for a backup")),
            || {
                imported.set(true);
                Ok(())
            },
        );
        assert!(refused.is_err());
        assert!(!imported.get());
    }

    #[test]
    fn a_single_argument_keeps_text_that_looks_like_the_flag() {
        assert_eq!(
            without_data_dir_flag(args(&[
                "ardia",
                "--data-dir",
                "/tmp/a",
                "--single-argument",
                "--data-dir=x"
            ])),
            args(&["ardia", "--single-argument", "--data-dir=x"])
        );
        assert_eq!(
            without_data_dir_flag(args(&[
                "ardia",
                "--data-dir=/tmp/a",
                "--single-argument=C:\\Docs\\report",
                "--data-dir=2026.html"
            ])),
            args(&[
                "ardia",
                "--single-argument=C:\\Docs\\report",
                "--data-dir=2026.html"
            ])
        );
    }
}
