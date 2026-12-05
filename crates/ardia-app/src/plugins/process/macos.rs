use std::os::unix::io::AsRawFd;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use super::unix_stream;
use super::{CHANNEL_FD, Kind, Launch, SandboxSpec, bounded_log, is_inside};

pub(super) use super::unix_stream::{Reader, Transport, Writer};

pub(super) const HOST_BINARY_CANDIDATES: [&str; 3] = [
    "ardia-plugin-host",
    "../Helpers/ardia-plugin-host",
    "../Helpers/ArdiaPluginHost",
];

const MACH_ALLOWED: [&str; 6] = [
    "com.apple.system.opendirectoryd.libinfo",
    "com.apple.system.opendirectoryd.membership",
    "com.apple.logd",
    "com.apple.bsd.dirhelper",
    "com.apple.cfprefsd.agent",
    "com.apple.cfprefsd.daemon",
];
const MACH_ALLOWED_ONLINE: [&str; 5] = [
    "com.apple.SystemConfiguration.DNSConfiguration",
    "com.apple.SystemConfiguration.configd",
    "com.apple.trustd",
    "com.apple.trustd.agent",
    "com.apple.TrustEvaluationAgent",
];
const SYSTEM_READABLE: [&str; 6] = [
    "/System",
    "/usr/lib",
    "/usr/share",
    "/Library/Apple",
    "/Library/Preferences/Logging",
    "/private/var/db/timezone",
];
const SYSTEM_MAPPABLE: [&str; 3] = ["/System", "/usr/lib", "/Library/Apple"];
const CRYPTEXES: [&str; 4] = [
    "/System/Volumes/Preboot/Cryptexes/App/System",
    "/System/Volumes/Preboot/Cryptexes/Incoming/OS",
    "/System/Volumes/Preboot/Cryptexes/OS",
    "/System/Volumes/Preboot/Cryptexes/Rosetta",
];
const DEVICES_READABLE: [&str; 3] = ["/dev/random", "/dev/urandom", "/dev/autofs_nowait"];
const DEVICES_WRITABLE: [&str; 2] = ["/dev/null", "/dev/zero"];
const UNREADABLE_TREES: [&str; 2] = ["/Users", "/Volumes"];
const PACKAGE_PREFIXES: [&str; 2] = ["/usr/local", "/opt/homebrew"];
const PACKAGE_FOLDERS: [&str; 8] = [
    "bin",
    "sbin",
    "lib",
    "libexec",
    "opt",
    "Cellar",
    "Frameworks",
    "share",
];
const TOOL_SYSTEM_FILES: [&str; 8] = [
    "/private/etc/passwd",
    "/private/etc/group",
    "/private/etc/protocols",
    "/private/etc/services",
    "/private/etc/shells",
    "/private/etc/localtime",
    "/private/var/db/xcode_select_link",
    "/Library/Preferences/com.apple.dt.Xcode.plist",
];
const COMMAND_LINE_TOOLS: &str = "/Library/Developer/CommandLineTools";
const TOOL_SYSTEM_FOLDERS: [&str; 2] = ["/private/etc/ssl", "/private/var/select"];
const ONLINE_SYSTEM_FILES: [&str; 3] = [
    "/private/etc/hosts",
    "/private/etc/resolv.conf",
    "/private/var/run/resolv.conf",
];
const SHARED_TEMPORARY_TREES: [&str; 4] = ["/private/tmp", "/private/var", "/tmp", "/var"];

fn any(filter: &str, paths: &[String]) -> String {
    paths
        .iter()
        .map(|p| format!("({filter} \"{p}\")"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn owned(paths: &[&str]) -> Vec<String> {
    paths.iter().map(|p| (*p).to_owned()).collect()
}

fn tool_folders() -> Vec<String> {
    let mut out = owned(&["/bin", "/sbin", "/usr/bin", "/usr/sbin", "/usr/libexec"]);
    for prefix in PACKAGE_PREFIXES {
        for folder in PACKAGE_FOLDERS {
            out.push(format!("{prefix}/{folder}"));
        }
    }
    out
}

pub fn profile(network: bool, kind: Kind) -> String {
    let mut mach = owned(&MACH_ALLOWED);
    if network {
        mach.extend(owned(&MACH_ALLOWED_ONLINE));
    }
    let preferences =
        "\n(allow user-preference-read (preference-domain \"kCFPreferencesAnyApplication\"))";
    let (programs, own_programs) = match kind {
        Kind::Script => (
            String::new(),
            "(allow process-exec (literal (param \"PROGRAM\")))".to_owned(),
        ),
        Kind::Program => {
            let mut tools = tool_folders();
            tools.push(COMMAND_LINE_TOOLS.to_owned());
            let mut readable = tools.clone();
            readable.extend(owned(&TOOL_SYSTEM_FOLDERS));
            (
                format!(
                    "\n(allow process-fork)\n(allow process-exec file-map-executable {})\n(allow file-read* {} {})\n(allow file-read* file-write-data file-ioctl (literal \"/dev/dtracehelper\"))",
                    any("subpath", &tools),
                    any("subpath", &readable),
                    any("literal", &owned(&TOOL_SYSTEM_FILES)),
                ),
                "(allow process-exec (literal (param \"PROGRAM\")) (subpath (param \"PLUGIN\")) (subpath (param \"INSTALL\")))".to_owned(),
            )
        }
    };
    let online = if network {
        format!(
            "\n(allow network-outbound (remote ip))\n(allow network-bind (local ip))\n(allow network-inbound (local ip))\n(allow network-outbound (remote unix-socket (literal \"/private/var/run/mDNSResponder\")))\n(allow file-read* {})",
            any("literal", &owned(&ONLINE_SYSTEM_FILES))
        )
    } else {
        String::new()
    };
    format!(
        "(version 1)
(deny default)
(deny appleevent-send lsopen job-creation distributed-notification-post darwin-notification-post user-preference-write iokit-open sysctl-write)
(deny process-info* signal ipc-posix-shm* mach-lookup user-preference-read)
(allow file-read-metadata)
(allow file-read* (literal \"/\") {} {})
(allow file-map-executable {})
(deny file-read* file-map-executable (subpath \"/System/Volumes\"))
(allow file-read* file-map-executable {})
(allow file-read* file-write-data {})
(allow file-read-data file-write-data (subpath \"/dev/fd\"))
(allow sysctl-read)
(allow system-info (info-type \"vfs.disk-space\"))
(allow process-info* (target same-sandbox))
(allow signal (target same-sandbox))
(allow process-info-listpids)
(allow system-socket)
(allow ipc-posix-shm-read* (ipc-posix-name \"apple.shm.notification_center\") (ipc-posix-name-prefix \"apple.cfprefs.\"))
(allow mach-lookup {}){preferences}{programs}{online}
(deny file-read* file-read-metadata file-write* file-map-executable process-exec (subpath (param \"HOME\")) (subpath (param \"APP_DATA\")) (subpath (param \"CONFIG\")))
(deny file-read* file-read-metadata file-write* file-map-executable process-exec {})
(allow file-read-metadata {})
(allow file-read* file-read-metadata file-map-executable (subpath (param \"PLUGIN\")) (literal (param \"PROGRAM\")) (subpath (param \"INSTALL\")))
(allow file-read* file-read-metadata file-write* file-ioctl (subpath (param \"DATA\")))
(allow file-read-metadata (literal (param \"HOME\")))
{own_programs}",
        any("subpath", &owned(&SYSTEM_READABLE)),
        any("literal", &owned(&DEVICES_READABLE)),
        any("subpath", &owned(&SYSTEM_MAPPABLE)),
        any("subpath", &owned(&CRYPTEXES)),
        any("literal", &owned(&DEVICES_WRITABLE)),
        any("global-name", &mach),
        any("subpath", &owned(&UNREADABLE_TREES)),
        any("literal", &owned(&UNREADABLE_TREES)),
    )
}

fn overlaps(a: &str, b: &str) -> bool {
    is_inside(a, b) || is_inside(b, a)
}

fn parent(path: &str) -> String {
    Path::new(path)
        .parent()
        .map_or_else(|| "/".to_owned(), |p| p.to_string_lossy().into_owned())
}

impl SandboxSpec {
    pub fn install_folder(&self) -> String {
        if self.kind == Kind::Script {
            return self.program.clone();
        }
        let up = parent(&self.program);
        let folder = if Path::new(&up).file_name().is_some_and(|n| n == "bin") {
            parent(&up)
        } else {
            up
        };
        let protected = [&self.home, &self.app_data, &self.config];
        if folder == "/"
            || folder.split('/').filter(|p| !p.is_empty()).count() < 2
            || protected.iter().any(|p| overlaps(p, &folder))
            || (UNREADABLE_TREES.iter().any(|t| overlaps(t, &folder))
                && !is_inside(&folder, &self.plugin))
            || (SHARED_TEMPORARY_TREES.iter().any(|t| overlaps(t, &folder))
                && !is_inside(&folder, &self.plugin))
            || std::iter::once("/usr")
                .chain(PACKAGE_PREFIXES)
                .any(|p| is_inside(&folder, p))
        {
            return self.program.clone();
        }
        folder
    }

    fn path_rules(&self) -> (String, Vec<(String, String)>) {
        let roots = [&self.home, &self.app_data, &self.config];
        let mut chain: Vec<String> = Vec::new();
        for path in [&self.plugin, &self.program, &self.data] {
            for root in roots.iter().filter(|root| is_inside(path, root)) {
                let mut current = parent(path);
                while is_inside(&current, root) && current != **root {
                    chain.push(current.clone());
                    current = parent(&current);
                }
                chain.push((*root).clone());
            }
        }
        chain.sort();
        chain.dedup();
        let mut text = String::new();
        let mut params = Vec::new();
        for (step, folder) in chain.into_iter().enumerate() {
            let name = format!("PATH_UP_{step}");
            text.push_str(&format!(
                "\n(allow file-read-metadata (literal (param \"{name}\")))"
            ));
            params.push((name, folder));
        }
        (text, params)
    }

    pub fn arguments(&self) -> Result<Vec<String>, String> {
        self.checked()?;
        let (rules, path_params) = self.path_rules();
        let mut params: Vec<(String, String)> = vec![
            ("APP_DATA".into(), self.app_data.clone()),
            ("CONFIG".into(), self.config.clone()),
            ("DATA".into(), self.data.clone()),
            ("HOME".into(), self.home.clone()),
            ("INSTALL".into(), self.install_folder()),
            ("PLUGIN".into(), self.plugin.clone()),
            ("PROGRAM".into(), self.program.clone()),
        ];
        params.extend(path_params);
        params.sort();
        let mut out = vec!["-p".to_owned(), profile(self.network, self.kind) + &rules];
        for (key, value) in params {
            out.push("-D".into());
            out.push(format!("{key}={value}"));
        }
        Ok(out)
    }
}

pub(super) struct Control {
    pid: u32,
}

impl Control {
    pub(super) fn new(pid: u32) -> Self {
        Self { pid }
    }

    pub(super) fn terminate(&self, grace: Duration) {
        let pid = self.pid as i32;
        unsafe {
            libc::kill(-pid, libc::SIGTERM);
        }
        crate::counted::schedule_under("plugin-terminate", grace, move || unsafe {
            libc::kill(-pid, libc::SIGKILL);
        });
    }
}

pub(super) struct Waiter {
    child: Child,
    pid: u32,
}

impl Waiter {
    pub(super) fn wait(mut self) -> (Option<i32>, Option<i32>) {
        let status = self.child.wait().ok();
        unsafe {
            libc::kill(-(self.pid as i32), libc::SIGKILL);
        }
        (
            status.and_then(|s| s.code()),
            status.and_then(|s| s.signal()),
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

pub(super) fn launch(launch: &Launch) -> Result<Spawned, String> {
    let sandbox = launch.sandbox.arguments()?;
    let (transport, writer, reader, theirs) =
        unix_stream::pair().map_err(|e| format!("no channel ({e})"))?;
    let log = bounded_log(&launch.log).map_err(|e| format!("its log couldn't be opened ({e})"))?;
    let log_err = log
        .try_clone()
        .map_err(|e| format!("its log couldn't be opened ({e})"))?;
    let mut command = Command::new("/usr/bin/sandbox-exec");
    command
        .args(&sandbox)
        .arg(&launch.launched)
        .args(&launch.arguments)
        .current_dir(&launch.cwd)
        .env_clear()
        .envs(launch.env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .stdin(Stdio::null())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(log_err));
    let child_fd = theirs.as_raw_fd();
    unsafe {
        command.pre_exec(move || {
            if child_fd == CHANNEL_FD {
                let flags = libc::fcntl(CHANNEL_FD, libc::F_GETFD);
                if flags < 0
                    || libc::fcntl(CHANNEL_FD, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0
                {
                    return Err(std::io::Error::last_os_error());
                }
            } else if libc::dup2(child_fd, CHANNEL_FD) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::setpgid(0, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child =
        crate::spawn::spawn(&mut command).map_err(|e| format!("it couldn't start ({e})"))?;
    drop(theirs);
    let pid = child.id();
    Ok(Spawned {
        pid,
        transport,
        writer,
        reader,
        control: Control::new(pid),
        waiter: Waiter { child, pid },
    })
}
