use std::path::{Path, PathBuf};

use ardia_import_core::BookmarkNode;
use ardia_state::ProfileId;
use ardia_state::import::{BookmarkSource, import_bookmarks_file, import_chromium_profile};
use serde_json::{Value, json};

use ardia_ui::host_data::{
    HostTopics, ImportBrowser, ImportBrowserProfile, ImportPlan, ImportProgress, ImportSidebar,
    ImportStage, StageState,
};

use ardia_state::DataDir;
use ardia_state::bookmarks::BookmarkTree;
use ardia_state::persistence::documents;

use crate::bookmark_merge::{ImportedFolder, ImportedFolders, import_into_tree};
use crate::coordinator::AppCoordinator;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImportSource {
    ChromiumProfile { label: String, path: PathBuf },
    BookmarksFile { path: PathBuf },
}

impl ImportSource {
    pub fn label(&self) -> String {
        match self {
            Self::ChromiumProfile { label, .. } => label.clone(),
            Self::BookmarksFile { path } => path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "a bookmarks file".into()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Chromium,
    Firefox,
    Safari,
    Arc,
}

#[derive(Clone, Copy, Debug)]
pub struct BrowserDefinition {
    pub id: &'static str,
    pub name: &'static str,
    pub family: Family,
    pub bundle_ids: &'static [&'static str],
    pub data_path: Option<&'static str>,
    pub linux_path: Option<&'static str>,
    pub keychain: Option<(&'static str, &'static str)>,
    pub root_is_profile: bool,
    pub sidebar: ImportSidebar,
}

impl BrowserDefinition {
    pub fn is_chromium_based(&self) -> bool {
        matches!(self.family, Family::Chromium | Family::Arc)
    }

    pub fn keychain_items(&self) -> Vec<(String, String)> {
        let Some((service, account)) = self.keychain else {
            return Vec::new();
        };
        let mut items = vec![(service.to_owned(), account.to_owned())];
        if self.is_chromium_based()
            && service == format!("{account} Safe Storage")
            && self.name != account
        {
            items.push((format!("{} Safe Storage", self.name), self.name.to_owned()));
        }
        items
    }

    fn data_dir(&self, home: &Path) -> Option<PathBuf> {
        self.data_dir_at(home, configured_local_app_data().as_deref())
    }

    fn data_dir_at(&self, home: &Path, local: Option<&Path>) -> Option<PathBuf> {
        if cfg!(target_os = "macos") {
            Some(
                home.join("Library/Application Support")
                    .join(self.data_path?),
            )
        } else if cfg!(windows) {
            Some(
                local
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| home.join("AppData/Local"))
                    .join(windows_data_path(self.id)?),
            )
        } else {
            Some(home.join(self.linux_path?))
        }
    }
}

const fn chromium(
    id: &'static str,
    name: &'static str,
    bundle_ids: &'static [&'static str],
    data_path: &'static str,
    keychain: (&'static str, &'static str),
) -> BrowserDefinition {
    BrowserDefinition {
        id,
        name,
        family: Family::Chromium,
        bundle_ids,
        data_path: Some(data_path),
        linux_path: None,
        keychain: Some(keychain),
        root_is_profile: false,
        sidebar: ImportSidebar::None,
    }
}

const fn linux(mut definition: BrowserDefinition, path: &'static str) -> BrowserDefinition {
    definition.linux_path = Some(path);
    definition
}

const fn root_profile(mut definition: BrowserDefinition) -> BrowserDefinition {
    definition.root_is_profile = true;
    definition
}

pub const BROWSERS: [BrowserDefinition; 27] = [
    linux(
        chromium(
            "chrome",
            "Google Chrome",
            &["com.google.Chrome"],
            "Google/Chrome",
            ("Chrome Safe Storage", "Chrome"),
        ),
        ".config/google-chrome",
    ),
    BrowserDefinition {
        id: "arc",
        name: "Arc",
        family: Family::Arc,
        bundle_ids: &["company.thebrowser.Browser"],
        data_path: Some("Arc/User Data"),
        linux_path: Some(".config/arc"),
        keychain: Some(("Arc Safe Storage", "Arc")),
        root_is_profile: false,
        sidebar: ImportSidebar::Arc,
    },
    linux(
        chromium(
            "dia",
            "Dia",
            &["company.thebrowser.dia"],
            "Dia/User Data",
            ("Dia Safe Storage", "Dia"),
        ),
        ".config/dia",
    ),
    BrowserDefinition {
        id: "safari",
        name: "Safari",
        family: Family::Safari,
        bundle_ids: &["com.apple.Safari"],
        data_path: None,
        linux_path: None,
        keychain: None,
        root_is_profile: false,
        sidebar: ImportSidebar::None,
    },
    BrowserDefinition {
        id: "firefox",
        name: "Firefox",
        family: Family::Firefox,
        bundle_ids: &["org.mozilla.firefox"],
        data_path: Some("Firefox"),
        linux_path: Some(".mozilla/firefox"),
        keychain: None,
        root_is_profile: false,
        sidebar: ImportSidebar::None,
    },
    BrowserDefinition {
        id: "zen",
        name: "Zen",
        family: Family::Firefox,
        bundle_ids: &["app.zen-browser.zen"],
        data_path: Some("zen"),
        linux_path: Some(".zen"),
        keychain: None,
        root_is_profile: false,
        sidebar: ImportSidebar::Zen,
    },
    linux(
        chromium(
            "edge",
            "Microsoft Edge",
            &["com.microsoft.edgemac"],
            "Microsoft Edge",
            ("Microsoft Edge Safe Storage", "Microsoft Edge"),
        ),
        ".config/microsoft-edge",
    ),
    chromium(
        "edgeBeta",
        "Microsoft Edge Beta",
        &["com.microsoft.edgemac.Beta"],
        "Microsoft Edge Beta",
        ("Microsoft Edge Safe Storage", "Microsoft Edge"),
    ),
    chromium(
        "edgeDev",
        "Microsoft Edge Dev",
        &["com.microsoft.edgemac.Dev"],
        "Microsoft Edge Dev",
        ("Microsoft Edge Safe Storage", "Microsoft Edge"),
    ),
    chromium(
        "edgeCanary",
        "Microsoft Edge Canary",
        &["com.microsoft.edgemac.Canary"],
        "Microsoft Edge Canary",
        ("Microsoft Edge Safe Storage", "Microsoft Edge"),
    ),
    linux(
        chromium(
            "brave",
            "Brave",
            &["com.brave.Browser"],
            "BraveSoftware/Brave-Browser",
            ("Brave Safe Storage", "Brave"),
        ),
        ".config/BraveSoftware/Brave-Browser",
    ),
    chromium(
        "braveBeta",
        "Brave Beta",
        &["com.brave.Browser.beta"],
        "BraveSoftware/Brave-Browser-Beta",
        ("Brave Safe Storage", "Brave"),
    ),
    chromium(
        "braveNightly",
        "Brave Nightly",
        &["com.brave.Browser.nightly"],
        "BraveSoftware/Brave-Browser-Nightly",
        ("Brave Safe Storage", "Brave"),
    ),
    chromium(
        "braveDev",
        "Brave Dev",
        &["com.brave.Browser.dev"],
        "BraveSoftware/Brave-Browser-Dev",
        ("Brave Safe Storage", "Brave"),
    ),
    chromium(
        "braveOrigin",
        "Brave Origin",
        &["com.brave.Browser.origin"],
        "BraveSoftware/Brave-Origin",
        ("Brave Safe Storage", "Brave"),
    ),
    chromium(
        "braveOriginBeta",
        "Brave Origin Beta",
        &["com.brave.Browser.origin.beta"],
        "BraveSoftware/Brave-Origin-Beta",
        ("Brave Safe Storage", "Brave"),
    ),
    chromium(
        "braveOriginNightly",
        "Brave Origin Nightly",
        &["com.brave.Browser.origin.nightly"],
        "BraveSoftware/Brave-Origin-Nightly",
        ("Brave Safe Storage", "Brave"),
    ),
    chromium(
        "helium",
        "Helium",
        &["net.imput.helium"],
        "net.imput.helium",
        ("Helium Storage Key", "Helium"),
    ),
    root_profile(chromium(
        "opera",
        "Opera",
        &["com.operasoftware.Opera"],
        "com.operasoftware.Opera",
        ("Opera Safe Storage", "Opera"),
    )),
    root_profile(chromium(
        "operaGX",
        "Opera GX",
        &["com.operasoftware.OperaGX"],
        "com.operasoftware.OperaGX",
        ("Opera Safe Storage", "Opera"),
    )),
    linux(
        chromium(
            "vivaldi",
            "Vivaldi",
            &["com.vivaldi.Vivaldi"],
            "Vivaldi",
            ("Vivaldi Safe Storage", "Vivaldi"),
        ),
        ".config/vivaldi",
    ),
    chromium(
        "vivaldiSnapshot",
        "Vivaldi Snapshot",
        &["com.vivaldi.Vivaldi.snapshot"],
        "Vivaldi Snapshot",
        ("Vivaldi Safe Storage", "Vivaldi"),
    ),
    chromium(
        "island",
        "Island",
        &["io.island.Island", "com.island.Island"],
        "Island",
        ("Island Safe Storage", "Island"),
    ),
    chromium(
        "chromeBeta",
        "Google Chrome Beta",
        &["com.google.Chrome.beta"],
        "Google/Chrome Beta",
        ("Chrome Safe Storage", "Chrome"),
    ),
    chromium(
        "chromeDev",
        "Google Chrome Dev",
        &["com.google.Chrome.dev"],
        "Google/Chrome Dev",
        ("Chrome Safe Storage", "Chrome"),
    ),
    chromium(
        "chromeCanary",
        "Google Chrome Canary",
        &["com.google.Chrome.canary"],
        "Google/Chrome Canary",
        ("Chrome Safe Storage", "Chrome"),
    ),
    linux(
        chromium(
            "chromium",
            "Chromium",
            &["org.chromium.Chromium"],
            "Chromium",
            ("Chromium Safe Storage", "Chromium"),
        ),
        ".config/chromium",
    ),
];

pub fn windows_data_path(id: &str) -> Option<&'static str> {
    Some(match id {
        "chrome" => "Google/Chrome/User Data",
        "chromeBeta" => "Google/Chrome Beta/User Data",
        "chromeDev" => "Google/Chrome Dev/User Data",
        "chromeCanary" => "Google/Chrome SxS/User Data",
        "chromium" => "Chromium/User Data",
        "edge" => "Microsoft/Edge/User Data",
        "edgeBeta" => "Microsoft/Edge Beta/User Data",
        "edgeDev" => "Microsoft/Edge Dev/User Data",
        "edgeCanary" => "Microsoft/Edge SxS/User Data",
        "brave" => "BraveSoftware/Brave-Browser/User Data",
        "braveBeta" => "BraveSoftware/Brave-Browser-Beta/User Data",
        "braveNightly" => "BraveSoftware/Brave-Browser-Nightly/User Data",
        "vivaldi" => "Vivaldi/User Data",
        _ => return None,
    })
}

fn configured_local_app_data() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

pub fn user_home() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .or_else(|| std::env::var_os("HOME"))
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
}

pub fn browser_data_dir(id: &str) -> Option<PathBuf> {
    definition(id)?.data_dir(&user_home()?)
}

pub fn definition(id: &str) -> Option<&'static BrowserDefinition> {
    BROWSERS.iter().find(|d| d.id == id)
}

pub fn resolve_source(source: &str, home: Option<&Path>) -> Result<ImportSource, String> {
    if let Some(path) = source.strip_prefix("chromium:") {
        return Ok(ImportSource::ChromiumProfile {
            label: "Chromium".into(),
            path: PathBuf::from(path),
        });
    }
    if let Some(path) = source.strip_prefix("html:") {
        return Ok(ImportSource::BookmarksFile {
            path: PathBuf::from(path),
        });
    }
    let found = definition(source)
        .filter(|d| d.is_chromium_based())
        .ok_or_else(|| format!("Ardia can't import from {source:?} yet"))?;
    let home = home.ok_or("there's no home folder to look in")?;
    let root = found
        .data_dir(home)
        .ok_or_else(|| format!("Ardia can't import from {source:?} yet"))?;
    let path = if found.root_is_profile {
        root
    } else {
        root.join("Default")
    };
    Ok(ImportSource::ChromiumProfile {
        label: found.name.into(),
        path,
    })
}

pub fn read_source(source: &ImportSource) -> Result<BookmarkNode, String> {
    match source {
        ImportSource::ChromiumProfile { path, .. } => {
            import_chromium_profile(path).map_err(|e| e.to_string())
        }
        ImportSource::BookmarksFile { path } => {
            let kind = if path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
            {
                BookmarkSource::Chromium
            } else {
                BookmarkSource::NetscapeHtml
            };
            import_bookmarks_file(kind, path).map_err(|e| e.to_string())
        }
    }
}

pub const DATA_LABELS: [(&str, &str); 13] = [
    ("bookmarks", "Bookmarks"),
    ("history", "History"),
    ("passwords", "Passwords"),
    ("cookies", "Cookies"),
    ("autofill", "Addresses and cards"),
    ("cards", "Payment Cards"),
    ("tabs", "Tabs"),
    ("spaces", "Spaces"),
    ("pinnedTabs", "Pinned Tabs"),
    ("favorites", "Favorites"),
    ("linkRules", "Air Traffic Control"),
    ("archive", "Archived tabs"),
    ("extensions", "Extensions"),
];

pub const SUPPORTED_KINDS: [&str; 13] = [
    "autofill",
    "tabs",
    "spaces",
    "pinnedTabs",
    "favorites",
    "linkRules",
    "archive",
    "bookmarks",
    "history",
    "passwords",
    "cookies",
    "cards",
    "extensions",
];
pub const SAFARI_KINDS: [&str; 3] = ["bookmarks", "history", "tabs"];

pub const NOT_YET: &str = "Not available yet";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportRequest {
    pub source: String,
    pub data: Vec<String>,
}

pub fn parse_request(request: &str) -> ImportRequest {
    let whole = || ImportRequest {
        source: request.to_owned(),
        data: vec!["bookmarks".to_owned()],
    };
    if request.starts_with("chromium:") || request.starts_with("html:") {
        return whole();
    }
    match request.split_once(':') {
        Some((source, data)) => ImportRequest {
            source: source.to_owned(),
            data: data
                .split(',')
                .map(str::trim)
                .filter(|key| !key.is_empty())
                .map(str::to_owned)
                .collect(),
        },
        None => whole(),
    }
}

pub fn stages_for(request: &ImportRequest) -> Vec<ImportStage> {
    let mut stages: Vec<ImportStage> = Vec::new();
    for key in &request.data {
        if stages.iter().any(|stage| &stage.key == key) {
            continue;
        }
        let label = DATA_LABELS
            .iter()
            .find(|(known, _)| known == key)
            .map_or(key.as_str(), |(_, label)| label);
        let mut stage = ImportStage::new(key, label);
        if !SUPPORTED_KINDS.contains(&key.as_str()) {
            stage.state = StageState::Failed(NOT_YET.to_owned());
        }
        stages.push(stage);
    }
    stages
}

fn source_name(source: &str) -> String {
    definition(source)
        .map(|d| d.name.to_owned())
        .unwrap_or_else(|| {
            let mut chars = source.chars();
            chars
                .next()
                .map(|first| first.to_uppercase().chain(chars).collect())
                .unwrap_or_default()
        })
}

pub fn plan_for_request(
    source: &str,
    profile: ProfileId,
    home: Option<&Path>,
) -> Result<ImportPlan, String> {
    let request = parse_request(source);
    let name = source_name(&request.source);
    if request.source == crate::import_run::SAFARI {
        return Ok(ImportPlan {
            source_id: request.source.clone(),
            source_name: "Safari".into(),
            kinds: request.data,
            target: Some(profile),
            ..ImportPlan::default()
        });
    }
    if let Some(found) = definition(&request.source).filter(|d| d.family == Family::Firefox) {
        let root = home
            .and_then(|home| found.data_dir(home))
            .ok_or("there's no home folder to look in")?;
        let mut profiles = firefox_profiles(found, &root);
        profiles.sort_by_key(|p| !p.is_default);
        profiles.truncate(1);
        if profiles.is_empty() {
            return Err(format!("{} has no profiles on this computer", found.name));
        }
        return Ok(ImportPlan {
            source_id: found.id.to_owned(),
            source_name: found.name.to_owned(),
            profiles,
            kinds: request.data,
            target: Some(profile),
            ..ImportPlan::default()
        });
    }
    let plan = match resolve_source(&request.source, home)? {
        ImportSource::BookmarksFile { path } => ImportPlan {
            source_id: "html".into(),
            source_name: ImportSource::BookmarksFile { path: path.clone() }.label(),
            kinds: vec!["bookmarks".into()],
            target: Some(profile),
            file: Some(path.to_string_lossy().into_owned()),
            ..ImportPlan::default()
        },
        ImportSource::ChromiumProfile { label, path } => ImportPlan {
            source_id: request
                .source
                .split(':')
                .next()
                .unwrap_or_default()
                .to_owned(),
            source_name: if request.source.starts_with("chromium:") {
                label
            } else {
                name
            },
            profiles: vec![ImportBrowserProfile {
                id: path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                path: path.to_string_lossy().into_owned(),
                is_default: true,
                ..ImportBrowserProfile::default()
            }],
            kinds: request.data,
            target: Some(profile),
            file: None,
            ..Default::default()
        },
    };
    Ok(plan)
}

pub fn start(coordinator: &AppCoordinator, source: String, profile: ProfileId) {
    let home = crate::import::user_home();
    match plan_for_request(&source, profile, home.as_deref()) {
        Ok(plan) => crate::import_run::run_without_unlocking(coordinator, plan),
        Err(problem) => {
            let request = parse_request(&source);
            let run = coordinator.begin_import(&source_name(&request.source), stages_for(&request));
            coordinator.import_failed(run, problem);
        }
    }
}

pub(crate) fn inside_root(root: &Path, relative: &str) -> Option<PathBuf> {
    use std::path::Component;
    if relative == "." {
        return Some(root.to_path_buf());
    }
    let parts = Path::new(relative);
    if relative.is_empty()
        || relative.contains('\0')
        || !parts
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
    {
        return None;
    }
    let joined = root.join(parts);
    let real_root = root.canonicalize().ok()?;
    let real = joined.canonicalize().ok()?;
    (real.starts_with(&real_root) && real != real_root).then_some(joined)
}

fn is_chromium_profile(dir: &Path) -> bool {
    ["Preferences", "Bookmarks", "History", "Login Data"]
        .iter()
        .any(|file| dir.join(file).is_file())
}

fn chromium_kinds(dir: &Path, arc: bool) -> Vec<String> {
    let has = |names: &[&str]| names.iter().any(|n| dir.join(n).exists());
    let mut kinds = Vec::new();
    if has(&["Bookmarks", "AccountBookmarks"]) {
        kinds.push("bookmarks");
    }
    if has(&["History"]) {
        kinds.push("history");
    }
    if !arc && crate::import_readers::chromium_sessions::latest_file(dir).is_some() {
        kinds.push("tabs");
    }
    if has(&["Login Data", "Login Data For Account"]) {
        kinds.push("passwords");
    }
    if has(&["Network/Cookies", "Cookies"]) {
        kinds.push("cookies");
    }
    if has(&["Web Data"]) {
        kinds.push("autofill");
    }
    if has(&["Extensions", "Preferences", "Secure Preferences"]) {
        kinds.push("extensions");
    }
    kinds.into_iter().map(str::to_owned).collect()
}

pub fn chromium_profiles(definition: &BrowserDefinition, root: &Path) -> Vec<ImportBrowserProfile> {
    let local_state = crate::import_readers::read_regular(
        &root.join("Local State"),
        crate::import_readers::PROFILE_FILE_BYTES,
    )
    .ok()
    .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
    let profile = local_state.as_ref().and_then(|s| s.get("profile"));
    let empty = serde_json::Map::new();
    let info_cache = profile
        .and_then(|p| p.get("info_cache"))
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let order: Vec<String> = profile
        .and_then(|p| p.get("profiles_order"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    let last_used = profile
        .and_then(|p| p.get("last_used"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let mut dirs: Vec<String> = Vec::new();
    if definition.root_is_profile && is_chromium_profile(root) {
        dirs.push(".".into());
    }
    let mut cached: Vec<&String> = info_cache.keys().collect();
    cached.sort();
    for dir in order.iter().chain(cached) {
        if !dirs.contains(dir) {
            dirs.push(dir.clone());
        }
    }
    let mut listed: Vec<String> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n == "Default" || n.starts_with("Profile "))
        .collect();
    listed.sort();
    for name in listed {
        if !dirs.contains(&name) {
            dirs.push(name);
        }
    }
    if definition.root_is_profile {
        let mut side: Vec<String> = std::fs::read_dir(root.join("_side_profiles"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| format!("_side_profiles/{}", e.file_name().to_string_lossy()))
            .collect();
        side.sort();
        dirs.extend(side);
    }
    let arc = definition.family == Family::Arc;
    let mut out = Vec::new();
    let mut fallback = 0;
    for dir in dirs {
        let Some(path) = inside_root(root, &dir) else {
            continue;
        };
        if !is_chromium_profile(&path) {
            continue;
        }
        fallback += 1;
        let info = info_cache.get(&dir).or_else(|| {
            (dir == ".")
                .then(|| info_cache.get("Default").or_else(|| info_cache.get("")))
                .flatten()
        });
        let text = |key: &str| {
            info.and_then(|i| i.get(key))
                .and_then(Value::as_str)
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
        };
        let name = text("name").unwrap_or_else(|| {
            if dir == "Default" || dir == "." {
                "Default".into()
            } else {
                format!("Profile {fallback}")
            }
        });
        out.push(ImportBrowserProfile {
            name,
            path: path.to_string_lossy().into_owned(),
            email: text("user_name"),
            is_default: dir == last_used.clone().unwrap_or_else(|| "Default".into())
                || (dir == "." && last_used.is_none()),
            kinds: chromium_kinds(&path, arc),
            tabs_need_key: !arc && crate::import_readers::chromium_sessions::needs_key(&path),
            id: dir,
            ..ImportBrowserProfile::default()
        });
    }
    out
}

pub fn browser_profiles(user_data: &Path) -> Vec<ImportBrowserProfile> {
    let definition = definition("chrome").copied().unwrap_or(BROWSERS[0]);
    chromium_profiles(&definition, user_data)
}

#[cfg(target_os = "macos")]
fn attach_arc_spaces(home: &Path, profiles: &mut [ImportBrowserProfile]) {
    use crate::import_readers::arc_sidebar;
    let folder = home.join("Library/Application Support/Arc");
    let sidebar = arc_sidebar::load(&folder);
    let names: std::collections::HashMap<String, String> = sidebar
        .as_ref()
        .map(|s| {
            s.spaces
                .iter()
                .rev()
                .map(|sp| (sp.id.clone(), sp.name.clone()))
                .collect()
        })
        .unwrap_or_default();
    let mut extras = Vec::new();
    if let Some(routing) = arc_sidebar::bounded_read(
        &folder.join(crate::import_readers::arc_extras::ROUTING_FILE),
        &folder,
        crate::import_readers::arc_extras::ROUTING_BYTES,
    )
    .and_then(|data| crate::import_readers::arc_extras::routing(&data, &names).ok())
        && (!routing.rules.is_empty() || routing.skipped > 0 || routing.changes_fallback())
    {
        extras.push("linkRules");
    }
    if folder
        .join(crate::import_readers::arc_extras::ARCHIVE_FILE)
        .exists()
        || crate::import_readers::arc_extras::threshold(
            &crate::import_readers::arc_extras::preferences_file(home),
        )
        .is_some()
    {
        extras.push("archive");
    }
    for profile in profiles.iter_mut() {
        for kind in &extras {
            add_kind(&mut profile.kinds, kind);
        }
    }
    let Some(sidebar) = sidebar else {
        return;
    };
    for profile in profiles {
        let spaces: Vec<&crate::import_readers::SpaceSuggestion> = sidebar
            .spaces
            .iter()
            .filter(|s| s.profile_id == profile.id)
            .collect();
        profile.spaces = spaces.iter().map(|s| space_summary(s, None)).collect();
        if !spaces.is_empty() {
            for kind in ["spaces", "pinnedTabs", "tabs"] {
                add_kind(&mut profile.kinds, kind);
            }
        }
        if sidebar
            .favorites
            .get(&profile.id)
            .is_some_and(|f| !f.is_empty())
        {
            add_kind(&mut profile.kinds, "favorites");
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn attach_arc_spaces(_home: &Path, _profiles: &mut [ImportBrowserProfile]) {}

pub fn is_access_denied(dir: &Path) -> bool {
    if std::fs::symlink_metadata(dir).is_err() {
        return false;
    }
    match std::fs::read_dir(dir) {
        Ok(_) => false,
        Err(e) => e.kind() == std::io::ErrorKind::PermissionDenied,
    }
}

fn add_kind(kinds: &mut Vec<String>, kind: &str) {
    if !kinds.iter().any(|k| k == kind) {
        kinds.push(kind.to_owned());
    }
}

fn space_summary(
    space: &crate::import_readers::SpaceSuggestion,
    container_name: Option<String>,
) -> ardia_ui::host_data::ImportSpace {
    ardia_ui::host_data::ImportSpace {
        id: space.id.clone(),
        name: space.name.clone(),
        color: space.color.clone(),
        emoji: space.emoji.clone(),
        pinned_count: space.pinned_count(),
        tab_count: space.tabs.len(),
        container_name,
    }
}

#[cfg(target_os = "macos")]
pub fn firefox_profiles(definition: &BrowserDefinition, root: &Path) -> Vec<ImportBrowserProfile> {
    use crate::import_readers::{firefox, zen};
    let Ok(ini) = crate::import_readers::read_regular(
        &root.join("profiles.ini"),
        crate::import_readers::PROFILE_FILE_BYTES,
    ) else {
        return Vec::new();
    };
    firefox::profiles(&String::from_utf8_lossy(&ini))
        .into_iter()
        .filter_map(|p| {
            let dir = inside_root(root, &p.path)?;
            if !dir.is_dir() {
                return None;
            }
            let has = |name: &str| dir.join(name).exists();
            let mut kinds: Vec<String> = Vec::new();
            if has("places.sqlite") {
                kinds.extend(["bookmarks".to_owned(), "history".to_owned()]);
            }
            if firefox::session_file(&dir).is_some() {
                kinds.push("tabs".into());
            }
            if has("logins.json") || has("logins.db") {
                kinds.push("passwords".into());
            }
            if has("cookies.sqlite") {
                kinds.push("cookies".into());
            }
            let mut spaces = Vec::new();
            if definition.sidebar == ImportSidebar::Zen
                && let Ok(sidebar) = zen::load(&dir, &p.path)
                && !sidebar.spaces.is_empty()
            {
                let containers = zen::container_names(&dir);
                spaces = sidebar
                    .spaces
                    .iter()
                    .map(|s| {
                        space_summary(s, s.container.and_then(|c| containers.get(&c).cloned()))
                    })
                    .collect();
                kinds.extend(["spaces".to_owned(), "pinnedTabs".to_owned()]);
                add_kind(&mut kinds, "tabs");
                if !sidebar.essentials.is_empty() {
                    kinds.push("favorites".into());
                }
            }
            Some(ImportBrowserProfile {
                id: p.path.clone(),
                name: p.name,
                path: dir.to_string_lossy().into_owned(),
                email: None,
                is_default: p.is_default,
                kinds,
                spaces,
                ..ImportBrowserProfile::default()
            })
        })
        .collect()
}

#[cfg(not(target_os = "macos"))]
pub fn firefox_profiles(
    _definition: &BrowserDefinition,
    _root: &Path,
) -> Vec<ImportBrowserProfile> {
    Vec::new()
}

pub fn detect_browsers(home: &Path, local: Option<&Path>) -> Vec<ImportBrowser> {
    detect_browsers_at(home, local, &|bundles: &[&str]| {
        bundles
            .iter()
            .any(|bundle| crate::app_icons::app_path_for_bundle(bundle).is_some())
    })
}

pub fn detect_browsers_with(
    home: &Path,
    installed: &dyn Fn(&[&str]) -> bool,
) -> Vec<ImportBrowser> {
    detect_browsers_at(home, None, installed)
}

fn detect_browsers_at(
    home: &Path,
    local: Option<&Path>,
    installed: &dyn Fn(&[&str]) -> bool,
) -> Vec<ImportBrowser> {
    BROWSERS
        .iter()
        .filter_map(|definition| {
            let mut profiles = match definition.family {
                Family::Safari => {
                    if !(cfg!(target_os = "macos") && home.join("Library/Safari").is_dir()) {
                        return None;
                    }
                    Vec::new()
                }
                Family::Firefox => {
                    firefox_profiles(definition, &definition.data_dir_at(home, local)?)
                }
                Family::Chromium | Family::Arc => {
                    let root = definition.data_dir_at(home, local)?;
                    let mut found = chromium_profiles(definition, &root);
                    if definition.family == Family::Arc {
                        attach_arc_spaces(home, &mut found);
                    }
                    found
                }
            };
            let asks_app_for_tabs = definition.id == "dia" && installed(definition.bundle_ids);
            if asks_app_for_tabs {
                for profile in &mut profiles {
                    profile.kinds.retain(|k| k != "tabs");
                    profile
                        .kinds
                        .extend(["tabs".to_owned(), "pinnedTabs".to_owned()]);
                    profile.tabs_need_key = false;
                }
            }
            if definition.id == "dia" {
                for profile in &mut profiles {
                    if Path::new(&profile.path).join("tabs.db").exists() {
                        profile.dia_sidebar = true;
                        profile.tabs_need_key = true;
                        for kind in ["tabs", "pinnedTabs", "favorites"] {
                            add_kind(&mut profile.kinds, kind);
                        }
                    }
                }
            }
            let needs_full_disk_access = definition.family != Family::Safari
                && profiles.is_empty()
                && definition.data_dir_at(home, local).is_some_and(|root| {
                    is_access_denied(&root)
                        && ["Local State", "Default", "profiles.ini"]
                            .iter()
                            .any(|name| std::fs::symlink_metadata(root.join(name)).is_ok())
                });
            if definition.family != Family::Safari && profiles.is_empty() && !needs_full_disk_access
            {
                return None;
            }
            let kinds = if definition.family == Family::Safari {
                SAFARI_KINDS.iter().map(|k| (*k).to_owned()).collect()
            } else {
                let mut kinds: Vec<String> = Vec::new();
                for profile in &profiles {
                    for kind in &profile.kinds {
                        add_kind(&mut kinds, kind);
                    }
                }
                kinds
            };
            Some(ImportBrowser {
                id: definition.id.to_owned(),
                name: definition.name.to_owned(),
                profiles,
                kinds,
                sidebar: definition.sidebar,
                needs_keychain: definition.is_chromium_based(),
                keychain_service: definition.keychain.map(|(service, _)| service.to_owned()),
                asks_app_for_tabs,
                needs_full_disk_access,
                safari_access: definition.family == Family::Safari
                    && crate::import_readers::safari_has_access(home),
            })
        })
        .collect()
}

pub fn refresh_browsers(coordinator: &AppCoordinator) {
    let me = coordinator.weak();
    let home = crate::import::user_home();
    let carried = crate::counted::carried();
    let spawned = std::thread::Builder::new()
        .name("ardia-import-browsers".into())
        .spawn(move || {
            let _counting = carried.enter();
            let found = home
                .as_deref()
                .map(|home| detect_browsers(home, configured_local_app_data().as_deref()))
                .unwrap_or_default();
            if let Some(coordinator) = me.upgrade() {
                coordinator.post(move |coordinator| {
                    coordinator.bridge.lock().import_browsers = Some(found);
                    coordinator.signal.emit(HostTopics::IMPORT);
                });
            }
        });
    if let Err(problem) = spawned {
        log::warn!("other browsers couldn't be listed: {problem}");
        coordinator.bridge.lock().import_browsers = Some(Vec::new());
        coordinator.signal.emit(HostTopics::IMPORT);
    }
}

pub fn run_plan(coordinator: &AppCoordinator, plan: ImportPlan) {
    crate::import_run::run(coordinator, plan);
}

impl AppCoordinator {
    pub fn import_progress(&self) -> Option<ImportProgress> {
        self.bridge.lock().import.clone()
    }

    pub fn begin_import(&self, source: &str, stages: Vec<ImportStage>) -> u64 {
        let run = {
            let mut bridge = self.bridge.lock();
            bridge.import_runs += 1;
            let run = bridge.import_runs;
            bridge.import = Some(ImportProgress::new(run, source, stages));
            run
        };
        self.signal.emit(HostTopics::IMPORT);
        run
    }

    pub(crate) fn update_import(&self, run: u64, change: impl FnOnce(&mut ImportProgress)) {
        let changed = {
            let mut bridge = self.bridge.lock();
            match bridge.import.as_mut() {
                Some(progress) if progress.run == run => {
                    change(progress);
                    true
                }
                _ => false,
            }
        };
        if changed {
            self.signal.emit(HostTopics::IMPORT);
        }
    }

    pub(crate) fn abort_import(&self) {
        let cancel = self.bridge.lock().import_cancel.take();
        if let Some(cancel) = cancel {
            cancel.store(true, std::sync::atomic::Ordering::Release);
            let run = self
                .bridge
                .lock()
                .import
                .as_ref()
                .map(|progress| progress.run);
            if let Some(run) = run {
                self.update_import(run, |progress| {
                    if !progress.finished {
                        progress.fail("Cancelled".to_owned());
                    }
                });
            }
        }
    }

    pub(crate) fn import_failed(&self, run: u64, problem: String) {
        self.update_import(run, |progress| progress.fail(problem.clone()));
    }

    fn imported_folders(&self) -> ImportedFolders {
        if let Some(known) = self.bridge.lock().imported_folders.clone() {
            return known;
        }
        let loaded = self
            .config
            .data_dir
            .as_deref()
            .map(|dir| read_imported_folders(&DataDir::new(dir)))
            .unwrap_or_default();
        self.bridge.lock().imported_folders = Some(loaded.clone());
        loaded
    }

    fn keep_imported_folders(&self, folders: ImportedFolders) {
        if let Some(dir) = self.config.data_dir.clone() {
            save_imported_folders(dir, imported_folders_value(&folders));
        }
        self.bridge.lock().imported_folders = Some(folders);
    }

    pub(crate) fn merge_import(
        &self,
        profile: &ProfileId,
        label: &str,
        imported: &BookmarkNode,
    ) -> Option<usize> {
        let state = self.store.snapshot();
        state.profile(profile.as_str())?;
        let key = state.engine_profile(profile);
        let now = ardia_state::store::now_ms();
        let mut made = self.imported_folders();
        let mut next = (*state).clone();
        let tree = std::sync::Arc::make_mut(
            std::sync::Arc::make_mut(&mut next.bookmarks)
                .entry(key.clone())
                .or_insert_with(|| std::sync::Arc::new(BookmarkTree::new(&key, now))),
        );
        let merged = import_into_tree(tree, self.store.ids(), &mut made, imported, label, now);
        if merged.links > 0 || merged.folders > 0 {
            self.store.replace(next);
        }
        self.keep_imported_folders(made);
        Some(merged.links)
    }
}

static FOLDER_SAVES: std::sync::Mutex<Option<std::collections::HashMap<PathBuf, u64>>> =
    std::sync::Mutex::new(None);

static FOLDER_WRITES: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn save_imported_folders(dir: PathBuf, value: Value) {
    let turn = {
        let mut saves = FOLDER_SAVES.lock().unwrap_or_else(|e| e.into_inner());
        let latest = saves
            .get_or_insert_with(Default::default)
            .entry(dir.clone())
            .or_default();
        *latest += 1;
        *latest
    };
    let write = move || {
        let _writing = FOLDER_WRITES.lock().unwrap_or_else(|e| e.into_inner());
        let stale = FOLDER_SAVES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .and_then(|s| s.get(&dir))
            .is_some_and(|latest| *latest != turn);
        if stale {
            return;
        }
        if let Err(problem) = documents::write_versioned(
            &DataDir::new(&dir),
            IMPORTED_FOLDERS_DOCUMENT,
            "version",
            IMPORTED_FOLDERS_VERSION,
            value,
        ) {
            log::warn!("couldn't save which bookmark folders imports made: {problem}");
        }
    };
    if let Err(problem) = std::thread::Builder::new()
        .name("ardia-import-folders".into())
        .spawn(write)
    {
        log::warn!("couldn't save which bookmark folders imports made: {problem}");
    }
}

pub const IMPORTED_FOLDERS_DOCUMENT: &str = "imported-bookmarks.json";
pub const IMPORTED_FOLDERS_VERSION: u64 = 1;

pub fn read_imported_folders(dir: &DataDir) -> ImportedFolders {
    let documents::DocRead::Usable { doc, .. } = documents::read_versioned(
        dir,
        IMPORTED_FOLDERS_DOCUMENT,
        "version",
        IMPORTED_FOLDERS_VERSION,
    ) else {
        return ImportedFolders::new();
    };
    doc.get("folders")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(id, saved)| {
            let text = |key: &str| saved.get(key).and_then(Value::as_str).map(str::to_owned);
            Some((
                id.clone(),
                ImportedFolder {
                    source: text("source")?,
                    engine: text("engine")?,
                    wrapper: saved
                        .get("wrapper")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    adopted: saved
                        .get("adopted")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                },
            ))
        })
        .collect()
}

pub fn imported_folders_value(folders: &ImportedFolders) -> Value {
    let entries: serde_json::Map<String, Value> = folders
        .iter()
        .map(|(id, folder)| {
            let mut saved = json!({ "source": folder.source, "engine": folder.engine });
            if folder.wrapper {
                saved["wrapper"] = json!(true);
            }
            if folder.adopted {
                saved["adopted"] = json!(true);
            }
            (id.clone(), saved)
        })
        .collect();
    json!({ "folders": entries })
}

#[cfg(test)]
mod tests {

    #[test]
    fn saving_imported_folders_never_waits_for_a_write_in_progress() {
        let dir = tempfile::tempdir().unwrap();
        let writing = FOLDER_WRITES.lock().unwrap_or_else(|e| e.into_inner());
        let path = dir.path().to_path_buf();
        let (done, answer) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            save_imported_folders(path.clone(), serde_json::json!({ "folders": { "a": 1 } }));
            save_imported_folders(path, serde_json::json!({ "folders": { "b": 2 } }));
            let _ = done.send(());
        });
        let returned = answer.recv_timeout(std::time::Duration::from_secs(5));
        drop(writing);
        assert!(returned.is_ok(), "the save waited for the writer");
        let file = dir.path().join(IMPORTED_FOLDERS_DOCUMENT);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let text = std::fs::read_to_string(&file).unwrap_or_default();
            if text.contains("\"b\"") {
                assert!(!text.contains("\"a\""));
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the latest save lands"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
    use super::*;

    #[test]
    fn sources_resolve_to_profiles_and_files() {
        let home = Path::new("/Users/x");
        match resolve_source("chrome", Some(home)).unwrap() {
            ImportSource::ChromiumProfile { label, path } => {
                assert_eq!(label, "Google Chrome");
                assert!(path.ends_with("Default"));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(
            resolve_source("html:/tmp/b.html", None).unwrap(),
            ImportSource::BookmarksFile {
                path: PathBuf::from("/tmp/b.html")
            }
        );
        assert!(resolve_source("netscape", Some(home)).is_err());
        assert!(resolve_source("chrome", None).is_err());
    }

    #[test]
    fn requests_name_the_browser_and_the_data() {
        assert_eq!(
            parse_request("chrome:bookmarks,history,,passwords"),
            ImportRequest {
                source: "chrome".into(),
                data: vec!["bookmarks".into(), "history".into(), "passwords".into()],
            }
        );
        assert_eq!(
            parse_request("html:/tmp/a:b.html").source,
            "html:/tmp/a:b.html"
        );
        assert_eq!(parse_request("arc").data, vec!["bookmarks".to_owned()]);
        let stages = stages_for(&parse_request("dia:history,bookmarks,history"));
        assert_eq!(stages.len(), 2);
        assert_eq!(stages[0].state, StageState::Waiting);
        assert_eq!(stages[1].state, StageState::Waiting);
        assert_eq!(
            stages_for(&parse_request("arc:readingList"))[0].state,
            StageState::Failed(NOT_YET.into())
        );
        assert_eq!(source_name("chrome"), "Google Chrome");
        assert_eq!(source_name("firefox"), "Firefox");
    }

    #[test]
    fn html_files_import() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bookmarks.html");
        std::fs::write(
            &path,
            "<!DOCTYPE NETSCAPE-Bookmark-file-1>\n<DL><p><DT><A HREF=\"https://x.example/\">X</A></DL><p>",
        )
        .unwrap();
        let tree = read_source(&ImportSource::BookmarksFile { path }).unwrap();
        assert_eq!(tree.link_count(), 1);
    }

    #[test]
    #[cfg(unix)]
    fn a_chosen_bookmarks_file_is_read_without_waiting_and_within_its_limit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bookmarks.html");
        let fifo = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        let (done, finished) = std::sync::mpsc::channel();
        let reading = path.clone();
        std::thread::spawn(move || {
            let _ = done.send(read_source(&ImportSource::BookmarksFile { path: reading }).is_err());
        });
        assert_eq!(
            finished.recv_timeout(std::time::Duration::from_secs(5)),
            Ok(true),
            "a FIFO is refused at once"
        );
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(read_source(&ImportSource::BookmarksFile { path: path.clone() }).is_err());
        std::fs::remove_dir(&path).unwrap();
        let big = std::fs::File::create(&path).unwrap();
        big.set_len(ardia_import_core::MAX_INPUT_BYTES as u64 + 1)
            .unwrap();
        let refused = read_source(&ImportSource::BookmarksFile { path }).unwrap_err();
        assert!(refused.contains("tooLarge"), "{refused}");
        let json = dir.path().join("Bookmarks.json");
        let fifo = std::ffi::CString::new(json.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        let (done, finished) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = done.send(read_source(&ImportSource::BookmarksFile { path: json }).is_err());
        });
        assert_eq!(
            finished.recv_timeout(std::time::Duration::from_secs(5)),
            Ok(true),
            "a FIFO chosen as a Chromium bookmarks file is refused at once"
        );
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn discovery_lists_every_browser_the_old_importer_did() {
        let home = crate::import_readers::fixture("home");
        let found = detect_browsers_with(&home, &|bundles| {
            bundles.contains(&"company.thebrowser.dia")
        });
        let ids: Vec<&str> = found.iter().map(|b| b.id.as_str()).collect();
        for id in [
            "chrome",
            "arc",
            "dia",
            "brave",
            "braveBeta",
            "helium",
            "opera",
        ] {
            assert!(ids.contains(&id), "{id} in {ids:?}");
        }
        #[cfg(target_os = "macos")]
        for id in ["firefox", "zen"] {
            assert!(ids.contains(&id), "{id} in {ids:?}");
        }
        let beta = found.iter().find(|b| b.id == "braveBeta").unwrap();
        assert_eq!(beta.name, "Brave Beta");
        assert_eq!(beta.keychain_service.as_deref(), Some("Brave Safe Storage"));
        assert_eq!(
            beta.profiles
                .iter()
                .map(|p| p.id.as_str())
                .collect::<Vec<_>>(),
            vec!["Default", "Profile 1"]
        );
        assert!(!beta.profiles[0].tabs_need_key);
        assert!(beta.profiles[1].tabs_need_key);
        assert!(beta.profiles[0].kinds.contains(&"tabs".to_owned()));
        let dia = found.iter().find(|b| b.id == "dia").unwrap();
        assert!(dia.asks_app_for_tabs);
        assert!(
            dia.profiles
                .iter()
                .all(|p| p.kinds.contains(&"pinnedTabs".to_owned()))
        );
        assert!(
            !found
                .iter()
                .find(|b| b.id == "chrome")
                .unwrap()
                .asks_app_for_tabs
        );
        let arc = found.iter().find(|b| b.id == "arc").unwrap();
        assert_eq!(arc.sidebar, ImportSidebar::Arc);
        #[cfg(target_os = "macos")]
        {
            assert!(arc.profiles.iter().any(|p| !p.spaces.is_empty()));
            let zen = found.iter().find(|b| b.id == "zen").unwrap();
            assert!(!zen.needs_keychain);
            assert_eq!(
                zen.profiles
                    .iter()
                    .map(|p| p.name.as_str())
                    .collect::<Vec<_>>(),
                vec![
                    "Default (release)",
                    "Legacy",
                    "Recovered",
                    "Plain",
                    "Containers",
                    "Places"
                ]
            );
            assert_eq!(
                zen.profiles[0]
                    .spaces
                    .iter()
                    .map(|s| s.name.as_str())
                    .collect::<Vec<_>>(),
                vec!["Work", "Space 2"]
            );
        }
        let opera = found.iter().find(|b| b.id == "opera").unwrap();
        assert_eq!(opera.profiles[0].id, ".");
    }

    #[test]
    #[cfg(unix)]
    fn profile_folders_outside_the_browser_folder_are_never_read() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("Chrome");
        let outside = home.path().join("outside");
        for dir in [root.join("Default"), outside.clone()] {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("Preferences"), "{}").unwrap();
        }
        std::os::unix::fs::symlink(&outside, root.join("Profile 3")).unwrap();
        let mut cache = serde_json::Map::new();
        for (dir, name) in [
            ("../outside".to_owned(), "Up"),
            (outside.display().to_string(), "Absolute"),
            ("Default/../../outside".to_owned(), "Sneaky"),
            ("Default".to_owned(), "Me"),
        ] {
            cache.insert(dir, json!({ "name": name }));
        }
        let local_state = json!({ "profile": { "info_cache": cache } });
        std::fs::write(root.join("Local State"), local_state.to_string()).unwrap();
        let chrome = definition("chrome").unwrap();
        let found = chromium_profiles(chrome, &root);
        assert_eq!(
            found.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            vec!["Default"]
        );
        #[cfg(target_os = "macos")]
        {
            let firefox_root = home.path().join("Firefox");
            std::fs::create_dir_all(&firefox_root).unwrap();
            std::fs::write(outside.join("places.sqlite"), "").unwrap();
            std::fs::write(
                firefox_root.join("profiles.ini"),
                "[Profile0]\nName=Escape\nIsRelative=1\nPath=../outside\nDefault=1\n",
            )
            .unwrap();
            let firefox = definition("firefox").unwrap();
            assert!(firefox_profiles(firefox, &firefox_root).is_empty());
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_local_state_that_is_a_pipe_does_not_hold_discovery_up() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("Chrome");
        std::fs::create_dir_all(root.join("Default")).unwrap();
        std::fs::write(root.join("Default/Preferences"), "{}").unwrap();
        let pipe = std::ffi::CString::new(root.join("Local State").display().to_string()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
        let (done, answer) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = done.send(chromium_profiles(definition("chrome").unwrap(), &root).len());
        });
        let found = answer
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("a pipe doesn't hold discovery up");
        assert_eq!(found, 1);
    }

    #[test]
    fn channels_fall_back_to_their_own_keychain_item() {
        let items = |id: &str| definition(id).unwrap().keychain_items();
        assert_eq!(
            items("edgeBeta"),
            vec![
                (
                    "Microsoft Edge Safe Storage".to_owned(),
                    "Microsoft Edge".to_owned()
                ),
                (
                    "Microsoft Edge Beta Safe Storage".to_owned(),
                    "Microsoft Edge Beta".to_owned()
                ),
            ]
        );
        assert_eq!(items("braveBeta").len(), 2);
        assert_eq!(
            items("helium"),
            vec![("Helium Storage Key".to_owned(), "Helium".to_owned())]
        );
        assert_eq!(items("arc").len(), 1);
        assert!(items("firefox").is_empty());
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn dia_profiles_with_a_sidebar_file_need_the_key_and_arc_offers_its_extras() {
        let home = crate::import_readers::fixture("home");
        let found = detect_browsers_with(&home, &|_| false);
        let dia = found.iter().find(|b| b.id == "dia").unwrap();
        let default = dia.profiles.iter().find(|p| p.id == "Default").unwrap();
        assert!(default.dia_sidebar && default.tabs_need_key);
        assert!(default.kinds.contains(&"favorites".to_owned()));
        let second = dia.profiles.iter().find(|p| p.id == "Profile 2").unwrap();
        assert!(!second.dia_sidebar);
        let arc = found.iter().find(|b| b.id == "arc").unwrap();
        let personal = arc.profiles.iter().find(|p| p.id == "Default").unwrap();
        assert!(personal.kinds.contains(&"linkRules".to_owned()));
        assert!(personal.kinds.contains(&"archive".to_owned()));
    }

    #[test]
    #[cfg(unix)]
    fn a_folder_macos_blocks_is_offered_with_full_disk_access() {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir().unwrap();
        let root = if cfg!(target_os = "macos") {
            home.path()
                .join("Library/Application Support/Google/Chrome")
        } else {
            home.path().join(".config/google-chrome")
        };
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("Local State"), "{}").unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o311)).unwrap();
        let found = detect_browsers_with(home.path(), &|_| false);
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
        let chrome = found
            .iter()
            .find(|b| b.id == "chrome")
            .expect("a blocked Chrome is still listed");
        assert!(chrome.needs_full_disk_access);
        assert!(chrome.profiles.is_empty());
        assert!(
            detect_browsers_with(home.path(), &|_| false)
                .iter()
                .all(|b| b.id != "chrome")
        );
    }

    #[test]
    fn every_onboarding_tile_imports_from_a_known_browser() {
        use ardia_ui::onboarding::source::source_tiles_on;
        let apps = [
            "/Applications/Arc.app",
            "/Applications/Dia.app",
            "/Applications/Google Chrome.app",
            "/Applications/Safari.app",
            "/Applications/Firefox.app",
            "/Applications/Zen.app",
            "/Applications/Zen Twilight.app",
            "/Applications/Brave Browser.app",
            "/Applications/Brave Browser Beta.app",
            "/Applications/Brave Browser Nightly.app",
            "/Applications/Microsoft Edge.app",
            "/Applications/Microsoft Edge Beta.app",
            "/Applications/Helium.app",
        ];
        let mut ids = Vec::new();
        for app in apps {
            let tiles = source_tiles_on(true, |path| path == app);
            let tile = tiles
                .iter()
                .find(|t| t.found)
                .unwrap_or_else(|| panic!("{app} is found"));
            let id = tile.import_id.unwrap_or(tile.source.key());
            assert!(definition(id).is_some(), "{app} imports from {id}");
            ids.push(id);
        }
        assert_eq!(
            ids,
            vec![
                "arc",
                "dia",
                "chrome",
                "safari",
                "firefox",
                "zen",
                "zen",
                "brave",
                "braveBeta",
                "braveNightly",
                "edge",
                "edgeBeta",
                "helium"
            ]
        );
        let names: Vec<String> = source_tiles_on(true, |_| false)
            .into_iter()
            .map(|t| t.name)
            .collect();
        assert!(names.contains(&"Brave or Edge".to_owned()));
        assert!(!names.iter().any(|n| n == "Helium" || n == "Chromium"));
    }
}
