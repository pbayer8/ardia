use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use parking_lot::Mutex;
use serde_json::{Map, Value, json};

pub const CHROME_SYSTEM_DIR: &str = "/Library/Google/Chrome/NativeMessagingHosts";
pub const HOSTS_DIR: &str = "NativeMessagingHosts";
pub const MANAGED_LIST: &str = ".ardia-managed.json";
pub const MANAGED_DIGESTS: &str = ".ardia-managed-digests.json";
pub const SYNC_STAMP: &str = ".ardia-native-messaging-stamp.json";
pub const ACTIVATION_RESYNC_DELAY: Duration = Duration::from_secs(2);
const STAMP_VERSION: u32 = 1;
const MAX_MANIFEST_BYTES: u64 = 64 * 1024;
const MAX_COUNTED: usize = 16;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KnownHost {
    pub name: String,
    pub description: String,
    pub path: String,
    pub origins: Vec<String>,
}

fn known(name: &str, description: &str, path: &str, ids: &[&str]) -> KnownHost {
    KnownHost {
        name: name.into(),
        description: description.into(),
        path: path.into(),
        origins: ids
            .iter()
            .map(|id| format!("chrome-extension://{id}/"))
            .collect(),
    }
}

pub fn known_hosts() -> Vec<KnownHost> {
    vec![
        known(
            "com.1password.1password",
            "1Password BrowserSupport",
            "/Applications/1Password.app/Contents/Library/LoginItems/1Password Browser Helper.app/Contents/MacOS/1Password-BrowserSupport",
            &[
                "hjlinigoblmkhjejkmbegnoaljkphmgo",
                "gejiddohjgogedgjnonbofjigllpkmbf",
                "khgocmkkpikpnmmkgmdnfckapcdkgfaf",
                "aeblfdkhhhdcdjpifhhbdiojplfjncoa",
                "dppgmdbiimibapkepcbdbmkaabgiofem",
            ],
        ),
        known(
            "com.8bit.bitwarden",
            "Bitwarden desktop <-> browser bridge",
            "/Applications/Bitwarden.app/Contents/MacOS/desktop_proxy",
            &[
                "nngceckbapebfimnlniiiahkandclblb",
                "hccnnhgbibccigepcmlgppchkpfdophk",
                "jbkfoedolllekgbhcbcoahefnbanhhlh",
                "ccnckbpmaceehanjmeomladnmlffdjgn",
            ],
        ),
        known(
            "org.keepassxc.keepassxc_browser",
            "KeePassXC integration with native messaging support",
            "/Applications/KeePassXC.app/Contents/MacOS/keepassxc-proxy",
            &[
                "pdffhmdngciaglkoonimfcmckehcpafo",
                "oboonakemofpalcgghocfoadofidjkkk",
            ],
        ),
        known(
            "me.proton.pass.nm",
            "Proton Pass host for native messaging with the desktop app",
            "/Applications/Proton Pass.app/Contents/Resources/assets/proton_pass_nm_host",
            &[
                "ghmbeldphafepmbegfdlkpapadhbakde",
                "hlaiofkbmjenhgeinjlmkafaipackfjh",
                "gcllgfdnfnllodcaambdaknbipemelie",
            ],
        ),
        known(
            "com.adguard.browser_extension_host.nm",
            "AdGuard Native message connector",
            "/Applications/Adguard.app/Contents/MacOS/adguard-nm",
            &[
                "fbohpolgemkbfphodcfgnpjcmedcjhpn",
                "hhaeiccdiaojoofohjiennalnphobkaf",
                "mkphddcgnalfkgjbklbepofehokofiek",
                "lcelghcpbepaoamjahfegdgocagfgpdi",
                "calilkfbhgibagenlbchfbiafnacldki",
            ],
        ),
    ]
}

pub const SYSTEM_REGISTERED: &[&str] = &["com.apple.passwordmanager"];

#[derive(Clone, Debug)]
pub struct Places {
    pub system_dir: PathBuf,
    pub known: Vec<KnownHost>,
    pub system_registered: Vec<String>,
}

impl Default for Places {
    fn default() -> Self {
        Places {
            system_dir: PathBuf::from(CHROME_SYSTEM_DIR),
            known: known_hosts(),
            system_registered: SYSTEM_REGISTERED.iter().map(|s| (*s).to_owned()).collect(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Probe {
    pub found: usize,
    pub registered: usize,
    pub kept_theirs: usize,
    pub missing: usize,
    pub unusable: usize,
}

impl Probe {
    pub fn props(&self) -> Map<String, Value> {
        let count = |n: usize| json!(n.min(MAX_COUNTED));
        Map::from_iter([
            ("native_messaging_hosts".to_owned(), count(self.found)),
            (
                "native_messaging_registered".to_owned(),
                count(self.registered),
            ),
            (
                "native_messaging_kept_theirs".to_owned(),
                count(self.kept_theirs),
            ),
            ("native_messaging_missing".to_owned(), count(self.missing)),
            ("native_messaging_unusable".to_owned(), count(self.unusable)),
        ])
    }
}

pub fn host_name_is_valid(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && !name.ends_with('.')
        && !name.contains("..")
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'.')
}

fn manifest_path(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}.json"))
}

fn is_executable(path: &str) -> bool {
    let Ok(c_path) = std::ffi::CString::new(path) else {
        return false;
    };
    Path::new(path).is_file() && unsafe { libc::access(c_path.as_ptr(), libc::X_OK) == 0 }
}

pub fn is_usable(manifest: &Value, name: &str) -> bool {
    is_usable_with(manifest, name, is_executable)
}

fn is_usable_with(
    manifest: &Value,
    name: &str,
    check_executable: impl FnOnce(&str) -> bool,
) -> bool {
    let Some(fields) = manifest.as_object() else {
        return false;
    };
    let path = fields.get("path").and_then(Value::as_str);
    fields.get("name").and_then(Value::as_str) == Some(name)
        && fields.get("type").and_then(Value::as_str) == Some("stdio")
        && fields.get("allowed_origins").is_some_and(Value::is_array)
        && path.is_some_and(|path| Path::new(path).is_absolute() && check_executable(path))
}

fn open_capped(
    path: &Path,
    follow: bool,
) -> std::io::Result<Option<(std::fs::File, std::fs::Metadata)>> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    options.custom_flags(if follow {
        libc::O_NONBLOCK
    } else {
        libc::O_NONBLOCK | libc::O_NOFOLLOW
    });
    let file = options.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > MAX_MANIFEST_BYTES {
        return Ok(None);
    }
    Ok(Some((file, meta)))
}

fn read_capped_file(file: std::fs::File) -> std::io::Result<Option<Vec<u8>>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    file.take(MAX_MANIFEST_BYTES + 1).read_to_end(&mut bytes)?;
    Ok((bytes.len() as u64 <= MAX_MANIFEST_BYTES).then_some(bytes))
}

fn read_capped_with(path: &Path, follow: bool) -> std::io::Result<Option<Vec<u8>>> {
    let Some((file, _)) = open_capped(path, follow)? else {
        return Ok(None);
    };
    read_capped_file(file)
}

fn read_own(path: &Path) -> Option<Vec<u8>> {
    read_capped_with(path, false).ok().flatten()
}

#[cfg(any(target_os = "macos", test))]
fn read_private_own(path: &Path) -> Option<Vec<u8>> {
    use std::os::unix::fs::MetadataExt;
    let (file, meta) = open_capped(path, false).ok().flatten()?;
    if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return None;
    }
    read_capped_file(file).ok().flatten()
}

fn digest(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

type Digests = BTreeMap<String, BTreeSet<String>>;

fn read_digests(dir: &Path) -> Digests {
    let Some(doc) = read_own(&dir.join(MANAGED_DIGESTS))
        .and_then(|bytes| serde_json::from_slice::<Map<String, Value>>(&bytes).ok())
    else {
        return Digests::new();
    };
    doc.into_iter()
        .filter(|(name, _)| host_name_is_valid(name))
        .filter_map(|(name, value)| {
            let accepted: BTreeSet<String> = match value {
                Value::String(one) => BTreeSet::from([one]),
                Value::Array(many) => many
                    .into_iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect(),
                _ => return None,
            };
            (!accepted.is_empty()).then_some((name, accepted))
        })
        .collect()
}

fn save_digests(dir: &Path, digests: &Digests) -> bool {
    serde_json::to_vec(digests)
        .is_ok_and(|bytes| write_atomically(&dir.join(MANAGED_DIGESTS), &bytes))
}

#[cfg(not(target_os = "linux"))]
fn private_folder(dir: &Path) -> bool {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};

    let _ = std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir);
    let Ok(folder) = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(dir)
    else {
        return false;
    };
    folder.metadata().is_ok_and(|meta| {
        meta.uid() == unsafe { libc::geteuid() }
            && (meta.mode() & 0o022 == 0
                || folder
                    .set_permissions(std::fs::Permissions::from_mode(meta.mode() & !0o022))
                    .is_ok())
    })
}

#[cfg(any(target_os = "linux", test))]
fn open_private_folder(path: &Path) -> std::io::Result<std::fs::File> {
    use std::io::{Error, ErrorKind};
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;
    use std::path::Component;

    let absolute = std::path::absolute(path)?;
    let mut components = absolute.components();
    if components.next() != Some(Component::RootDir) {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "expected an absolute path",
        ));
    }
    let uid = unsafe { libc::geteuid() };
    let mut dir = std::fs::File::open("/")?;
    for component in components {
        let meta = dir.metadata()?;
        let sticky_root = meta.uid() == 0 && meta.mode() & 0o1000 != 0;
        if (meta.uid() != uid && meta.uid() != 0) || (!sticky_root && meta.mode() & 0o022 != 0) {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "unsafe parent directory",
            ));
        }
        let name = match component {
            Component::Normal(name) => name,
            Component::ParentDir => std::ffi::OsStr::new(".."),
            _ => {
                return Err(Error::new(
                    ErrorKind::InvalidInput,
                    "unexpected path component",
                ));
            }
        };
        let name = std::ffi::CString::new(name.as_bytes())?;
        let open = || unsafe {
            libc::openat(
                dir.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        let mut fd = open();
        if fd < 0 && Error::last_os_error().kind() == ErrorKind::NotFound {
            let made = unsafe { libc::mkdirat(dir.as_raw_fd(), name.as_ptr(), 0o700) };
            if made < 0 && Error::last_os_error().kind() != ErrorKind::AlreadyExists {
                return Err(Error::last_os_error());
            }
            fd = open();
        }
        if fd < 0 {
            return Err(Error::last_os_error());
        }
        dir = unsafe { std::fs::File::from_raw_fd(fd) };
    }
    let meta = dir.metadata()?;
    if meta.uid() != uid || meta.mode() & 0o022 != 0 {
        return Err(Error::new(
            ErrorKind::PermissionDenied,
            "unsafe native messaging directory",
        ));
    }
    Ok(dir)
}

enum SystemManifestRead {
    Missing,
    NonRegularOrOversized,
    ReadError,
    Loaded { bytes: Vec<u8>, stamp: FileStamp },
}

struct SystemManifestInspection {
    usable: Option<Vec<u8>>,
    referenced_helper: Option<HelperStamp>,
    read_error: bool,
    drifted: bool,
}

fn read_system_manifest(path: &Path) -> SystemManifestRead {
    #[cfg(test)]
    if FAILING_SYSTEM_READS.with(|names| {
        path.file_name()
            .and_then(|file| file.to_str())
            .and_then(|file| file.strip_suffix(".json"))
            .is_some_and(|name| names.borrow().contains(name))
    }) {
        return SystemManifestRead::ReadError;
    }
    let (file, stamp) = match open_capped(path, true) {
        Ok(Some((file, meta))) => (file, file_stamp(&meta)),
        Ok(None) => return SystemManifestRead::NonRegularOrOversized,
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound
                && std::fs::symlink_metadata(path).is_err_and(|metadata_error| {
                    metadata_error.kind() == std::io::ErrorKind::NotFound
                }) =>
        {
            return SystemManifestRead::Missing;
        }
        Err(_) => return SystemManifestRead::ReadError,
    };
    match read_capped_file(file) {
        Ok(Some(bytes)) => SystemManifestRead::Loaded { bytes, stamp },
        Ok(None) => SystemManifestRead::NonRegularOrOversized,
        Err(_) => SystemManifestRead::ReadError,
    }
}

fn inspect_system_manifest(
    system_dir: &Path,
    name: &str,
    expected_stamp: Option<&FileStamp>,
    known_helpers: &[HelperStamp],
) -> SystemManifestInspection {
    let (bytes, stamp) = match read_system_manifest(&manifest_path(system_dir, name)) {
        SystemManifestRead::Missing => {
            return SystemManifestInspection {
                usable: None,
                referenced_helper: None,
                read_error: false,
                drifted: expected_stamp.is_some(),
            };
        }
        SystemManifestRead::NonRegularOrOversized => {
            return SystemManifestInspection {
                usable: None,
                referenced_helper: None,
                read_error: false,
                drifted: expected_stamp.is_none(),
            };
        }
        SystemManifestRead::ReadError => {
            return SystemManifestInspection {
                usable: None,
                referenced_helper: None,
                read_error: true,
                drifted: false,
            };
        }
        SystemManifestRead::Loaded { bytes, stamp } => (bytes, stamp),
    };
    let drifted = expected_stamp != Some(&stamp);
    let Ok(manifest) = serde_json::from_slice::<Value>(&bytes) else {
        return SystemManifestInspection {
            usable: None,
            referenced_helper: None,
            read_error: false,
            drifted,
        };
    };
    let referenced_path = manifest
        .as_object()
        .and_then(|fields| fields.get("path"))
        .and_then(Value::as_str)
        .filter(|path| Path::new(path).is_absolute());
    let (helper_executable, referenced_helper) = match referenced_path {
        Some(path) => {
            if let Some(known) = known_helpers.iter().find(|entry| entry.path == path) {
                (known.executable, None)
            } else {
                let observed = helper_stamp(path);
                let executable = observed.executable;
                (executable, Some(observed))
            }
        }
        None => (false, None),
    };
    let usable = is_usable_with(&manifest, name, |_| helper_executable).then_some(bytes);
    SystemManifestInspection {
        usable,
        referenced_helper,
        read_error: false,
        drifted,
    }
}

fn app_bundle_of(path: &str) -> Option<&str> {
    path.find(".app/").map(|at| &path[..at + 4])
}

pub fn built_in_manifest(host: &KnownHost) -> Value {
    json!({
        "name": host.name,
        "description": host.description,
        "path": host.path,
        "type": "stdio",
        "allowed_origins": host.origins,
    })
}

struct DiscoveredHosts {
    hosts: BTreeMap<String, Vec<u8>>,
    unusable: usize,
    unreadable: BTreeSet<String>,
    pre_source: SourceFingerprint,
    source_drifted: bool,
}

fn discover_hosts(places: &Places, watched: &BTreeSet<String>) -> DiscoveredHosts {
    let mut pre_source = capture_source_fingerprint(places, watched, &[]);
    let mut hosts = BTreeMap::new();
    let mut unusable = 0;
    let mut unreadable = BTreeSet::new();
    let mut source_drifted = false;
    let mut referenced_helpers: BTreeMap<String, HelperStamp> = BTreeMap::new();
    for (index, host) in places.known.iter().enumerate() {
        let built_in = built_in_manifest(host);
        let expected_stamp = pre_source
            .system_manifests
            .get(&host.name)
            .and_then(Option::as_ref);
        let inspection = inspect_system_manifest(
            &places.system_dir,
            &host.name,
            expected_stamp,
            &pre_source.known_helpers,
        );
        if inspection.read_error {
            unreadable.insert(host.name.clone());
        }
        if inspection.drifted {
            source_drifted = true;
        }
        if let Some(helper) = inspection.referenced_helper
            && let Some(existing) = referenced_helpers.insert(helper.path.clone(), helper.clone())
            && existing != helper
        {
            source_drifted = true;
        }
        if let Some(system) = inspection.usable {
            hosts.insert(host.name.clone(), system);
        } else if is_usable_with(&built_in, &host.name, |_| {
            pre_source.known_helpers[index].executable
        }) {
            if let Ok(bytes) = serde_json::to_vec_pretty(&built_in) {
                hosts.insert(host.name.clone(), bytes);
            }
        } else if pre_source.known_bundles[index].is_some() {
            unusable += 1;
        }
    }
    for name in &places.system_registered {
        let expected_stamp = pre_source
            .system_manifests
            .get(name)
            .and_then(Option::as_ref);
        let inspection = inspect_system_manifest(
            &places.system_dir,
            name,
            expected_stamp,
            &pre_source.known_helpers,
        );
        if inspection.read_error {
            unreadable.insert(name.clone());
        }
        if inspection.drifted {
            source_drifted = true;
        }
        if let Some(helper) = inspection.referenced_helper
            && let Some(existing) = referenced_helpers.insert(helper.path.clone(), helper.clone())
            && existing != helper
        {
            source_drifted = true;
        }
        if let Some(system) = inspection.usable {
            hosts.insert(name.clone(), system);
        }
    }
    pre_source.referenced_helpers = referenced_helpers.into_values().collect();
    DiscoveredHosts {
        hosts,
        unusable,
        unreadable,
        pre_source,
        source_drifted,
    }
}

pub fn installed_hosts(places: &Places) -> (BTreeMap<String, Vec<u8>>, usize) {
    let watched = watched_host_names(places);
    let discovered = discover_hosts(places, &watched);
    (discovered.hosts, discovered.unusable)
}

fn parse_managed_bytes(bytes: &[u8]) -> BTreeSet<String> {
    serde_json::from_slice::<Value>(bytes)
        .ok()
        .and_then(|list| {
            list.as_array().map(|names| {
                names
                    .iter()
                    .filter_map(Value::as_str)
                    .filter(|name| host_name_is_valid(name))
                    .map(str::to_owned)
                    .collect()
            })
        })
        .unwrap_or_default()
}

fn read_managed(dir: &Path) -> BTreeSet<String> {
    read_own(&dir.join(MANAGED_LIST))
        .map(|bytes| parse_managed_bytes(&bytes))
        .unwrap_or_default()
}

fn read_managed_with_stamp(dir: &Path) -> (BTreeSet<String>, Option<FileStamp>) {
    let path = dir.join(MANAGED_LIST);
    match open_capped(&path, false) {
        Ok(Some((file, meta))) => {
            let stamp = Some(file_stamp(&meta));
            let names = read_capped_file(file)
                .ok()
                .flatten()
                .map(|bytes| parse_managed_bytes(&bytes))
                .unwrap_or_default();
            (names, stamp)
        }
        _ => (BTreeSet::new(), stat_entry(&path)),
    }
}

#[cfg(test)]
type SyncHook = Box<dyn FnOnce()>;

#[cfg(test)]
thread_local! {
    static FAILING_DIGEST_SAVES: std::cell::RefCell<Vec<bool>> = const { std::cell::RefCell::new(Vec::new()) };
    static FAILING_MANIFEST_CHANGES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static FAILING_SYSTEM_READS: std::cell::RefCell<BTreeSet<String>> = const { std::cell::RefCell::new(BTreeSet::new()) };
    static AFTER_DISCOVERY_HOOK: std::cell::RefCell<Option<SyncHook>> = const { std::cell::RefCell::new(None) };
    static BEFORE_OBSERVE_TARGET_HOOK: std::cell::RefCell<Option<SyncHook>> = const { std::cell::RefCell::new(None) };
    static BEFORE_STAMP_SAVE_HOOK: std::cell::RefCell<Option<SyncHook>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn run_sync_hook(slot: &'static std::thread::LocalKey<std::cell::RefCell<Option<SyncHook>>>) {
    let hook = slot.with(|cell| cell.borrow_mut().take());
    if let Some(hook) = hook {
        hook();
    }
}

fn write_atomically(path: &Path, bytes: &[u8]) -> bool {
    write_atomically_with_mode(path, bytes, 0o644)
}

fn write_atomically_private(path: &Path, bytes: &[u8]) -> bool {
    write_atomically_with_mode(path, bytes, 0o600)
}

fn write_atomically_with_mode(path: &Path, bytes: &[u8], mode: u32) -> bool {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    #[cfg(test)]
    if FAILING_MANIFEST_CHANGES.with(std::cell::Cell::get)
        && path
            .file_name()
            .is_some_and(|n| n != MANAGED_DIGESTS && n != MANAGED_LIST)
    {
        return false;
    }
    #[cfg(test)]
    if path.file_name().is_some_and(|n| n == MANAGED_DIGESTS)
        && FAILING_DIGEST_SAVES.with(|plan| {
            let mut plan = plan.borrow_mut();
            (!plan.is_empty()) && plan.remove(0)
        })
    {
        return false;
    }
    let temp = path.with_file_name(format!(
        ".nm-{}-{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    let created = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&temp);
    let Ok(mut file) = created else {
        return false;
    };
    let permissions_ok = mode & 0o077 != 0
        || file
            .set_permissions(std::fs::Permissions::from_mode(mode))
            .is_ok();
    let written =
        permissions_ok && file.write_all(bytes).is_ok() && std::fs::rename(&temp, path).is_ok();
    if !written {
        let _ = std::fs::remove_file(&temp);
    }
    written
}

pub fn hosts_dir(user_data_dir: &Path) -> PathBuf {
    user_data_dir.join(HOSTS_DIR)
}

fn remove_own(path: &Path) -> bool {
    #[cfg(test)]
    if FAILING_MANIFEST_CHANGES.with(std::cell::Cell::get) {
        return false;
    }
    std::fs::remove_file(path).is_ok() || std::fs::symlink_metadata(path).is_err()
}

fn current_digests(path: &Path, recorded: Option<&BTreeSet<String>>) -> BTreeSet<String> {
    let mut kept = recorded.cloned().unwrap_or_default();
    if let Some(current) = read_own(path) {
        kept.insert(digest(&current));
    }
    kept
}

fn still_ours(path: &Path, recorded: Option<&BTreeSet<String>>, legacy: bool) -> bool {
    match std::fs::symlink_metadata(path) {
        Err(_) => true,
        Ok(meta) if !meta.file_type().is_file() => false,
        Ok(_) => match recorded {
            Some(recorded) => {
                read_own(path).is_some_and(|current| recorded.contains(&digest(&current)))
            }
            None => legacy,
        },
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct FileStamp {
    dev: u64,
    ino: u64,
    mode: u32,
    uid: u32,
    gid: u32,
    size: u64,
    mtime_sec: i64,
    mtime_nsec: i64,
    ctime_sec: i64,
    ctime_nsec: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct HelperStamp {
    path: String,
    stat: Option<FileStamp>,
    executable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SourceFingerprint {
    system_dir: Option<FileStamp>,
    system_manifests: BTreeMap<String, Option<FileStamp>>,
    known_helpers: Vec<HelperStamp>,
    known_bundles: Vec<Option<FileStamp>>,
    referenced_helpers: Vec<HelperStamp>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct TargetFingerprint {
    hosts_dir: FileStamp,
    managed_list: Option<FileStamp>,
    managed_digests: Option<FileStamp>,
    target_manifests: BTreeMap<String, Option<FileStamp>>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct LaunchFingerprint {
    system_dir: Option<FileStamp>,
    system_manifests: BTreeMap<String, Option<FileStamp>>,
    known_helpers: Vec<HelperStamp>,
    known_bundles: Vec<Option<FileStamp>>,
    referenced_helpers: Vec<HelperStamp>,
    hosts_dir: FileStamp,
    managed_list: Option<FileStamp>,
    managed_digests: Option<FileStamp>,
    target_manifests: BTreeMap<String, Option<FileStamp>>,
}

impl LaunchFingerprint {
    fn from_parts(source: SourceFingerprint, target: TargetFingerprint) -> Self {
        Self {
            system_dir: source.system_dir,
            system_manifests: source.system_manifests,
            known_helpers: source.known_helpers,
            known_bundles: source.known_bundles,
            referenced_helpers: source.referenced_helpers,
            hosts_dir: target.hosts_dir,
            managed_list: target.managed_list,
            managed_digests: target.managed_digests,
            target_manifests: target.target_manifests,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct SyncStamp {
    version: u32,
    places_digest: String,
    fingerprint: LaunchFingerprint,
    probe: Probe,
}

fn stamp_path(user_data_dir: &Path) -> PathBuf {
    user_data_dir.join(SYNC_STAMP)
}

fn file_stamp(meta: &std::fs::Metadata) -> FileStamp {
    use std::os::unix::fs::MetadataExt;
    FileStamp {
        dev: meta.dev(),
        ino: meta.ino(),
        mode: meta.mode(),
        uid: meta.uid(),
        gid: meta.gid(),
        size: meta.size(),
        mtime_sec: meta.mtime(),
        mtime_nsec: meta.mtime_nsec(),
        ctime_sec: meta.ctime(),
        ctime_nsec: meta.ctime_nsec(),
    }
}

fn stat_followed(path: &Path) -> Option<FileStamp> {
    std::fs::metadata(path).ok().as_ref().map(file_stamp)
}

fn stat_entry(path: &Path) -> Option<FileStamp> {
    std::fs::symlink_metadata(path)
        .ok()
        .as_ref()
        .map(file_stamp)
}

fn helper_stamp(path: &str) -> HelperStamp {
    HelperStamp {
        path: path.to_owned(),
        stat: stat_followed(Path::new(path)),
        executable: is_executable(path),
    }
}

fn private_hosts_dir_stamp(dir: &Path) -> Option<FileStamp> {
    let meta = std::fs::symlink_metadata(dir).ok()?;
    if !meta.file_type().is_dir() {
        return None;
    }
    let stamp = file_stamp(&meta);
    let uid = unsafe { libc::geteuid() };
    (stamp.uid == uid && stamp.mode & 0o022 == 0).then_some(stamp)
}

fn watched_host_names(places: &Places) -> BTreeSet<String> {
    places
        .known
        .iter()
        .map(|host| host.name.clone())
        .chain(places.system_registered.iter().cloned())
        .collect()
}

fn places_digest(places: &Places) -> String {
    use sha2::Digest;
    use std::os::unix::ffi::OsStrExt;

    let mut hasher = sha2::Sha256::new();
    let push_bytes = |hasher: &mut sha2::Sha256, bytes: &[u8]| {
        hasher.update((bytes.len() as u64).to_le_bytes());
        hasher.update(bytes);
    };
    hasher.update(STAMP_VERSION.to_le_bytes());
    push_bytes(&mut hasher, places.system_dir.as_os_str().as_bytes());
    hasher.update((places.known.len() as u64).to_le_bytes());
    for host in &places.known {
        push_bytes(&mut hasher, host.name.as_bytes());
        push_bytes(&mut hasher, host.description.as_bytes());
        push_bytes(&mut hasher, host.path.as_bytes());
        hasher.update((host.origins.len() as u64).to_le_bytes());
        for origin in &host.origins {
            push_bytes(&mut hasher, origin.as_bytes());
        }
    }
    hasher.update((places.system_registered.len() as u64).to_le_bytes());
    for name in &places.system_registered {
        push_bytes(&mut hasher, name.as_bytes());
    }
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn capture_source_fingerprint(
    places: &Places,
    watched: &BTreeSet<String>,
    referenced_helper_paths: &[String],
) -> SourceFingerprint {
    let system_dir = stat_followed(&places.system_dir);
    let system_manifests = if system_dir.is_some() {
        watched
            .iter()
            .map(|name| {
                let stat = stat_followed(&manifest_path(&places.system_dir, name));
                (name.clone(), stat)
            })
            .collect()
    } else {
        BTreeMap::new()
    };
    let known_helpers = places
        .known
        .iter()
        .map(|host| helper_stamp(&host.path))
        .collect();
    let known_bundles = places
        .known
        .iter()
        .map(|host| app_bundle_of(&host.path).and_then(|bundle| stat_followed(Path::new(bundle))))
        .collect();
    let referenced_helpers = referenced_helper_paths
        .iter()
        .map(|path| helper_stamp(path))
        .collect();
    SourceFingerprint {
        system_dir,
        system_manifests,
        known_helpers,
        known_bundles,
        referenced_helpers,
    }
}

fn capture_target_fingerprint(
    user_data_dir: &Path,
    watched: &BTreeSet<String>,
) -> Option<TargetFingerprint> {
    let dir = hosts_dir(user_data_dir);
    let hosts_dir = private_hosts_dir_stamp(&dir)?;
    let managed_list = stat_entry(&dir.join(MANAGED_LIST));
    let managed_digests = stat_entry(&dir.join(MANAGED_DIGESTS));
    let target_manifests = watched
        .iter()
        .map(|name| {
            let stat = stat_entry(&manifest_path(&dir, name));
            (name.clone(), stat)
        })
        .collect();
    Some(TargetFingerprint {
        hosts_dir,
        managed_list,
        managed_digests,
        target_manifests,
    })
}

#[cfg(any(target_os = "macos", test))]
fn capture_fingerprint(
    user_data_dir: &Path,
    places: &Places,
    referenced_helper_paths: &[String],
) -> Option<LaunchFingerprint> {
    let watched = watched_host_names(places);
    let target = capture_target_fingerprint(user_data_dir, &watched)?;
    let source = capture_source_fingerprint(places, &watched, referenced_helper_paths);
    Some(LaunchFingerprint::from_parts(source, target))
}

fn clear_sync_stamp(user_data_dir: &Path) {
    let _ = std::fs::remove_file(stamp_path(user_data_dir));
}

fn save_sync_stamp_if_consistent(
    user_data_dir: &Path,
    places: &Places,
    watched: &BTreeSet<String>,
    pre_source: &SourceFingerprint,
    observed_target: &TargetFingerprint,
    probe: Probe,
) {
    let referenced_paths: Vec<String> = pre_source
        .referenced_helpers
        .iter()
        .map(|entry| entry.path.clone())
        .collect();
    let post_source = capture_source_fingerprint(places, watched, &referenced_paths);
    if post_source != *pre_source {
        clear_sync_stamp(user_data_dir);
        return;
    }
    let Some(post_target) = capture_target_fingerprint(user_data_dir, watched) else {
        clear_sync_stamp(user_data_dir);
        return;
    };
    if post_target != *observed_target {
        clear_sync_stamp(user_data_dir);
        return;
    }
    let stamp = SyncStamp {
        version: STAMP_VERSION,
        places_digest: places_digest(places),
        fingerprint: LaunchFingerprint::from_parts(post_source, post_target),
        probe,
    };
    let saved = serde_json::to_vec(&stamp)
        .is_ok_and(|bytes| write_atomically_private(&stamp_path(user_data_dir), &bytes));
    if !saved {
        clear_sync_stamp(user_data_dir);
    }
}

#[cfg(any(target_os = "macos", test))]
fn warm_launch_probe(user_data_dir: &Path, places: &Places) -> Option<Probe> {
    let bytes = read_private_own(&stamp_path(user_data_dir))?;
    let stamp: SyncStamp = serde_json::from_slice(&bytes).ok()?;
    if stamp.version != STAMP_VERSION || stamp.places_digest != places_digest(places) {
        return None;
    }
    let max_refs = watched_host_names(places).len();
    if stamp.fingerprint.referenced_helpers.len() > max_refs {
        return None;
    }
    let referenced_paths: Vec<String> = stamp
        .fingerprint
        .referenced_helpers
        .iter()
        .map(|entry| entry.path.clone())
        .collect();
    if referenced_paths
        .iter()
        .any(|path| !Path::new(path).is_absolute())
    {
        return None;
    }
    let current = capture_fingerprint(user_data_dir, places, &referenced_paths)?;
    (current == stamp.fingerprint).then_some(stamp.probe)
}

#[cfg(any(target_os = "macos", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LaunchSyncOutcome {
    WarmStampHit,
    Synced,
}

#[cfg(any(target_os = "macos", test))]
fn sync_hosts_if_stale(user_data_dir: &Path, places: &Places) -> (Probe, LaunchSyncOutcome) {
    if let Some(probe) = warm_launch_probe(user_data_dir, places) {
        return (probe, LaunchSyncOutcome::WarmStampHit);
    }
    (sync_hosts(user_data_dir, places), LaunchSyncOutcome::Synced)
}

pub fn sync_hosts(user_data_dir: &Path, places: &Places) -> Probe {
    let watched = watched_host_names(places);
    let discovered = discover_hosts(places, &watched);
    #[cfg(test)]
    run_sync_hook(&AFTER_DISCOVERY_HOOK);
    let (probe, complete, observed_target) = sync_manifests(
        user_data_dir,
        discovered.hosts,
        discovered.unusable,
        &discovered.unreadable,
        Some(&watched),
    );
    #[cfg(test)]
    run_sync_hook(&BEFORE_STAMP_SAVE_HOOK);
    let can_stamp = complete
        && probe.missing == 0
        && discovered.unreadable.is_empty()
        && !discovered.source_drifted;
    if can_stamp && let Some(observed_target) = observed_target {
        save_sync_stamp_if_consistent(
            user_data_dir,
            places,
            &watched,
            &discovered.pre_source,
            &observed_target,
            probe,
        );
    } else {
        clear_sync_stamp(user_data_dir);
    }
    probe
}

fn sync_manifests(
    user_data_dir: &Path,
    hosts: BTreeMap<String, Vec<u8>>,
    unusable: usize,
    unreadable: &BTreeSet<String>,
    watched: Option<&BTreeSet<String>>,
) -> (Probe, bool, Option<TargetFingerprint>) {
    let target_dir = hosts_dir(user_data_dir);
    #[cfg(target_os = "linux")]
    let dir_fd = {
        match open_private_folder(&target_dir) {
            Ok(dir_fd) => dir_fd,
            Err(error) => {
                log::warn!("Couldn't open Ardia's native messaging directory: {error}");
                return (
                    Probe {
                        found: hosts.len(),
                        missing: hosts.len(),
                        unusable,
                        ..Probe::default()
                    },
                    false,
                    None,
                );
            }
        }
    };
    #[cfg(target_os = "linux")]
    let dir = {
        use std::os::fd::AsRawFd;
        PathBuf::from(format!("/proc/self/fd/{}", dir_fd.as_raw_fd()))
    };
    #[cfg(not(target_os = "linux"))]
    let dir = target_dir.clone();
    #[cfg(not(target_os = "linux"))]
    if !private_folder(&dir) {
        return (probe(&dir, &hosts, unusable), false, None);
    }
    let managed = read_managed(&dir);
    let digests = read_digests(&dir);
    let legacy = std::fs::symlink_metadata(dir.join(MANAGED_DIGESTS)).is_err();
    let mut now_managed = BTreeSet::new();
    let mut now_digests = Digests::new();
    let mut to_write: Vec<(&String, &Vec<u8>, bool)> = Vec::new();
    let mut complete = true;
    for (name, bytes) in &hosts {
        let path = manifest_path(&dir, name);
        let recorded = digests.get(name);
        let ours = (managed.contains(name) || recorded.is_some())
            && (still_ours(&path, recorded, legacy)
                || (recorded.is_none()
                    && read_own(&path).is_some_and(|current| current == *bytes)));
        if !ours && std::fs::symlink_metadata(&path).is_ok() {
            continue;
        }
        if read_own(&path).is_some_and(|current| current == *bytes) {
            now_managed.insert(name.clone());
            now_digests.insert(name.clone(), BTreeSet::from([digest(bytes)]));
        } else {
            to_write.push((name, bytes, ours));
        }
    }
    let mut ahead = digests.clone();
    for (name, bytes, ours) in &to_write {
        let accepted = ahead.entry((*name).clone()).or_default();
        if *ours && let Some(current) = read_own(&manifest_path(&dir, name)) {
            accepted.insert(digest(&current));
        }
        accepted.insert(digest(bytes));
    }
    let saved_ahead = !to_write.is_empty() && ahead != digests && save_digests(&dir, &ahead);
    let recorded_ahead = to_write.is_empty() || ahead == digests || saved_ahead;
    if !recorded_ahead {
        complete = false;
    }
    let on_disk = if saved_ahead { &ahead } else { &digests };
    for (name, bytes, ours) in to_write {
        if recorded_ahead && write_atomically(&manifest_path(&dir, name), bytes) {
            now_managed.insert(name.clone());
            now_digests.insert(name.clone(), BTreeSet::from([digest(bytes)]));
        } else {
            complete = false;
            if ours {
                now_managed.insert(name.clone());
                let kept = current_digests(&manifest_path(&dir, name), digests.get(name));
                if !kept.is_empty() {
                    now_digests.insert(name.clone(), kept);
                }
            }
        }
    }
    let listed: BTreeSet<String> = managed
        .union(&digests.keys().cloned().collect::<BTreeSet<String>>())
        .cloned()
        .collect();
    let gone: Vec<String> = listed.difference(&now_managed).cloned().collect();
    for name in gone {
        let path = manifest_path(&dir, &name);
        if !hosts.contains_key(&name)
            && still_ours(&path, digests.get(&name), legacy)
            && (unreadable.contains(&name) || !remove_own(&path))
        {
            complete = false;
            let kept = current_digests(&path, digests.get(&name));
            now_managed.insert(name.clone());
            if !kept.is_empty() {
                now_digests.insert(name, kept);
            }
        }
    }
    let digests_saved = now_digests == *on_disk || save_digests(&dir, &now_digests);
    if !digests_saved {
        complete = false;
    }
    if digests_saved && now_managed != managed {
        let names: Vec<&String> = now_managed.iter().collect();
        let managed_saved = serde_json::to_vec(&names)
            .is_ok_and(|bytes| write_atomically(&dir.join(MANAGED_LIST), &bytes));
        if !managed_saved {
            complete = false;
        }
    }
    #[cfg(test)]
    run_sync_hook(&BEFORE_OBSERVE_TARGET_HOOK);
    match watched {
        Some(watched) => {
            let (probe, target) = observe_target(&target_dir, watched, &hosts, unusable);
            (probe, complete, target)
        }
        None => (probe(&dir, &hosts, unusable), complete, None),
    }
}

fn stat_manifest_entry(path: &Path) -> (Option<FileStamp>, bool) {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return (None, false);
    };
    let stamp = file_stamp(&meta);
    let present = if meta.file_type().is_symlink() {
        path.exists()
    } else {
        true
    };
    (Some(stamp), present)
}

fn observe_target(
    dir: &Path,
    watched: &BTreeSet<String>,
    hosts: &BTreeMap<String, Vec<u8>>,
    unusable: usize,
) -> (Probe, Option<TargetFingerprint>) {
    let hosts_dir = private_hosts_dir_stamp(dir);
    let (managed, managed_list) = read_managed_with_stamp(dir);
    let managed_digests = stat_entry(&dir.join(MANAGED_DIGESTS));
    let mut target_manifests = BTreeMap::new();
    let mut observed_present = BTreeMap::new();
    for name in watched {
        let (stat, present) = stat_manifest_entry(&manifest_path(dir, name));
        target_manifests.insert(name.clone(), stat);
        observed_present.insert(name.as_str(), present);
    }
    let mut probe = Probe {
        found: hosts.len(),
        unusable,
        ..Probe::default()
    };
    let mut all_required_recorded = true;
    for name in hosts.keys() {
        let present = match observed_present.get(name.as_str()) {
            Some(&present) => present,
            None => {
                all_required_recorded = false;
                manifest_path(dir, name).exists()
            }
        };
        if present && managed.contains(name) {
            probe.registered += 1;
        } else if present {
            probe.kept_theirs += 1;
        } else {
            probe.missing += 1;
        }
    }
    let target = if let Some(hosts_dir) = hosts_dir
        && all_required_recorded
        && probe.missing == 0
        && hosts
            .keys()
            .all(|name| target_manifests.get(name).is_some_and(Option::is_some))
    {
        Some(TargetFingerprint {
            hosts_dir,
            managed_list,
            managed_digests,
            target_manifests,
        })
    } else {
        None
    };
    (probe, target)
}

fn probe(dir: &Path, hosts: &BTreeMap<String, Vec<u8>>, unusable: usize) -> Probe {
    let managed = read_managed(dir);
    let mut probe = Probe {
        found: hosts.len(),
        unusable,
        ..Probe::default()
    };
    for name in hosts.keys() {
        let present = manifest_path(dir, name).exists();
        if present && managed.contains(name) {
            probe.registered += 1;
        } else if present {
            probe.kept_theirs += 1;
        } else {
            probe.missing += 1;
        }
    }
    probe
}

static LAUNCH_PROBE: Mutex<Option<Probe>> = Mutex::new(None);

pub fn launch_props() -> Map<String, Value> {
    LAUNCH_PROBE
        .lock()
        .map(|probe| probe.props())
        .unwrap_or_default()
}

#[cfg(any(target_os = "linux", test))]
fn linux_config_root(
    mut environment: impl FnMut(&str) -> Option<std::ffi::OsString>,
) -> Option<PathBuf> {
    ["CHROME_CONFIG_HOME", "XDG_CONFIG_HOME"]
        .into_iter()
        .find_map(|name| {
            environment(name)
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
        })
        .or_else(|| environment("HOME").map(|home| PathBuf::from(home).join(".config")))
        .filter(|root| root.is_absolute())
}

#[cfg(any(target_os = "linux", test))]
fn sync_linux_hosts(user_data_dir: &Path, config_root: Option<&Path>) -> Probe {
    let mut hosts = BTreeMap::new();
    let mut unreadable = BTreeSet::new();
    let mut unusable = 0;
    let Some(config_root) = config_root else {
        return Probe::default();
    };
    let chromium = config_root.join("chromium").join(HOSTS_DIR);
    let chrome = config_root.join("google-chrome").join(HOSTS_DIR);
    match std::fs::read_dir(&chromium) {
        Ok(entries) => {
            for entry in entries {
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(error) => {
                        log::warn!("Couldn't list Chromium's native messaging hosts: {error}");
                        return Probe::default();
                    }
                };
                let filename = entry.file_name();
                let Some(name) = filename
                    .to_str()
                    .and_then(|name| name.strip_suffix(".json"))
                else {
                    continue;
                };
                if !host_name_is_valid(name) || chrome.join(&filename).exists() {
                    continue;
                }
                let path = entry.path();
                match read_capped_with(&path, true) {
                    Ok(Some(bytes))
                        if serde_json::from_slice(&bytes)
                            .is_ok_and(|manifest| is_usable(&manifest, name)) =>
                    {
                        hosts.insert(name.to_owned(), bytes);
                    }
                    Ok(_) => unusable += 1,
                    Err(error)
                        if error.kind() == std::io::ErrorKind::NotFound
                            && std::fs::symlink_metadata(&path).is_err_and(|metadata_error| {
                                metadata_error.kind() == std::io::ErrorKind::NotFound
                            }) => {}
                    Err(_) => {
                        unreadable.insert(name.to_owned());
                        unusable += 1;
                    }
                }
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let dangling_link = chromium
                .ancestors()
                .take_while(|path| *path != config_root)
                .any(|path| {
                    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_symlink())
                        && std::fs::metadata(path)
                            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
                });
            if !config_root.is_dir() || dangling_link {
                return Probe::default();
            }
        }
        Err(error) => {
            log::warn!("Couldn't read Chromium's native messaging hosts: {error}");
            return Probe::default();
        }
    }
    sync_manifests(user_data_dir, hosts, unusable, &unreadable, None).0
}

#[cfg(target_os = "linux")]
pub struct LinuxHostWatch {
    watcher: crate::folder_watch::FolderWatcher,
    active: std::sync::Arc<Mutex<bool>>,
}

#[cfg(target_os = "linux")]
impl Drop for LinuxHostWatch {
    fn drop(&mut self) {
        *self.active.lock() = false;
        self.watcher.stop();
    }
}

#[cfg(target_os = "linux")]
pub fn sync_at_launch(user_data_dir: &Path) -> Option<LinuxHostWatch> {
    let root = linux_config_root(|name| std::env::var_os(name))?;
    let paths = ["chromium", "google-chrome"]
        .into_iter()
        .map(|browser| root.join(browser).join(HOSTS_DIR))
        .collect();
    let active = std::sync::Arc::new(Mutex::new(true));
    let initial = active.lock();
    let watcher = crate::folder_watch::FolderWatcher::new(Box::new({
        let running = active.clone();
        let config_root = root.clone();
        let data_dir = user_data_dir.to_path_buf();
        move |_| {
            let running = running.lock();
            if !*running {
                return;
            }
            sync_linux_hosts(&data_dir, Some(&config_root));
            ardia_telemetry::counts::count("native_messaging_live_resyncs");
        }
    }));
    watcher.watch_paths(paths);
    *LAUNCH_PROBE.lock() = Some(sync_linux_hosts(user_data_dir, Some(&root)));
    drop(initial);
    Some(LinuxHostWatch { watcher, active })
}

#[cfg(target_os = "macos")]
static SYNCING: Mutex<()> = Mutex::new(());
#[cfg(target_os = "macos")]
static RESYNC_QUEUED: AtomicBool = AtomicBool::new(false);
#[cfg(target_os = "macos")]
static WATCHED: Mutex<Option<PathBuf>> = Mutex::new(None);

#[cfg(target_os = "macos")]
pub fn sync_at_launch(user_data_dir: &Path) {
    sync_at_launch_with(user_data_dir, &Places::default(), true);
}

#[cfg(target_os = "macos")]
fn sync_at_launch_with(user_data_dir: &Path, places: &Places, observe: bool) -> LaunchSyncOutcome {
    let (probe, outcome) = {
        let _one_at_a_time = SYNCING.lock();
        sync_hosts_if_stale(user_data_dir, places)
    };
    *LAUNCH_PROBE.lock() = Some(probe);
    let first = WATCHED
        .lock()
        .replace(user_data_dir.to_path_buf())
        .is_none();
    if observe && first {
        platform::observe_activation(resync_after_activation);
    }
    outcome
}

#[cfg(target_os = "macos")]
fn resync_after_activation() {
    if RESYNC_QUEUED.swap(true, Ordering::AcqRel) {
        return;
    }
    let carried = crate::counted::carried();
    let spawned = std::thread::Builder::new()
        .name("ardia-native-messaging".into())
        .spawn(move || {
            let _counting = carried.enter();
            std::thread::sleep(ACTIVATION_RESYNC_DELAY);
            RESYNC_QUEUED.store(false, Ordering::Release);
            let Some(dir) = WATCHED.lock().clone() else {
                return;
            };
            let _one_at_a_time = SYNCING.lock();
            sync_hosts(&dir, &Places::default());
        });
    if spawned.is_err() {
        RESYNC_QUEUED.store(false, Ordering::Release);
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::ptr::NonNull;

    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use objc2_foundation::NSString;

    pub fn observe_activation(run: fn()) {
        unsafe {
            let center: Option<Retained<AnyObject>> =
                msg_send![class!(NSNotificationCenter), defaultCenter];
            let queue: Option<Retained<AnyObject>> = msg_send![class!(NSOperationQueue), mainQueue];
            let (Some(center), Some(queue)) = (center, queue) else {
                return;
            };
            let block = RcBlock::new(move |_: NonNull<AnyObject>| run());
            let name = NSString::from_str("NSApplicationDidBecomeActiveNotification");
            let nothing: *const AnyObject = std::ptr::null();
            let observer: Option<Retained<AnyObject>> = msg_send![
                &*center,
                addObserverForName: &*name,
                object: nothing,
                queue: &*queue,
                usingBlock: &*block
            ];
            std::mem::forget(observer);
            std::mem::forget(block);
        }
    }
}

#[cfg(test)]
mod tests;
