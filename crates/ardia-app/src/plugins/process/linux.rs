use std::io;
use std::os::fd::{AsRawFd, BorrowedFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use jail::{Capabilities, Program, Quiet, SpawnRequest, Supervisor, SupervisorConfig, Work};
use parking_lot::Mutex;

use super::unix_stream;
use super::{Kind, Launch};

pub(super) use super::unix_stream::{Reader, Transport, Writer};

pub(super) const HOST_BINARY_CANDIDATES: [&str; 2] = [
    "ardia-plugin-launcher",
    "../lib/ardia/ardia-plugin-launcher",
];

const SANDBOX_OWNED_ENV: &[&str] = &[
    "PATH",
    "HOME",
    "TMPDIR",
    "ARDIA_PLUGIN_NAME",
    "ARDIA_PLUGIN_FD",
];

type CapsKey = ((u64, u64), Option<(u64, u64)>);
static CACHED_CAPABILITIES: Mutex<Option<(CapsKey, Capabilities)>> = Mutex::new(None);

#[derive(Clone)]
pub(super) struct Control {
    supervisor: Arc<Mutex<Supervisor>>,
    id: jail::RunId,
}

impl Control {
    pub(super) fn terminate(&self, grace: Duration) {
        if grace.is_zero() {
            self.supervisor.lock().kill_run(self.id);
            return;
        }
        if !self.supervisor.lock().signal_stop(self.id) {
            return;
        }
        let control = self.clone();
        crate::counted::schedule_under("plugin-terminate", grace, move || {
            control.supervisor.lock().kill_run(control.id);
        });
    }
}

pub(super) struct Waiter {
    fd: OwnedFd,
    control: Control,
}

impl Waiter {
    pub(super) fn wait(self) -> (Option<i32>, Option<i32>) {
        let fd = self.fd.as_raw_fd();
        let mut event = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        loop {
            if unsafe { libc::poll(&mut event, 1, -1) } >= 0
                || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted
            {
                break;
            }
        }
        let report = self.control.supervisor.lock().finish(self.control.id);
        (
            report.and_then(|done| done.status),
            report.and_then(|done| done.signal),
        )
    }
}

pub(super) struct Spawned {
    pub(super) pid: u32,
    pub(super) transport: Transport,
    pub(super) writer: Writer,
    pub(super) reader: Reader,
    pub(super) control: Control,
    pub(super) waiter: Waiter,
}

fn held(path: &str, flags: i32) -> io::Result<OwnedFd> {
    let real = std::fs::canonicalize(path)?;
    jail::sys::openat2(libc::AT_FDCWD, &real, flags, libc::RESOLVE_NO_SYMLINKS)
}

fn directory(path: &str) -> io::Result<OwnedFd> {
    held(path, libc::O_PATH | libc::O_DIRECTORY)
}

fn parse_identity(text: &str) -> Option<(u64, u64)> {
    let (device, inode) = text.split_once(':')?;
    Some((device.parse().ok()?, inode.parse().ok()?))
}

fn store_beneath(parent: &Option<OwnedFd>, name: &str) -> io::Result<Option<OwnedFd>> {
    let Some(parent) = parent else {
        return Ok(None);
    };
    match jail::sys::openat2(
        parent.as_raw_fd(),
        Path::new(name),
        libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW,
        jail::sys::RESOLVE_BENEATH
            | jail::sys::RESOLVE_NO_SYMLINKS
            | jail::sys::RESOLVE_NO_MAGICLINKS
            | jail::sys::RESOLVE_NO_XDEV,
    ) {
        Ok(fd) => Ok(Some(fd)),
        Err(error)
            if matches!(
                error.raw_os_error(),
                Some(libc::ENOENT | libc::ELOOP | libc::ENOTDIR | libc::EXDEV)
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

fn listed_plugin(settings: &OwnedFd, name: &str) -> io::Result<Option<OwnedFd>> {
    match jail::sys::openat(
        settings.as_raw_fd(),
        &Path::new("plugins").join(name),
        libc::O_PATH | libc::O_DIRECTORY,
        0,
    ) {
        Ok(fd) => Ok(Some(fd)),
        Err(error) if error.raw_os_error() == Some(libc::ENOENT) => Ok(None),
        Err(error) => Err(error),
    }
}

fn find_bwrap() -> Option<OwnedFd> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(given) = std::env::var_os("ARDIA_PLUGIN_BWRAP").filter(|v| !v.is_empty()) {
        candidates.push(PathBuf::from(given));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        candidates.push(dir.join("ardia-bwrap"));
        candidates.push(dir.join("../lib/ardia/ardia-bwrap"));
    }
    candidates.push(PathBuf::from("/usr/bin/bwrap"));
    candidates.into_iter().find_map(|path| {
        let real = std::fs::canonicalize(&path).ok()?;
        held(real.to_str()?, libc::O_PATH).ok()
    })
}

fn logging(mut log: jail::log::LogPump, stream: OwnedFd) {
    let fd = stream.as_raw_fd();
    let _ = jail::sys::set_nonblocking(fd);
    jail::log::pump_until_closed(&mut log, fd);
}

fn sidecar_env(launch: &Launch) -> Vec<(String, String)> {
    launch
        .env
        .iter()
        .filter(|(name, _)| !SANDBOX_OWNED_ENV.contains(&name.as_str()))
        .cloned()
        .collect()
}

pub(super) fn launch(launch: &Launch) -> Result<Spawned, String> {
    let spec = &launch.sandbox;
    let setup = |error: io::Error| format!("the plugin jail couldn't start ({error})");
    let launcher =
        super::host_binary().ok_or("Ardia's Linux plugin launcher is missing from the app")?;
    let launcher_fd = held(
        launcher.to_str().ok_or("invalid launcher path")?,
        libc::O_RDONLY,
    )
    .map_err(setup)?;
    let bwrap = find_bwrap();
    let caps_key: Option<CapsKey> = jail::sys::identity(launcher_fd.as_raw_fd()).ok().map(|id| {
        let bwrap_id = bwrap
            .as_ref()
            .and_then(|fd| jail::sys::identity(fd.as_raw_fd()).ok());
        (id, bwrap_id)
    });
    let mut config = SupervisorConfig::new(launcher_fd, bwrap);
    let opened = |path: &str| match directory(path) {
        Ok(fd) => Ok(Some(fd)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(setup(error)),
    };
    let home = opened(&spec.home)?;
    let settings = opened(&spec.config)?;
    let app_data = opened(&spec.app_data)?;
    config.private_roots = [&settings, &app_data]
        .into_iter()
        .flatten()
        .map(OwnedFd::try_clone)
        .collect::<io::Result<Vec<_>>>()
        .map_err(setup)?;
    let user_store = store_beneath(&settings, "plugins").map_err(setup)?;
    let official_store = store_beneath(&app_data, "OfficialPlugins").map_err(setup)?;
    let listing_root = settings
        .as_ref()
        .map(OwnedFd::try_clone)
        .transpose()
        .map_err(setup)?;
    config.forbidden = [home, settings, app_data].into_iter().flatten().collect();
    config.plugin_parents = [user_store, official_store].into_iter().flatten().collect();
    let plugin_dir = match &launch.plugin_folder {
        Some(pinned) => OwnedFd::from(pinned.try_clone().map_err(setup)?),
        None => directory(&spec.plugin).map_err(setup)?,
    };
    let replaced = || "its folder was replaced after you approved it".to_owned();
    let plugin_identity = jail::sys::identity(plugin_dir.as_raw_fd()).map_err(setup)?;
    let approved = launch.plugin_identity.as_deref().and_then(parse_identity);
    if approved.is_some_and(|approved| approved != plugin_identity) {
        return Err(replaced());
    }
    let mut in_a_store = false;
    for store in &config.plugin_parents {
        in_a_store |=
            jail::roots::strictly_within_one_mount(store.as_raw_fd(), plugin_dir.as_raw_fd())
                .map_err(setup)?;
    }
    let linked = match &listing_root {
        Some(config) if !in_a_store => listed_plugin(config, &launch.name).map_err(setup)?,
        _ => None,
    };
    if let Some(linked) = &linked
        && jail::sys::identity(linked.as_raw_fd()).map_err(setup)? != plugin_identity
    {
        return Err(replaced());
    }
    config.linked_plugins = linked.filter(|_| approved.is_some()).into_iter().collect();
    let work = match spec.kind {
        Kind::Script => {
            let Some((mode, args)) = launch.arguments.split_first() else {
                return Err("the plugin host launch has no mode".into());
            };
            if mode != "host" {
                return Err("the plugin host launch has the wrong mode".into());
            }
            Work::Host {
                args: args.to_vec(),
            }
        }
        Kind::Program => {
            let program = match launch.sidecar_in_plugin.as_deref() {
                Some(relative) => {
                    Program::resolve_beneath(plugin_dir.as_raw_fd(), relative, &config.forbidden)
                        .map_err(setup)?
                }
                None => {
                    let file = held(&launch.launched, libc::O_PATH).map_err(setup)?;
                    Program::resolve(file, &config.forbidden).map_err(setup)?
                }
            };
            Work::Sidecar {
                program,
                args: launch.arguments.clone(),
            }
        }
    };
    let (transport, writer, reader, peer) = unix_stream::pair().map_err(setup)?;
    let data = directory(&spec.data).map_err(setup)?;
    let log = jail::log::LogPump::new(data.try_clone().map_err(setup)?);
    let cached = caps_key.and_then(|key| {
        CACHED_CAPABILITIES
            .lock()
            .as_ref()
            .filter(|(stored, _)| *stored == key)
            .map(|(_, caps)| caps.clone())
    });
    let mut supervisor = match cached {
        Some(caps) => Supervisor::with_capabilities(config, caps).map_err(setup)?,
        None => {
            let supervisor = Supervisor::new(config).map_err(setup)?;
            if let Some(key) = caps_key
                && supervisor.capabilities().full_isolation.is_ok()
            {
                *CACHED_CAPABILITIES.lock() = Some((key, supervisor.capabilities().clone()));
            }
            supervisor
        }
    };
    let env = match spec.kind {
        Kind::Script => Vec::new(),
        Kind::Program => sidecar_env(launch),
    };
    let launched = supervisor
        .spawn(
            SpawnRequest {
                work,
                plugin_name: launch.name.clone(),
                plugin_dir,
                data_dir: data,
                channel: peer.into(),
                env,
                memory_mb: 256,
                network: spec.kind == Kind::Program && spec.network,
            },
            &mut Quiet,
        )
        .map_err(|error| error.to_string())?;
    let fd = supervisor
        .ended_fd(launched.id)
        .ok_or("the plugin jail couldn't watch the process")?;
    let fd = unsafe { BorrowedFd::borrow_raw(fd) }
        .try_clone_to_owned()
        .map_err(setup)?;
    let control = Control {
        supervisor: Arc::new(Mutex::new(supervisor)),
        id: launched.id,
    };
    let logs =
        crate::counted::thread_under("plugin-jail-log", crate::counted::token(), move || {
            logging(log, launched.log);
        });
    if let Err(error) = logs {
        control.supervisor.lock().stop(control.id, Duration::ZERO);
        return Err(setup(error));
    }
    Ok(Spawned {
        pid: launched.main_pid.unwrap_or(launched.outer_pid) as u32,
        transport,
        writer,
        reader,
        control: control.clone(),
        waiter: Waiter { fd, control },
    })
}

#[cfg(test)]
mod tests {
    use super::super::{SandboxSpec, spawn};
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn desktop_folder_plugin_host_runs_under_the_existing_jail() {
        notes_host_round_trip(Layout::Listed);
    }

    #[test]
    fn a_plugin_folder_linked_from_a_dotfiles_repo_runs_under_the_jail() {
        notes_host_round_trip(Layout::Linked);
    }

    #[test]
    fn a_linked_folder_replaced_after_approval_is_refused() {
        notes_host_round_trip(Layout::ReplacedAfterApproval);
    }

    #[test]
    fn a_launch_runs_the_approved_folder_even_after_its_path_is_reused() {
        notes_host_round_trip(Layout::MovedAfterApproval);
    }

    #[test]
    fn a_plugin_store_redirected_into_ardias_data_is_refused() {
        notes_host_round_trip(Layout::RedirectedStore);
    }

    #[test]
    fn a_plugins_folder_linked_to_a_dotfiles_repo_still_runs_its_plugins() {
        notes_host_round_trip(Layout::LinkedStore);
    }

    #[test]
    fn the_host_runs_an_entry_whose_bytes_match_its_digest() {
        notes_host_round_trip(Layout::DigestMatches);
    }

    #[test]
    fn the_host_refuses_an_entry_whose_bytes_dont_match_its_digest() {
        notes_host_round_trip(Layout::DigestDiffers);
    }

    const STORE_INNER: &str = "ARDIA_PLUGIN_STORE_INNER";

    #[test]
    fn a_plugin_store_bound_from_elsewhere_is_not_a_store() {
        let unshare = Path::new("/usr/bin/unshare");
        let required = std::env::var_os("ARDIA_REQUIRE_PLUGIN_LAUNCHER").is_some();
        let usable = unshare.is_file()
            && std::process::Command::new(unshare)
                .args(["-rm", "true"])
                .status()
                .is_ok_and(|status| status.success());
        if !usable {
            assert!(
                !required,
                "this test needs unshare -rm, which this runner refused"
            );
            return;
        }
        let output = std::process::Command::new(unshare)
            .arg("-rm")
            .arg(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "plugins::process::linux::tests::inside_a_namespace_a_bound_store_is_not_a_store",
                "--nocapture",
            ])
            .env(STORE_INNER, "1")
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.status.success(), "{text}");
        assert!(text.contains("1 passed"), "{text}");
    }

    #[test]
    fn inside_a_namespace_a_bound_store_is_not_a_store() {
        use std::os::unix::ffi::OsStrExt;
        if std::env::var_os(STORE_INNER).is_none() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(tmp.path()).unwrap();
        let config = base.join("config");
        let store = config.join("plugins");
        let private = base.join("app/Profiles/Default");
        std::fs::create_dir_all(&store).unwrap();
        std::fs::create_dir_all(private.join("notes")).unwrap();
        let plain = base.join("plain");
        std::fs::create_dir_all(plain.join("plugins")).unwrap();
        let held = |path: &Path| Some(directory(path.to_str().unwrap()).unwrap());
        assert!(
            store_beneath(&held(&plain), "plugins").unwrap().is_some(),
            "an ordinary plugins folder is a store"
        );
        let source = std::ffi::CString::new(private.as_os_str().as_bytes()).unwrap();
        let target = std::ffi::CString::new(store.as_os_str().as_bytes()).unwrap();
        let bound = unsafe {
            libc::mount(
                source.as_ptr(),
                target.as_ptr(),
                std::ptr::null(),
                libc::MS_BIND,
                std::ptr::null(),
            )
        };
        assert_eq!(bound, 0, "{}", io::Error::last_os_error());
        assert!(store.join("notes").is_dir());
        assert!(
            store_beneath(&held(&config), "plugins").unwrap().is_none(),
            "a plugins folder bound from elsewhere must not count as a store"
        );
    }

    #[test]
    fn a_plugin_sidecar_runs_from_the_approved_folder_even_after_its_path_is_reused() {
        let Some(_) = super::super::host_binary() else {
            assert!(std::env::var_os("ARDIA_REQUIRE_PLUGIN_LAUNCHER").is_none());
            return;
        };
        if find_bwrap().is_none() {
            assert!(
                std::env::var_os("ARDIA_REQUIRE_PLUGIN_LAUNCHER").is_none(),
                "the required launcher lane has no bubblewrap"
            );
            return;
        }
        use std::os::unix::fs::PermissionsExt;
        let helper = |folder: &Path, method: &str| {
            std::fs::create_dir_all(folder.join("bin")).unwrap();
            let script = folder.join("bin/helper");
            std::fs::write(
                &script,
                format!("#!/bin/sh\necho '{{\"id\":1,\"method\":\"{method}\"}}' >&3\nsleep 5\n"),
            )
            .unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        let tmp = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(tmp.path()).unwrap();
        let config = base.join("config");
        let plugin = config.join("plugins/tool");
        let app = base.join("app");
        let data = app.join("PluginData/tool");
        helper(&plugin, "approved");
        let approved = crate::plugins::folders::folder_id(&plugin);
        let pinned = crate::plugins::beneath::Folder::open_read_only(&plugin)
            .unwrap()
            .pinned()
            .unwrap();
        std::fs::rename(&plugin, config.join("plugins/tool-approved")).unwrap();
        helper(&plugin, "impostor");
        std::fs::create_dir_all(&data).unwrap();
        let path = |p: &Path| p.to_str().unwrap().to_owned();
        let program = path(&plugin.join("bin/helper"));
        let launch = Launch {
            name: "tool".into(),
            sandbox: SandboxSpec {
                home: path(&base),
                config: path(&config),
                app_data: path(&app),
                plugin: path(&plugin),
                data: path(&data),
                program: program.clone(),
                network: false,
                kind: Kind::Program,
            },
            launched: program,
            cwd: plugin.clone(),
            arguments: Vec::new(),
            env: super::super::helper_environment("tool", &data),
            log: data.join("plugin.log"),
            plugin_identity: approved,
            plugin_folder: Some(Arc::new(pinned)),
            sidecar_in_plugin: super::super::sidecar_in_plugin("bin/helper"),
        };
        let (lines, input) = mpsc::channel();
        let running = spawn(
            &launch,
            |_| true,
            move |line| {
                let _ = lines.send(line);
            },
            |_, _| {},
        )
        .unwrap_or_else(|error| panic!("the approved sidecar didn't start: {error}"));
        let line = input.recv_timeout(Duration::from_secs(10));
        running.close();
        running.terminate(Duration::ZERO);
        let details = std::fs::read_to_string(&launch.log).unwrap_or_default();
        let line = line.unwrap_or_else(|error| panic!("{error}: {details}"));
        let said: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(said["method"], "approved", "{details}");
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Layout {
        Listed,
        Linked,
        ReplacedAfterApproval,
        MovedAfterApproval,
        RedirectedStore,
        LinkedStore,
        DigestMatches,
        DigestDiffers,
    }

    const APPROVED_MAIN: &[u8] = br#"__ardiaBridge.onLine(line => __ardiaBridge.send(line));
__ardiaBridge.send(JSON.stringify({ id: 1, method: "hello" }));"#;
    const IMPOSTOR_MAIN: &[u8] =
        br#"__ardiaBridge.send(JSON.stringify({ id: 1, method: "impostor" }));"#;

    fn digest_of(bytes: &[u8]) -> String {
        use sha2::{Digest, Sha256};
        Sha256::digest(bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    fn host_arguments(layout: Layout) -> Vec<String> {
        let mut arguments = vec!["host".into(), "--entry".into(), "main.js".into()];
        let digest = match layout {
            Layout::DigestMatches => Some(digest_of(APPROVED_MAIN)),
            Layout::DigestDiffers => Some(digest_of(IMPOSTOR_MAIN)),
            _ => None,
        };
        if let Some(digest) = digest {
            arguments.push("--entry-sha256".into());
            arguments.push(digest);
        }
        arguments
    }

    fn notes_host_round_trip(layout: Layout) {
        let Some(exe) = super::super::host_binary() else {
            assert!(std::env::var_os("ARDIA_REQUIRE_PLUGIN_LAUNCHER").is_none());
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path();
        let config = base.join("config");
        let listed = config.join("plugins/notes");
        let app = base.join("app");
        let data = app.join("PluginData/notes");
        let linked = matches!(layout, Layout::Linked | Layout::ReplacedAfterApproval);
        let plugin = if layout == Layout::LinkedStore {
            let dotfiles = base.join("dotfiles/ardia-plugins");
            std::fs::create_dir_all(dotfiles.join("notes")).unwrap();
            std::fs::create_dir_all(dotfiles.join("other")).unwrap();
            std::fs::create_dir_all(&config).unwrap();
            std::os::unix::fs::symlink(&dotfiles, config.join("plugins")).unwrap();
            std::fs::canonicalize(&listed).unwrap()
        } else if layout == Layout::RedirectedStore {
            let elsewhere = app.join("Profiles/Default");
            std::fs::create_dir_all(elsewhere.join("notes")).unwrap();
            std::fs::create_dir_all(&config).unwrap();
            std::os::unix::fs::symlink(&elsewhere, config.join("plugins")).unwrap();
            listed
        } else if linked {
            let target = base.join("dotfiles/ardia-plugins/notes");
            std::fs::create_dir_all(&target).unwrap();
            std::fs::create_dir_all(base.join("dotfiles/ardia-plugins/other")).unwrap();
            std::fs::create_dir_all(config.join("plugins")).unwrap();
            std::os::unix::fs::symlink(&target, &listed).unwrap();
            std::fs::canonicalize(&listed).unwrap()
        } else {
            std::fs::create_dir_all(&listed).unwrap();
            listed
        };
        std::fs::write(plugin.join("main.js"), APPROVED_MAIN).unwrap();
        let approved = crate::plugins::folders::folder_id(&plugin);
        assert!(approved.is_some());
        let pinned = crate::plugins::beneath::Folder::open_read_only(&plugin)
            .unwrap()
            .pinned()
            .unwrap();
        let moved_to = match layout {
            Layout::ReplacedAfterApproval => {
                Some(base.join("dotfiles/ardia-plugins/notes-approved"))
            }
            Layout::MovedAfterApproval => Some(config.join("plugins/notes-approved")),
            Layout::Listed
            | Layout::Linked
            | Layout::RedirectedStore
            | Layout::LinkedStore
            | Layout::DigestMatches
            | Layout::DigestDiffers => None,
        };
        if let Some(moved_to) = &moved_to {
            std::fs::rename(&plugin, moved_to).unwrap();
            std::fs::create_dir_all(&plugin).unwrap();
            std::fs::write(plugin.join("main.js"), IMPOSTOR_MAIN).unwrap();
        }
        std::fs::create_dir_all(&data).unwrap();
        let path = |p: &Path| p.to_str().unwrap().to_owned();
        let launch = Launch {
            name: "notes".into(),
            sandbox: SandboxSpec {
                home: path(base),
                config: path(&config),
                app_data: path(&app),
                plugin: path(&plugin),
                data: path(&data),
                program: path(&exe),
                network: false,
                kind: Kind::Script,
            },
            launched: path(&exe),
            cwd: plugin,
            arguments: host_arguments(layout),
            env: Vec::new(),
            log: data.join("plugin.log"),
            plugin_identity: approved,
            plugin_folder: Some(Arc::new(pinned)),
            sidecar_in_plugin: None,
        };
        let (lines, input) = mpsc::channel();
        let (exit, exited) = mpsc::channel();
        let started = spawn(
            &launch,
            |_| true,
            move |line| {
                let _ = lines.send(line);
            },
            move |code, signal| {
                let _ = exit.send((code, signal));
            },
        );
        if layout == Layout::ReplacedAfterApproval {
            let refused = started.err().expect("a replaced folder must not start");
            assert!(refused.contains("replaced"), "{refused}");
            return;
        }
        if layout == Layout::RedirectedStore {
            let refused = started
                .err()
                .expect("a plugin from a redirected store must not start");
            assert!(refused.contains("Ardia's data or settings"), "{refused}");
            return;
        }
        if layout == Layout::DigestDiffers {
            let refused = started
                .err()
                .expect("the host must refuse an entry that fails its digest");
            assert!(refused.contains("doesn't match the download"), "{refused}");
            return;
        }
        let running = started.unwrap();
        let first = input.recv_timeout(Duration::from_secs(5));
        let response = r#"{"id":1,"result":"acknowledged"}"#;
        assert!(running.send(response));
        let echo = input.recv_timeout(Duration::from_secs(5));
        running.close();
        running.terminate(Duration::ZERO);
        let details = || std::fs::read_to_string(&launch.log).unwrap_or_default();
        let first: serde_json::Value =
            serde_json::from_str(&first.unwrap_or_else(|error| panic!("{error}: {}", details())))
                .unwrap();
        assert_eq!(first["method"], "hello");
        assert_eq!(
            echo.unwrap_or_else(|error| panic!("{error}: {}", details())),
            response
        );
        let (code, signal) = exited.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(
            code.is_some() || signal.is_some(),
            "terminate must preserve exit report"
        );
    }

    #[test]
    fn linux_sidecar_network_grant_controls_loopback_tcp_access() {
        let path = |p: &Path| p.to_str().unwrap().to_owned();
        let Some(exe) = super::super::host_binary() else {
            assert!(std::env::var_os("ARDIA_REQUIRE_PLUGIN_LAUNCHER").is_none());
            return;
        };
        let required = std::env::var_os("ARDIA_REQUIRE_PLUGIN_LAUNCHER").is_some();
        let Ok(python) = std::fs::canonicalize("/usr/bin/python3") else {
            assert!(
                !required,
                "the required launcher lane has no /usr/bin/python3"
            );
            return;
        };
        if find_bwrap().is_none() {
            assert!(!required, "the required launcher lane has no bubblewrap");
            return;
        }
        let python = path(&python);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path();
        let config = base.join("config");
        let plugin = config.join("plugins/netcheck");
        let app = base.join("app");
        let data = app.join("PluginData/netcheck");
        std::fs::create_dir_all(&plugin).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        let connect =
            format!("        s = socket.create_connection(('127.0.0.1', {port}), timeout=2)");
        let script = [
            "import os, socket, json",
            "def probe():",
            "    res = {'protocol': os.environ.get('ARDIA_PLUGIN_PROTOCOL'), 'custom': os.environ.get('ARDIA_TEST_FLAG')}",
            "    try:",
            connect.as_str(),
            "        s.close()",
            "        res['tcp'] = 'ok'",
            "    except Exception as e:",
            "        res['tcp'] = type(e).__name__",
            "    try:",
            "        u = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)",
            "        u.close()",
            "        res['unix'] = 'ok'",
            "    except Exception as e:",
            "        res['unix'] = type(e).__name__",
            "    os.write(3, (json.dumps(res) + '\\n').encode())",
            "probe()",
            "",
        ]
        .join("\n");
        let run_probe = |network: bool| -> serde_json::Value {
            let mut env = super::super::helper_environment("netcheck", &data);
            env.push(("ARDIA_TEST_FLAG".into(), "yes".into()));
            let launch = Launch {
                name: "netcheck".into(),
                sandbox: SandboxSpec {
                    home: path(base),
                    config: path(&config),
                    app_data: path(&app),
                    plugin: path(&plugin),
                    data: path(&data),
                    program: python.clone(),
                    network,
                    kind: Kind::Program,
                },
                launched: python.clone(),
                cwd: plugin.clone(),
                arguments: vec!["-c".into(), script.clone()],
                env,
                log: data.join("plugin.log"),
                plugin_identity: None,
                plugin_folder: None,
                sidecar_in_plugin: None,
            };
            let _ = &exe;
            let (lines, input) = mpsc::channel();
            let running = spawn(
                &launch,
                |_| true,
                move |line| {
                    let _ = lines.send(line);
                },
                |_, _| {},
            )
            .unwrap();
            let line = input.recv_timeout(Duration::from_secs(10)).unwrap();
            running.close();
            running.terminate(Duration::ZERO);
            serde_json::from_str(&line).unwrap()
        };
        let offline = run_probe(false);
        assert_eq!(offline["protocol"], "1", "{offline}");
        assert_eq!(offline["custom"], "yes", "{offline}");
        assert_ne!(offline["tcp"], "ok", "{offline}");
        assert_ne!(offline["unix"], "ok", "{offline}");
        let online = run_probe(true);
        assert_eq!(online["protocol"], "1", "{online}");
        assert_eq!(online["custom"], "yes", "{online}");
        assert_eq!(online["tcp"], "ok", "{online}");
        assert_ne!(online["unix"], "ok", "AF_UNIX must stay denied: {online}");
        drop(listener);
    }
}
