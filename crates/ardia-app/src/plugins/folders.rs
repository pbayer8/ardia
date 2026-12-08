use std::path::{Path, PathBuf};

use serde_json::Value;

pub const OFFICIAL_FOLDER: &str = "OfficialPlugins";
pub const OFFICIAL_PREFIX: &str = "official-";
pub const BUNDLED_FOLDER_ID: &str = "bundled";
const PIN_TEXT: &str = include_str!("../../../../apps/browser/official-plugins.json");
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const PLATFORM_ARTIFACT: &str = "macos-arm64";
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
pub const PLATFORM_ARTIFACT: &str = "macos-x64";
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub const PLATFORM_ARTIFACT: &str = "linux-x64";
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
pub const PLATFORM_ARTIFACT: &str = "linux-arm64";
#[cfg(all(windows, target_arch = "x86_64"))]
pub const PLATFORM_ARTIFACT: &str = "windows-x64";
#[cfg(all(windows, target_arch = "aarch64"))]
pub const PLATFORM_ARTIFACT: &str = "windows-arm64";
const TRUSTED_HISTORY: [&str; 4] = [
    "076c2139d35b59acc826ea4db8dbce4526f6406bc8e3b2ef5de440d0d28be022",
    "5f6442242c0a7d42d9ec592c599a167faa3675dbbc18999ef2cf34fc2336339e",
    "ca438f2159460804a8e8f1eef50cfb6a3d0149ada247cc463b04586df39feadb",
    "e59c2ac4c30d950cd39fbfe1023921fc12d3ef045b3e53c4c635554db388b9d9",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PinEntry {
    pub name: String,
    pub title: String,
    pub icon: String,
    pub version: String,
    pub sha256: String,
    pub trusted: Vec<String>,
    pub preselected: bool,
    pub blurb: String,
    pub file: Option<String>,
    pub url: Option<String>,
    pub reserved_programs: Vec<String>,
    pub example: Option<String>,
    pub legacy_install: Option<super::legacy_install::LegacySpec>,
    pub v3: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComingSoonEntry {
    pub name: String,
    pub title: String,
    pub blurb: String,
    pub icon: String,
    pub experiment: String,
}

pub const SWITCHES_ENV: &str = "ARDIA_SWITCHES";

pub fn switch_value(text: &str, name: &str) -> Option<bool> {
    text.split(',').find_map(|piece| {
        let (key, value) = piece.split_once('=')?;
        if key.trim() != name {
            return None;
        }
        match value.trim() {
            "on" | "1" | "true" => Some(true),
            "off" | "0" | "false" => Some(false),
            _ => None,
        }
    })
}

pub fn experiment_on(name: &str) -> bool {
    std::env::var(SWITCHES_ENV)
        .ok()
        .and_then(|text| switch_value(&text, name))
        .unwrap_or(false)
}

fn short_text(value: Option<&Value>, max: usize) -> Option<String> {
    value
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty() && t.chars().count() <= max && !t.chars().any(char::is_control))
        .map(str::to_owned)
}

pub fn parse_coming_soon(text: &str) -> Vec<ComingSoonEntry> {
    let Ok(doc) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    doc.get("comingSoon")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let name = entry.get("name")?.as_str().filter(|n| is_name(n))?;
            Some(ComingSoonEntry {
                name: name.to_owned(),
                title: short_text(entry.get("title"), 80).unwrap_or_else(|| name.to_owned()),
                blurb: short_text(entry.get("blurb"), 300).unwrap_or_default(),
                icon: short_text(entry.get("icon"), 80).unwrap_or_else(|| "puzzlepiece".to_owned()),
                experiment: short_text(entry.get("experiment"), 80)?,
            })
        })
        .collect()
}

pub fn bundled_coming_soon() -> Vec<ComingSoonEntry> {
    parse_coming_soon(PIN_TEXT)
}

impl PinEntry {
    pub fn trusts(&self, sha: &str) -> bool {
        sha == self.sha256 || self.trusted.iter().any(|t| t == sha)
    }
}

fn is_sha(text: &str) -> bool {
    text.len() == 64
        && text
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

pub fn parse_pin(text: &str) -> Vec<PinEntry> {
    let Ok(doc) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let Some(plugins) = doc.get("plugins").and_then(Value::as_array) else {
        return Vec::new();
    };
    plugins
        .iter()
        .filter_map(|plugin| {
            let name = plugin.get("name")?.as_str().filter(|n| is_name(n))?;
            let artifact = plugin.get("artifacts")?.get(PLATFORM_ARTIFACT)?;
            let sha = artifact.get("sha256")?.as_str().filter(|s| is_sha(s))?;
            let file = artifact
                .get("file")
                .and_then(Value::as_str)
                .filter(|f| is_component(f))
                .map(str::to_owned);
            let url = plugin
                .get("release")
                .and_then(Value::as_str)
                .zip(file.as_deref())
                .map(|(release, file)| format!("{}/{file}", release.trim_end_matches('/')))
                .filter(|u| {
                    url::Url::parse(u).is_ok_and(|u| {
                        u.scheme() == "https" && u.host_str().is_some_and(|h| !h.is_empty())
                    })
                });
            let mut trusted: Vec<String> = plugin
                .get("trusted")
                .and_then(|t| t.get("artifacts"))
                .and_then(Value::as_array)
                .map(|list| {
                    list.iter()
                        .filter_map(|s| s.as_str().filter(|s| is_sha(s)).map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            if name == "cli" {
                trusted.extend(TRUSTED_HISTORY.iter().map(|s| (*s).to_owned()));
            }
            let reserved_programs: Vec<String> = plugin
                .get("reservedPrograms")
                .and_then(Value::as_array)
                .map(|list| {
                    list.iter()
                        .filter_map(Value::as_str)
                        .filter(|p| is_name(p))
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            let legacy_install = plugin
                .get("legacyInstall")
                .and_then(|spec| super::legacy_install::parse_spec(spec, &reserved_programs));
            Some(PinEntry {
                name: name.to_owned(),
                title: plugin
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or(name)
                    .to_owned(),
                icon: plugin
                    .get("icon")
                    .and_then(Value::as_str)
                    .unwrap_or("puzzlepiece")
                    .to_owned(),
                version: plugin
                    .get("version")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                sha256: sha.to_owned(),
                trusted,
                preselected: plugin.get("preselected") == Some(&Value::Bool(true)),
                blurb: plugin
                    .get("blurb")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                url,
                file,
                example: short_text(plugin.get("example"), 200),
                reserved_programs,
                legacy_install,
                v3: plugin.get("manifest").and_then(Value::as_i64) == Some(3),
            })
        })
        .collect()
}

fn is_component(text: &str) -> bool {
    !text.is_empty()
        && text != "."
        && text != ".."
        && text.len() <= 255
        && !text.contains('/')
        && !text.chars().any(|c| (c as u32) < 0x20 || c as u32 == 0x7f)
}

pub fn bundled_pin() -> Vec<PinEntry> {
    parse_pin(PIN_TEXT)
}

pub fn is_name(text: &str) -> bool {
    let mut chars = text.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && text.len() <= 40
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

pub fn home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    let named = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
    #[cfg(not(windows))]
    let named = std::env::var_os("HOME");
    named
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(account_home)
}

#[cfg(unix)]
pub fn account_home() -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    let mut buffer = vec![0u8; 16 << 10];
    let status = unsafe {
        libc::getpwuid_r(
            libc::geteuid(),
            &mut entry,
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            &mut found,
        )
    };
    if status != 0 || found.is_null() || entry.pw_dir.is_null() {
        return None;
    }
    let dir = unsafe { std::ffi::CStr::from_ptr(entry.pw_dir) };
    let path = PathBuf::from(std::ffi::OsStr::from_bytes(dir.to_bytes()));
    path.is_absolute().then_some(path)
}

#[cfg(windows)]
pub fn account_home() -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::Security::TOKEN_QUERY;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    use windows_sys::Win32::UI::Shell::GetUserProfileDirectoryW;
    let mut token = std::ptr::null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return None;
    }
    let mut length = 0u32;
    unsafe { GetUserProfileDirectoryW(token, std::ptr::null_mut(), &mut length) };
    let mut buffer = vec![0u16; length as usize];
    let read = length > 0
        && unsafe { GetUserProfileDirectoryW(token, buffer.as_mut_ptr(), &mut length) } != 0;
    unsafe { CloseHandle(token) };
    if !read {
        return None;
    }
    let end = buffer
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(buffer.len());
    let path = PathBuf::from(std::ffi::OsString::from_wide(&buffer[..end]));
    path.is_absolute().then_some(path)
}

#[cfg(not(any(unix, windows)))]
pub fn account_home() -> Option<PathBuf> {
    None
}

pub fn config_dir_for(data_dir: &Path, scratch: bool, home: Option<&Path>) -> PathBuf {
    if scratch {
        return data_dir.join("config");
    }
    home.map_or_else(
        || data_dir.join("config"),
        |home| home.join(".config/ardia"),
    )
}

#[cfg(unix)]
pub fn folder_id(path: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::metadata(path).ok()?;
    meta.is_dir()
        .then(|| format!("{}:{}", meta.dev(), meta.ino()))
}

#[cfg(unix)]
pub fn folder_identity(path: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::symlink_metadata(path).ok()?;
    meta.is_dir()
        .then(|| format!("{}:{}", meta.dev(), meta.ino()))
}

#[cfg(windows)]
pub fn folder_identity(path: &Path) -> Option<String> {
    super::beneath::Folder::open_read_only(path).ok()?.id().ok()
}

#[cfg(windows)]
pub fn folder_id(path: &Path) -> Option<String> {
    super::beneath::Folder::open_chosen(path).ok()?.id().ok()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadProblem {
    Missing,
    Unreadable,
    TooLarge,
}

pub fn read_regular_capped(path: &Path, limit: u64) -> Result<String, ReadProblem> {
    use crate::fs_modes::OpenFlags;
    use std::io::Read;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .open_flags(crate::fs_modes::NO_WAIT | crate::fs_modes::NO_FOLLOW)
        .open(path)
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => ReadProblem::Missing,
            _ => ReadProblem::Unreadable,
        })?;
    let meta = file.metadata().map_err(|_| ReadProblem::Unreadable)?;
    if !meta.is_file() {
        return Err(ReadProblem::Unreadable);
    }
    if meta.len() > limit {
        return Err(ReadProblem::TooLarge);
    }
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ReadProblem::Unreadable)?;
    if bytes.len() as u64 > limit {
        return Err(ReadProblem::TooLarge);
    }
    String::from_utf8(bytes).map_err(|_| ReadProblem::Unreadable)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn the_account_home_comes_from_the_system_when_home_is_unset() {
        let home = account_home().expect("the test account has a home folder");
        assert!(home.is_absolute());
        assert!(home.is_dir(), "{}", home.display());
    }

    #[test]
    fn the_bundled_pin_reads_and_trusts_older_cli_builds() {
        let pin = bundled_pin();
        let text: serde_json::Value = serde_json::from_str(PIN_TEXT).unwrap();
        let built_here = text["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .find(|plugin| plugin["name"] == "cli")
            .is_some_and(|plugin| plugin["artifacts"].get(PLATFORM_ARTIFACT).is_some());
        let Some(cli) = pin.iter().find(|e| e.name == "cli") else {
            assert!(
                !built_here,
                "the CLI has a {PLATFORM_ARTIFACT} build but isn't pinned"
            );
            return;
        };
        assert!(
            built_here,
            "the CLI is pinned without a {PLATFORM_ARTIFACT} build"
        );
        assert!(cli.trusts(&cli.sha256));
        assert!(cli.trusts(TRUSTED_HISTORY[2]));
        assert!(!cli.trusts(&"0".repeat(64)));
    }
}
