use std::path::PathBuf;

use ardia_ui::pages::bookmarks::open::OpenMode;
use parking_lot::Mutex;
use serde_json::{Value, json};

use crate::selection_search::selection_label;

pub const TEST_KEY: &str = "contextMenu";
pub const TEST_FILE: &str = "context-menu.json";

static TEST_DUMP: Mutex<Option<PathBuf>> = Mutex::new(None);

pub fn set_test_file(file: Option<PathBuf>) {
    *TEST_DUMP.lock() = file;
}

pub fn test_file() -> Option<PathBuf> {
    TEST_DUMP.lock().clone()
}

pub fn test_file_for(
    scratch: bool,
    data_dir: Option<&std::path::Path>,
    test: Option<&str>,
) -> Option<PathBuf> {
    let test_instance = scratch && !crate::control_peer::signed_for_distribution();
    let wanted = test
        .filter(|_| test_instance)
        .and_then(|text| crate::control_peer::test_value(text, TEST_KEY))?;
    crate::control_peer::truthy(&wanted).then(|| data_dir.map(|dir| dir.join(TEST_FILE)))?
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    Video,
    Audio,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShareKind {
    Text,
    Link,
    Image,
    Video,
    Audio,
    Page,
}

impl ShareKind {
    fn key(self) -> &'static str {
        match self {
            ShareKind::Text => "text",
            ShareKind::Link => "link",
            ShareKind::Image => "image",
            ShareKind::Video => "video",
            ShareKind::Audio => "audio",
            ShareKind::Page => "page",
        }
    }

    fn title(self) -> &'static str {
        match self {
            ShareKind::Text => "Share Text…",
            ShareKind::Link => "Share Link…",
            ShareKind::Image => "Share Image…",
            ShareKind::Video => "Share Video…",
            ShareKind::Audio => "Share Audio…",
            ShareKind::Page => "Share Page…",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoFrameFailure {
    Unavailable,
    WriteFailed,
}

pub const VIDEO_FRAME_UNAVAILABLE: &str =
    "Couldn't save video frame\nNo frame could be captured from this video.";
pub const VIDEO_FRAME_WRITE_FAILED: &str =
    "Couldn't save video frame\nThe file couldn't be written.";

impl VideoFrameFailure {
    pub fn message(self) -> &'static str {
        match self {
            VideoFrameFailure::Unavailable => VIDEO_FRAME_UNAVAILABLE,
            VideoFrameFailure::WriteFailed => VIDEO_FRAME_WRITE_FAILED,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum MenuCommand {
    Open {
        url: String,
        place: OpenMode,
    },
    Share(Value),
    Search {
        text: String,
        engine: String,
        mode: OpenMode,
    },
    Back,
    Forward,
    Reload,
    SavePage,
    ViewSource,
    Inspect,
    VideoFrameSaveFailed(VideoFrameFailure),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageAction {
    ToggleLoop,
    ToggleControls,
    CopyVideoFrame,
    SaveVideoFrame,
    Print,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    Command(MenuCommand),
    Page(PageAction),
    Search { text: String, engine: String },
    CopyAddress(String),
    Nothing,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Entry {
    Item {
        title: String,
        act: Act,
        enabled: bool,
        checked: Option<bool>,
    },
    Native {
        id: &'static str,
        title: Option<&'static str>,
        enabled: Option<bool>,
    },
    Responder {
        title: &'static str,
        selector: &'static std::ffi::CStr,
        enabled: bool,
    },
    Submenu {
        title: &'static str,
        children: Vec<Entry>,
    },
    Separator,
}

impl Entry {
    pub fn title(&self) -> &str {
        match self {
            Entry::Item { title, .. } => title,
            Entry::Native { id, title, .. } => title.unwrap_or(id),
            Entry::Responder { title, .. } | Entry::Submenu { title, .. } => title,
            Entry::Separator => "",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Target {
    pub link: Option<String>,
    pub link_text: String,
    pub image: Option<String>,
    pub media: Option<String>,
    pub media_kind: Option<MediaKind>,
    pub media_loops: Option<bool>,
    pub media_shows_controls: Option<bool>,
    pub editable: bool,
    pub selection: String,
    pub page: Option<String>,
    pub page_title: String,
    pub point: (f64, f64),
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    pub pasteable: bool,
    pub search_engine: String,
    pub search_engine_id: String,
    pub native: Vec<String>,
    pub native_enabled: Vec<String>,
    pub link_frame: Option<String>,
}

fn is_web(url: Option<&str>) -> bool {
    url.and_then(|u| u.split_once(':'))
        .is_some_and(|(scheme, _)| matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https"))
}

fn collapsed(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn opens_from_page(url: &str, page: Option<&str>) -> bool {
    let scheme_of = |u: &str| u.split_once(':').map(|(s, _)| s.to_ascii_lowercase());
    match scheme_of(url).as_deref() {
        Some("http" | "https") => true,
        Some("about") => url.eq_ignore_ascii_case("about:blank"),
        Some(scheme @ ("file" | "ardia")) => page.and_then(scheme_of).as_deref() == Some(scheme),
        _ => false,
    }
}

impl Target {
    fn opener_page(&self) -> Option<String> {
        self.link_frame.clone().or_else(|| self.page.clone())
    }

    fn is_plain_page(&self) -> bool {
        self.link.is_none()
            && self.image.is_none()
            && self.media_kind.is_none()
            && self.selection.is_empty()
    }

    pub fn wants_selection(&self) -> bool {
        self.editable || self.native.iter().any(|id| id == "Copy" || id == "LookUp")
    }

    pub fn shares(&self) -> Vec<ShareKind> {
        if self.editable {
            return Vec::new();
        }
        let mut found = Vec::new();
        let link = is_web(self.link.as_deref());
        let selected_link = link && collapsed(&self.selection) == collapsed(&self.link_text);
        if !self.selection.is_empty() && !selected_link {
            found.push(ShareKind::Text);
        }
        if link {
            found.push(ShareKind::Link);
        }
        if is_web(self.image.as_deref()) {
            found.push(ShareKind::Image);
        }
        let media = is_web(self.media.as_deref());
        match self.media_kind {
            Some(MediaKind::Video) if media => found.push(ShareKind::Video),
            Some(MediaKind::Audio) if media => found.push(ShareKind::Audio),
            _ => {}
        }
        if found.is_empty() && self.is_plain_page_target() && is_web(self.page.as_deref()) {
            found.push(ShareKind::Page);
        }
        found
    }

    fn is_plain_page_target(&self) -> bool {
        self.link.is_none() && self.image.is_none() && self.media_kind.is_none()
    }

    fn share_value(&self, kind: ShareKind) -> Value {
        let mut share = json!({ "kind": kind.key(), "point": [self.point.0, self.point.1] });
        let url = |u: &Option<String>| json!(u.clone().unwrap_or_default());
        match kind {
            ShareKind::Text => share["text"] = json!(self.selection),
            ShareKind::Link => {
                share["url"] = url(&self.link);
                share["title"] = json!(self.link_text);
            }
            ShareKind::Image => share["url"] = url(&self.image),
            ShareKind::Video | ShareKind::Audio => share["url"] = url(&self.media),
            ShareKind::Page => {
                share["url"] = url(&self.page);
                share["title"] = json!(self.page_title);
            }
        }
        share
    }
}

struct Builder<'a> {
    target: &'a Target,
    native: Vec<String>,
    menu: Vec<Entry>,
}

fn item(title: impl Into<String>, act: Act) -> Entry {
    Entry::Item {
        title: title.into(),
        act,
        enabled: true,
        checked: None,
    }
}

fn open(title: &str, url: &Option<String>, place: OpenMode, page: Option<&str>) -> Entry {
    let url = url.clone().unwrap_or_default();
    Entry::Item {
        title: title.into(),
        enabled: opens_from_page(&url, page),
        act: Act::Command(MenuCommand::Open { url, place }),
        checked: None,
    }
}

fn copy_address(title: &str, url: &Option<String>) -> Entry {
    item(title, Act::CopyAddress(url.clone().unwrap_or_default()))
}

fn responder(title: &'static str, selector: &'static std::ffi::CStr, enabled: bool) -> Entry {
    Entry::Responder {
        title,
        selector,
        enabled,
    }
}

impl Builder<'_> {
    fn take(&mut self, id: &'static str, title: Option<&'static str>) -> Option<Entry> {
        let at = self.native.iter().position(|n| n == id)?;
        self.native.remove(at);
        Some(Entry::Native {
            id,
            title,
            enabled: None,
        })
    }

    fn add(&mut self, entry: Option<Entry>) {
        if let Some(entry) = entry {
            self.menu.push(entry);
        }
    }

    fn push(&mut self, entry: Entry) {
        self.menu.push(entry);
    }

    fn separate(&mut self) {
        if self
            .menu
            .last()
            .is_some_and(|last| *last != Entry::Separator)
        {
            self.menu.push(Entry::Separator);
        }
    }

    fn share(&mut self, kind: ShareKind) {
        let shares = self.target.shares();
        if !shares.contains(&kind) {
            return;
        }
        let title = if shares.len() == 1 {
            "Share…"
        } else {
            kind.title()
        };
        let share = self.target.share_value(kind);
        self.push(item(title, Act::Command(MenuCommand::Share(share))));
    }

    fn link_items(&mut self) {
        let page = self.target.opener_page();
        let page = page.as_deref();
        let link = &self.target.link;
        self.push(open(
            "Open Link in New Tab",
            link,
            OpenMode::Background,
            page,
        ));
        self.push(open("Open Link in Split View", link, OpenMode::Split, page));
        self.push(Entry::Submenu {
            title: "Open Link in",
            children: vec![
                open("New Window", link, OpenMode::Window, page),
                open("Incognito Window", link, OpenMode::Incognito, page),
            ],
        });
        self.separate();
        let save = self.take("DownloadLinkedFile", Some("Save Link As…"));
        self.add(save);
        self.push(copy_address("Copy Link Address", link));
        self.share(ShareKind::Link);
    }

    fn image_items(&mut self) {
        let page = self.target.opener_page();
        let page = page.as_deref();
        let image = &self.target.image;
        self.push(open(
            "Open Image in New Tab",
            image,
            OpenMode::Background,
            page,
        ));
        let save = self.take("DownloadImage", Some("Save Image As…"));
        self.add(save);
        let copy = self.take("CopyImage", Some("Copy Image"));
        self.add(copy);
        self.push(copy_address("Copy Image Address", image));
        self.share(ShareKind::Image);
    }

    fn media_items(&mut self, kind: MediaKind) {
        let page = self.target.opener_page();
        let page = page.as_deref();
        let media = &self.target.media;
        let video = kind == MediaKind::Video;
        let noun = if video { "Video" } else { "Audio" };
        self.push(Entry::Item {
            title: "Loop".into(),
            act: Act::Page(PageAction::ToggleLoop),
            enabled: true,
            checked: Some(self.target.media_loops == Some(true)),
        });
        self.push(Entry::Item {
            title: "Show All Controls".into(),
            act: Act::Page(PageAction::ToggleControls),
            enabled: true,
            checked: Some(self.target.media_shows_controls == Some(true)),
        });
        self.separate();
        self.push(open(
            &format!("Open {noun} in New Tab"),
            media,
            OpenMode::Background,
            page,
        ));
        if video {
            self.push(item(
                "Save Video Frame As…",
                Act::Page(PageAction::SaveVideoFrame),
            ));
        }
        let save = self.take(
            "DownloadMedia",
            Some(if video {
                "Save Video As…"
            } else {
                "Save Audio As…"
            }),
        );
        self.add(save);
        if video {
            self.push(item(
                "Copy Video Frame",
                Act::Page(PageAction::CopyVideoFrame),
            ));
        }
        self.push(copy_address(&format!("Copy {noun} Address"), media));
        if video {
            let pip = self.take("TogglePictureInPicture", Some("Picture in Picture"));
            self.add(pip);
        }
        self.share(if video {
            ShareKind::Video
        } else {
            ShareKind::Audio
        });
    }

    fn selection_items(&mut self) {
        if self.target.link.is_none() {
            let look = self.take("LookUp", None);
            self.add(look);
            let translate = self.take("Translate", None);
            self.add(translate);
            self.separate();
        }
        let copy = self.take("Copy", Some("Copy"));
        self.add(copy);
        let highlight = self
            .take("CopyLinkWithHighlight", Some("Copy Link to Highlight"))
            .unwrap_or_else(|| Entry::Item {
                title: "Copy Link to Highlight".into(),
                act: Act::Nothing,
                enabled: false,
                checked: None,
            });
        self.push(highlight);
        let engine = if self.target.search_engine.is_empty() {
            "the Web".to_owned()
        } else {
            self.target.search_engine.clone()
        };
        let title = format!(
            "Search {engine} for \u{201c}{}\u{201d}",
            selection_label(&self.target.selection)
        );
        self.push(item(
            title,
            Act::Search {
                text: self.target.selection.clone(),
                engine: self.target.search_engine_id.clone(),
            },
        ));
        self.push(item("Print…", Act::Page(PageAction::Print)));
        self.share(ShareKind::Text);
    }

    fn editable_items(&mut self) {
        let look = self.take("LookUp", None);
        self.add(look);
        let translate = self.take("Translate", None);
        self.add(translate);
        self.separate();
        self.push(responder(
            "Emoji & Symbols",
            c"orderFrontCharacterPalette:",
            true,
        ));
        self.separate();
        self.push(responder("Undo", c"undo:", self.target.can_undo));
        self.push(responder("Redo", c"redo:", self.target.can_redo));
        self.separate();
        let selected = !self.target.selection.is_empty()
            || self
                .target
                .native_enabled
                .iter()
                .any(|id| id == "Cut" || id == "Copy");
        let pasteable = self.target.pasteable;
        self.push(responder("Cut", c"cut:", selected));
        self.push(responder("Copy", c"copy:", selected));
        let paste = match self.take("Paste", Some("Paste")) {
            Some(Entry::Native { id, title, .. }) => Entry::Native {
                id,
                title,
                enabled: Some(pasteable),
            },
            _ => responder("Paste", c"paste:", pasteable),
        };
        self.push(paste);
        self.push(responder(
            "Paste and Match Style",
            c"pasteAsPlainText:",
            pasteable,
        ));
        self.push(responder("Select All", c"selectAll:", true));
        self.separate();
        self.push(item("Print…", Act::Page(PageAction::Print)));
        self.separate();
        self.push(Entry::Submenu {
            title: "Writing Direction",
            children: vec![
                responder("Default", c"makeBaseWritingDirectionNatural:", true),
                responder(
                    "Left to Right",
                    c"makeBaseWritingDirectionLeftToRight:",
                    true,
                ),
                responder(
                    "Right to Left",
                    c"makeBaseWritingDirectionRightToLeft:",
                    true,
                ),
            ],
        });
    }

    fn page_items(&mut self) {
        self.push(Entry::Item {
            title: "Back".into(),
            act: Act::Command(MenuCommand::Back),
            enabled: self.target.can_go_back,
            checked: None,
        });
        self.push(Entry::Item {
            title: "Forward".into(),
            act: Act::Command(MenuCommand::Forward),
            enabled: self.target.can_go_forward,
            checked: None,
        });
        self.push(item("Reload", Act::Command(MenuCommand::Reload)));
        self.separate();
        self.push(Entry::Item {
            title: "Save As…".into(),
            act: Act::Command(MenuCommand::SavePage),
            enabled: self
                .target
                .page
                .as_deref()
                .is_some_and(super::page_file::saves_page),
            checked: None,
        });
        self.push(item("Print…", Act::Page(PageAction::Print)));
        self.share(ShareKind::Page);
    }
}

pub fn build(target: &Target) -> Vec<Entry> {
    let mut b = Builder {
        target,
        native: target.native.clone(),
        menu: Vec::new(),
    };
    if target.editable {
        b.editable_items();
    } else {
        if target.link.is_some() {
            b.link_items();
        }
        if target.image.is_some() {
            b.separate();
            b.image_items();
        }
        if let Some(kind) = target.media_kind {
            b.separate();
            b.media_items(kind);
        }
        if !target.selection.is_empty() {
            b.separate();
            b.selection_items();
        }
        if target.is_plain_page() {
            b.page_items();
        }
    }
    b.separate();
    if !target.editable && target.is_plain_page() {
        b.push(Entry::Item {
            title: "View Page Source".into(),
            act: Act::Command(MenuCommand::ViewSource),
            enabled: target
                .page
                .as_deref()
                .is_some_and(crate::history_sync::is_web_page_url),
            checked: None,
        });
    }
    let inspect = b
        .take("InspectElement", Some("Inspect"))
        .unwrap_or_else(|| item("Inspect", Act::Command(MenuCommand::Inspect)));
    b.push(inspect);
    if !target.selection.is_empty()
        && let Some(speech) = b.take("SpeechMenu", Some("Speech"))
    {
        b.separate();
        b.push(speech);
    }
    while b.menu.last() == Some(&Entry::Separator) {
        b.menu.pop();
    }
    b.menu
}

pub fn titles(entries: &[Entry]) -> String {
    entries
        .iter()
        .filter(|e| **e != Entry::Separator)
        .map(Entry::title)
        .collect::<Vec<_>>()
        .join(" | ")
}

pub const SELECTION_SCRIPT: &str = "(() => { const a = document.activeElement; if (a && (a.localName === 'input' || a.localName === 'textarea')) { try { return a.value.substring(a.selectionStart, a.selectionEnd); } catch (e) { return ''; } } return String(getSelection()); })()";

pub const FIND_MEDIA: &str = "const at = document.elementFromPoint(x, y)?.closest(\"video, audio\"); const all = Array.from(document.querySelectorAll(\"video, audio\")); const named = (m) => !!src && (m.currentSrc === src || m.src === src); const m = (at && (!src || named(at)) ? at : null) || all.find(named) || (!src && all.length === 1 ? all[0] : null); if (!m) return null; ";

pub const MEDIA_FLAGS: &str = "return [m.loop, m.controls];";
pub const TOGGLE_LOOP: &str = "m.loop = !m.loop; return m.loop;";
pub const TOGGLE_CONTROLS: &str = "m.controls = !m.controls; return m.controls;";
pub const FRAME_CAPTURE: &str = "if (!m.videoWidth || !m.videoHeight) return null; const c = document.createElement('canvas'); c.width = m.videoWidth; c.height = m.videoHeight; const g = c.getContext('2d'); if (!g) return null; try { g.drawImage(m, 0, 0); return c.toDataURL('image/png'); } catch (e) { return null; }";

pub fn media_script(point: (f64, f64), src: &str, body: &str) -> String {
    let coordinate = |v: f64| if v.is_finite() { v } else { 0.0 };
    format!(
        "const x = {}, y = {}, src = {}; {FIND_MEDIA}{body}",
        coordinate(point.0),
        coordinate(point.1),
        Value::String(src.to_owned())
    )
}

pub fn frame_file_name(media: &str) -> String {
    let stem = crate::context_menu_share::file_stem(Some(media))
        .unwrap_or_else(|| "Video Frame".to_owned());
    format!("{stem}.png")
}

pub fn png_of_data_url(url: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    let data = url.strip_prefix("data:image/png;base64,")?;
    base64::engine::general_purpose::STANDARD
        .decode(data)
        .ok()
        .filter(|bytes| !bytes.is_empty())
}

pub(crate) fn finish_video_frame_capture(
    data_url: Option<&str>,
    on_frame: impl FnOnce(Vec<u8>),
    on_unavailable: impl FnOnce(),
) -> bool {
    if let Some(bytes) = data_url.and_then(png_of_data_url) {
        on_frame(bytes);
        true
    } else {
        ardia_telemetry::counts::count("webkit_video_frame_save_failures");
        log::info!("[webkit] video frame unavailable for save");
        on_unavailable();
        false
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SaveFrameOutcome {
    Canceled,
    Saved,
    Failed,
}

pub(crate) fn finish_video_frame_save<T, E>(
    confirmed_target: Option<T>,
    write: impl FnOnce(&T) -> Result<(), E>,
    on_saved: impl FnOnce(&T),
    on_failed: impl FnOnce(E),
) -> SaveFrameOutcome {
    let Some(target) = confirmed_target else {
        return SaveFrameOutcome::Canceled;
    };
    match write(&target) {
        Ok(()) => {
            ardia_telemetry::counts::count("webkit_video_frames_saved");
            on_saved(&target);
            SaveFrameOutcome::Saved
        }
        Err(error) => {
            ardia_telemetry::counts::count("webkit_video_frame_save_failures");
            log::info!("[webkit] video frame not saved");
            on_failed(error);
            SaveFrameOutcome::Failed
        }
    }
}

pub fn pick_label(pick: &str) -> Option<&str> {
    let label = pick.trim().split('\t').next()?.trim();
    (!label.is_empty()).then_some(label)
}

impl crate::coordinator::AppCoordinator {
    pub(crate) fn on_webkit_menu(&self, listed: &ardia_state::tabs::Tab, command: MenuCommand) {
        use ardia_state::actions::Action;
        use ardia_state::windows::ToastKind;
        use ardia_ui::host::UiHost;
        if !matches!(command, MenuCommand::VideoFrameSaveFailed(_)) {
            ardia_telemetry::counts::count("webkit_context_menu_items_used");
        }
        let window = listed.window_id.clone();
        let tab = listed.id.clone();
        let (url, mode) = match command {
            MenuCommand::Open { url, place } => (url, place),
            MenuCommand::Search { text, engine, mode } => {
                let state = self.store().snapshot();
                let named = if engine.is_empty() {
                    Some(state.default_search_engine())
                } else {
                    state.search_engines().into_iter().find(|e| e.id == engine)
                };
                let Some(named) = named else {
                    log::debug!("a WebKit menu search named an engine that's gone");
                    return;
                };
                (named.search_url(&text), mode)
            }
            MenuCommand::Share(share) => {
                self.share_from_tab_menu(&tab, &share);
                return;
            }
            MenuCommand::Back => {
                self.go_back(tab);
                return;
            }
            MenuCommand::Forward => {
                self.go_forward(tab);
                return;
            }
            MenuCommand::Reload => {
                self.reload(tab, false);
                return;
            }
            MenuCommand::SavePage => {
                self.run_webkit_menu_page_command(&tab, ardia_ui::PageCommand::SavePage);
                return;
            }
            MenuCommand::ViewSource => {
                self.run_webkit_menu_page_command(&tab, ardia_ui::PageCommand::ViewSource);
                return;
            }
            MenuCommand::Inspect => {
                let _ = crate::app_commands::show_web_inspector(
                    &tab,
                    super::page_file::InspectorPanel::Inspect,
                );
                return;
            }
            MenuCommand::VideoFrameSaveFailed(failure) => {
                let toast = ardia_ui::popovers::toast::toast(
                    failure.message(),
                    ToastKind::Error,
                    None,
                    ardia_state::store::now_ms(),
                );
                self.dispatch_quietly(Action::PushToast { window, toast });
                self.mark_dirty();
                return;
            }
        };
        if mode == OpenMode::Split
            && !self
                .store()
                .snapshot()
                .active_tab(window.as_str())
                .is_some_and(|active| active.id == tab)
        {
            self.dispatch_quietly(Action::ActivateTab { tab });
        }
        if let Some(me) = self.weak().upgrade() {
            let host: std::sync::Arc<dyn UiHost> = me;
            ardia_ui::pages::bookmarks::open::open_url(&host, &window, &url, mode);
        }
        self.mark_dirty();
    }

    fn run_webkit_menu_page_command(
        &self,
        tab: &ardia_state::TabId,
        command: ardia_ui::PageCommand,
    ) {
        if let Err(problem) = self.run_page_command(tab, command) {
            log::debug!("a WebKit menu page command didn't run: {problem}");
        }
    }
}

#[cfg(target_os = "macos")]
pub(crate) mod mac {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::ffi::CStr;
    use std::rc::Rc;

    use block2::RcBlock;
    use objc2::Message;
    use objc2::rc::{Retained, Weak};
    use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, Sel};
    use objc2::{
        DefinedClass, MainThreadMarker, MainThreadOnly, class, define_class, msg_send, sel,
    };
    use objc2_app_kit::{NSControlStateValueOff, NSControlStateValueOn, NSMenu, NSMenuItem};
    use objc2_foundation::{NSData, NSError, NSPoint, NSRect, NSString};
    use objc2_web_kit::{WKContentWorld, WKFrameInfo, WKWebView};
    use serde_json::{Value, json};

    use super::{
        Act, Entry, MediaKind, MenuCommand, OpenMode, PageAction, Target, VideoFrameFailure, build,
        finish_video_frame_capture, finish_video_frame_save, frame_file_name, media_script,
        opens_from_page, pick_label, png_of_data_url, test_file, titles,
    };
    use crate::webkit::answer::Answer;

    const NATIVE_PREFIX: &str = "WKMenuItemIdentifier";
    const SHIFT_KEY: usize = 1 << 17;
    const OPTION_KEY: usize = 1 << 19;
    const COMMAND_KEY: usize = 1 << 20;

    pub(crate) type Emit = Rc<dyn Fn(MenuCommand)>;
    type Reply = Answer<Option<Retained<NSMenu>>>;

    pub struct ActionIvars {
        run: Box<dyn Fn()>,
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "ArdiaGpuiWebKitMenuAction"]
        #[ivars = ActionIvars]
        pub struct MenuAction;

        unsafe impl NSObjectProtocol for MenuAction {}

        impl MenuAction {
            #[unsafe(method(activate:))]
            fn activate(&self, _sender: Option<&AnyObject>) {
                (self.ivars().run)();
            }
        }
    );

    impl MenuAction {
        fn make(mtm: MainThreadMarker, run: Box<dyn Fn()>) -> Retained<Self> {
            let this = Self::alloc(mtm).set_ivars(ActionIvars { run });
            unsafe { msg_send![super(this), init] }
        }
    }

    struct Ctx {
        mtm: MainThreadMarker,
        emit: Emit,
        web: Weak<WKWebView>,
        frame: Option<Retained<WKFrameInfo>>,
        page: Option<String>,
        media: String,
        media_point: (f64, f64),
    }

    fn value(object: &AnyObject, name: &CStr) -> Option<Retained<AnyObject>> {
        let responds: bool = unsafe { msg_send![object, respondsToSelector: Sel::register(name)] };
        if !responds {
            return None;
        }
        let key = NSString::from_str(name.to_str().ok()?);
        unsafe { msg_send![object, valueForKey: &*key] }
    }

    fn url_text(object: &AnyObject, name: &CStr) -> Option<String> {
        let url = value(object, name)?;
        let text: Option<Retained<NSString>> = unsafe { msg_send![&*url, absoluteString] };
        text.map(|t| t.to_string()).filter(|t| !t.is_empty())
    }

    fn text(object: &AnyObject, name: &CStr) -> String {
        value(object, name)
            .and_then(|v| v.downcast::<NSString>().ok())
            .map(|t| t.to_string())
            .unwrap_or_default()
    }

    fn integer(object: &AnyObject, name: &CStr) -> isize {
        value(object, name).map_or(0, |n| unsafe { msg_send![&*n, integerValue] })
    }

    fn flag(object: &AnyObject, name: &CStr) -> bool {
        value(object, name).is_some_and(|n| unsafe { msg_send![&*n, boolValue] })
    }

    fn rect(object: &AnyObject, name: &CStr) -> Option<NSRect> {
        value(object, name).map(|v| unsafe { msg_send![&*v, rectValue] })
    }

    fn native_id(item: &NSMenuItem) -> Option<String> {
        let id: Option<Retained<NSString>> = unsafe { msg_send![item, identifier] };
        id?.to_string()
            .strip_prefix(NATIVE_PREFIX)
            .map(str::to_owned)
    }

    fn take_natives(menu: &NSMenu) -> HashMap<String, Retained<NSMenuItem>> {
        let found = menu
            .itemArray()
            .iter()
            .filter_map(|item| Some((native_id(&item)?, item)))
            .collect();
        menu.removeAllItems();
        found
    }

    fn background() -> bool {
        std::env::var("ARDIA_BACKGROUND").is_ok_and(|v| !v.is_empty() && v != "0")
    }

    fn held_open_mode() -> OpenMode {
        let flags: usize = unsafe {
            let app: Option<Retained<AnyObject>> =
                msg_send![class!(NSApplication), sharedApplication];
            let event: Option<Retained<AnyObject>> =
                app.and_then(|app| msg_send![&*app, currentEvent]);
            event.map_or(0, |event| msg_send![&*event, modifierFlags])
        };
        ardia_ui::site::selection_open_mode(
            flags & COMMAND_KEY != 0,
            flags & SHIFT_KEY != 0,
            flags & OPTION_KEY != 0,
        )
    }

    fn general_pasteboard() -> Option<Retained<AnyObject>> {
        unsafe { msg_send![class!(NSPasteboard), generalPasteboard] }
    }

    fn pasteable() -> bool {
        let Some(board) = general_pasteboard() else {
            return false;
        };
        let kinds: Vec<Retained<NSString>> = [
            "public.utf8-plain-text",
            "public.rtf",
            "public.html",
            "public.url",
            "public.file-url",
            "public.tiff",
            "public.png",
        ]
        .iter()
        .map(|kind| NSString::from_str(kind))
        .collect();
        let refs: Vec<&NSString> = kinds.iter().map(|k| &**k).collect();
        let list = objc2_foundation::NSArray::from_slice(&refs);
        let found: Option<Retained<NSString>> =
            unsafe { msg_send![&*board, availableTypeFromArray: &*list] };
        found.is_some()
    }

    fn copy_address(url: &str) {
        let Some(copy) = crate::webkit::link_menu::link_copy(url) else {
            return;
        };
        if crate::webkit::link_menu::mac::write_text(&copy.url) {
            crate::webkit::link_menu::note_copied(&copy);
        }
    }

    fn write_png(bytes: &[u8]) {
        let Some(board) = general_pasteboard() else {
            return;
        };
        let data = NSData::with_bytes(bytes);
        let kind = NSString::from_str("public.png");
        unsafe {
            let _: isize = msg_send![&*board, clearContents];
            let _: bool = msg_send![&*board, setData: &*data, forType: &*kind];
        }
    }

    fn run_media(ctx: &Ctx, body: &str, done: impl Fn(Option<Retained<AnyObject>>) + 'static) {
        let Some(web) = ctx.web.load() else {
            return done(None);
        };
        let script = NSString::from_str(&media_script(ctx.media_point, &ctx.media, body));
        let world = unsafe { WKContentWorld::defaultClientWorld(ctx.mtm) };
        let carried = crate::counted::carried();
        let block = RcBlock::new(move |result: *mut AnyObject, _error: *mut NSError| {
            let _counting = carried.enter();
            done(unsafe { Retained::retain(result) });
        });
        unsafe {
            web.callAsyncJavaScript_arguments_inFrame_inContentWorld_completionHandler(
                &script,
                None,
                ctx.frame.as_deref(),
                &world,
                Some(&block),
            );
        }
    }

    pub(super) fn captured_data_url(value: Option<Retained<AnyObject>>) -> Option<String> {
        value
            .and_then(|v| v.downcast::<NSString>().ok())
            .map(|v| v.to_string())
    }

    fn save_frame(
        web: Option<Retained<WKWebView>>,
        name: &str,
        bytes: &[u8],
        page: Option<&str>,
        emit: Emit,
    ) {
        if background() {
            log::info!(
                "[webkit] save panel (background mode, not shown): {name}, {} bytes",
                bytes.len()
            );
            return;
        }
        let Some(web) = web else {
            return;
        };
        let window: Option<Retained<AnyObject>> = unsafe { msg_send![&*web, window] };
        let Some(window) = window else {
            return;
        };
        let private = unsafe {
            let configuration: Retained<AnyObject> = msg_send![&*web, configuration];
            let store: Retained<AnyObject> = msg_send![&*configuration, websiteDataStore];
            let persistent: bool = msg_send![&*store, isPersistent];
            !persistent
        };
        let source = page.unwrap_or_default().to_owned();
        let data = NSData::with_bytes(bytes);
        unsafe {
            let panel: Retained<AnyObject> = msg_send![class!(NSSavePanel), savePanel];
            let _: () = msg_send![&*panel, setNameFieldStringValue: &*NSString::from_str(name)];
            if let Some(png) = objc2_uniform_type_identifiers::UTType::typeWithIdentifier(
                &NSString::from_str("public.png"),
            ) {
                let types = objc2_foundation::NSArray::from_retained_slice(&[png]);
                let _: () = msg_send![&*panel, setAllowedContentTypes: &*types];
            }
            let keep = panel.clone();
            let sheet_window = window.clone();
            let carried = crate::counted::carried();
            let block = RcBlock::new(move |response: isize| {
                let _counting = carried.enter();
                let target = if response == 1 {
                    let url: Option<Retained<objc2_foundation::NSURL>> = msg_send![&*keep, URL];
                    url
                } else {
                    None
                };
                finish_video_frame_save(
                    target,
                    |url| {
                        let mut error: *mut NSError = std::ptr::null_mut();
                        let written: bool = msg_send![
                            &*data,
                            writeToURL: &**url,
                            options: 1usize,
                            error: std::ptr::addr_of_mut!(error)
                        ];
                        if written {
                            Ok(())
                        } else {
                            Err(Retained::retain(error))
                        }
                    },
                    |url| {
                        if let Some(path) = url.path() {
                            crate::webkit::downloads::mark_downloaded(
                                std::path::Path::new(&path.to_string()),
                                &source,
                                None,
                                private,
                            );
                        }
                    },
                    |error| {
                        if let Some(error) = error {
                            let _: bool = msg_send![&*sheet_window, presentError: &*error];
                        } else {
                            emit(MenuCommand::VideoFrameSaveFailed(
                                VideoFrameFailure::WriteFailed,
                            ));
                        }
                    },
                );
            });
            let _: () = msg_send![
                &*panel,
                beginSheetModalForWindow: &*window,
                completionHandler: &*block
            ];
        }
    }
    fn page_action(ctx: &Ctx, action: PageAction) {
        match action {
            PageAction::ToggleLoop => run_media(ctx, super::TOGGLE_LOOP, |_| {}),
            PageAction::ToggleControls => run_media(ctx, super::TOGGLE_CONTROLS, |_| {}),
            PageAction::CopyVideoFrame => run_media(ctx, super::FRAME_CAPTURE, |value| {
                let url = captured_data_url(value);
                if let Some(bytes) = url.as_deref().and_then(png_of_data_url) {
                    write_png(&bytes);
                }
            }),
            PageAction::SaveVideoFrame => {
                let web = ctx.web.clone();
                let page = ctx.page.clone();
                let emit = Rc::clone(&ctx.emit);
                let name = frame_file_name(&ctx.media);
                run_media(ctx, super::FRAME_CAPTURE, move |value| {
                    let url = captured_data_url(value);
                    finish_video_frame_capture(
                        url.as_deref(),
                        |bytes| {
                            save_frame(
                                web.load(),
                                &name,
                                &bytes,
                                page.as_deref(),
                                Rc::clone(&emit),
                            );
                        },
                        || {
                            emit(MenuCommand::VideoFrameSaveFailed(
                                VideoFrameFailure::Unavailable,
                            ));
                        },
                    );
                })
            }
            PageAction::Print => {
                if let Some(web) = ctx.web.load() {
                    crate::webkit::page_file::print_web(&web);
                }
            }
        }
    }

    fn run_of(ctx: &Rc<Ctx>, act: &Act) -> Box<dyn Fn()> {
        let ctx = Rc::clone(ctx);
        match act.clone() {
            Act::Command(command) => Box::new(move || {
                if let MenuCommand::Open { url, .. } = &command
                    && !opens_from_page(url, ctx.page.as_deref())
                {
                    return;
                }
                (ctx.emit)(command.clone());
            }),
            Act::Search { text, engine } => Box::new(move || {
                (ctx.emit)(MenuCommand::Search {
                    text: text.clone(),
                    engine: engine.clone(),
                    mode: held_open_mode(),
                });
            }),
            Act::CopyAddress(url) => Box::new(move || {
                ardia_telemetry::counts::count("webkit_context_menu_items_used");
                copy_address(&url);
            }),
            Act::Page(action) => Box::new(move || {
                ardia_telemetry::counts::count("webkit_context_menu_items_used");
                page_action(&ctx, action);
            }),
            Act::Nothing => Box::new(|| {}),
        }
    }

    fn titled(mtm: MainThreadMarker, title: &str) -> Retained<NSMenuItem> {
        unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &NSString::from_str(title),
                None,
                &NSString::from_str(""),
            )
        }
    }

    fn to_menu(
        ctx: &Rc<Ctx>,
        title: &str,
        entries: &[Entry],
        natives: &mut HashMap<String, Retained<NSMenuItem>>,
    ) -> Retained<NSMenu> {
        let mtm = ctx.mtm;
        let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(title));
        menu.setAutoenablesItems(false);
        for entry in entries {
            let item = match entry {
                Entry::Separator => NSMenuItem::separatorItem(mtm),
                Entry::Item {
                    title,
                    act,
                    enabled,
                    checked,
                } => {
                    let item = titled(mtm, title);
                    if *enabled {
                        let action = MenuAction::make(mtm, run_of(ctx, act));
                        let object: &AnyObject = &action;
                        unsafe {
                            item.setTarget(Some(object));
                            item.setAction(Some(sel!(activate:)));
                            item.setRepresentedObject(Some(object));
                        }
                    }
                    item.setEnabled(*enabled);
                    if let Some(on) = checked {
                        item.setState(if *on {
                            NSControlStateValueOn
                        } else {
                            NSControlStateValueOff
                        });
                    }
                    item
                }
                Entry::Native { id, title, enabled } => {
                    let Some(item) = natives.remove(*id) else {
                        continue;
                    };
                    if let Some(title) = title {
                        item.setTitle(&NSString::from_str(title));
                    }
                    if let Some(on) = enabled {
                        item.setEnabled(*on);
                    }
                    item
                }
                Entry::Responder {
                    title,
                    selector,
                    enabled,
                } => {
                    let item = titled(mtm, title);
                    unsafe { item.setAction(Some(Sel::register(selector))) };
                    item.setEnabled(*enabled);
                    item
                }
                Entry::Submenu { title, children } => {
                    let item = titled(mtm, title);
                    let submenu = to_menu(ctx, title, children, natives);
                    item.setSubmenu(Some(&submenu));
                    item
                }
            };
            menu.addItem(&item);
        }
        menu
    }

    fn describe(menu: &NSMenu) -> Vec<Value> {
        menu.itemArray()
            .iter()
            .map(|item| {
                let separator = item.isSeparatorItem();
                let submenu = item.submenu();
                let mut entry = json!({
                    "id": item.tag(),
                    "label": if separator { String::new() } else { item.title().to_string() },
                    "enabled": separator || item.isEnabled(),
                    "type": if separator { 4 } else if submenu.is_some() { 5 } else { 1 },
                    "visible": !item.isHidden(),
                });
                if let Some(submenu) = submenu {
                    entry["submenu"] = Value::Array(describe(&submenu));
                }
                entry
            })
            .collect()
    }

    fn find(menu: &NSMenu, label: &str) -> Option<(Retained<NSMenu>, isize)> {
        for (index, item) in menu.itemArray().iter().enumerate() {
            if !item.isSeparatorItem() && item.title().to_string() == label {
                return item.isEnabled().then(|| (menu.retain(), index as isize));
            }
            if let Some(submenu) = item.submenu()
                && let Some(found) = find(&submenu, label)
            {
                return Some(found);
            }
        }
        None
    }

    fn dump_and_pick(file: &std::path::Path, target: &Target, menu: &NSMenu) -> Option<String> {
        let dump = json!({
            "url": target.page.clone().unwrap_or_default(),
            "link": target.link.clone().unwrap_or_default(),
            "items": describe(menu),
        });
        if let Ok(bytes) = serde_json::to_vec(&dump) {
            let staged = file.with_extension("json.tmp");
            if std::fs::write(&staged, bytes).is_ok() {
                let _ = std::fs::rename(&staged, file);
            }
        }
        let mut pick_name = file.as_os_str().to_owned();
        pick_name.push(".pick");
        let pick_file = std::path::PathBuf::from(pick_name);
        let pick = std::fs::read_to_string(&pick_file).ok();
        let _ = std::fs::remove_file(&pick_file);
        pick.as_deref().and_then(pick_label).map(str::to_owned)
    }

    fn finish(ctx: &Rc<Ctx>, proposed: &NSMenu, target: &Target, reply: Reply) {
        let entries = build(target);
        crate::webkit::telemetry::note_webkit_count("contextMenu");
        let mut natives = take_natives(proposed);
        let menu = to_menu(ctx, "", &entries, &mut natives);
        let empty = || Some(NSMenu::new(ctx.mtm));
        if let Some(file) = test_file() {
            let pick = dump_and_pick(&file, target, &menu);
            reply.give(empty());
            if let Some(label) = pick
                && let Some((owner, index)) = find(&menu, &label)
            {
                log::info!("[webkit] context menu pick: {label}");
                owner.performActionForItemAtIndex(index);
            }
            return;
        }
        if background() {
            log::info!("[webkit] context menu (not shown): {}", titles(&entries));
            reply.give(empty());
            return;
        }
        reply.give(Some(menu));
    }

    fn is_kind(object: &AnyObject, class: &objc2::runtime::AnyClass) -> bool {
        unsafe { msg_send![object, isKindOfClass: class] }
    }

    pub(super) fn media_flags(value: Option<&AnyObject>) -> Option<(bool, bool)> {
        let list = value.filter(|v| is_kind(v, class!(NSArray)))?;
        let count: usize = unsafe { msg_send![list, count] };
        if count != 2 {
            return None;
        }
        let flag = |at: usize| -> Option<bool> {
            let item: Option<Retained<AnyObject>> = unsafe { msg_send![list, objectAtIndex: at] };
            let item = item.filter(|n| is_kind(n, class!(NSNumber)))?;
            Some(unsafe { msg_send![&*item, boolValue] })
        };
        Some((flag(0)?, flag(1)?))
    }

    fn read_media(ctx: Rc<Ctx>, proposed: Retained<NSMenu>, target: Target, reply: Reply) {
        if target.media_kind.is_none() {
            return finish(&ctx, &proposed, &target, reply);
        }
        let slot = RefCell::new(Some((target, reply)));
        let again = Rc::clone(&ctx);
        run_media(&ctx, super::MEDIA_FLAGS, move |value| {
            let Some((mut target, reply)) = slot.borrow_mut().take() else {
                return;
            };
            if let Some((loops, controls)) = media_flags(value.as_deref()) {
                target.media_loops = Some(loops);
                target.media_shows_controls = Some(controls);
            }
            finish(&again, &proposed, &target, reply);
        });
    }

    fn read_selection(ctx: Rc<Ctx>, proposed: Retained<NSMenu>, target: Target, reply: Reply) {
        let web = ctx.web.load();
        let Some(web) = web.filter(|_| target.wants_selection()) else {
            return read_media(ctx, proposed, target, reply);
        };
        let slot = RefCell::new(Some((Rc::clone(&ctx), proposed, target, reply)));
        let carried = crate::counted::carried();
        let block = RcBlock::new(move |result: *mut AnyObject, _error: *mut NSError| {
            let _counting = carried.enter();
            let Some((ctx, proposed, mut target, reply)) = slot.borrow_mut().take() else {
                return;
            };
            if let Some(text) =
                unsafe { Retained::retain(result) }.and_then(|r| r.downcast::<NSString>().ok())
            {
                target.selection = text.to_string();
            }
            read_media(ctx, proposed, target, reply);
        });
        let world = unsafe { WKContentWorld::defaultClientWorld(ctx.mtm) };
        unsafe {
            web.evaluateJavaScript_inFrame_inContentWorld_completionHandler(
                &NSString::from_str(super::SELECTION_SCRIPT),
                ctx.frame.as_deref(),
                &world,
                Some(&block),
            );
        }
    }

    fn target_of(web: &WKWebView, proposed: &NSMenu, element: &AnyObject) -> (Target, (f64, f64)) {
        let engine = crate::webkit::notifications::coordinator()
            .map(|c| c.store().snapshot().default_search_engine());
        let hit = value(element, c"hitTestResult");
        let hit = hit.as_deref();
        let mut target = Target {
            search_engine: engine.as_ref().map(|e| e.name.clone()).unwrap_or_default(),
            search_engine_id: engine.map(|e| e.id).unwrap_or_default(),
            native: proposed
                .itemArray()
                .iter()
                .filter_map(|item| native_id(&item))
                .collect(),
            native_enabled: proposed
                .itemArray()
                .iter()
                .filter(|item| item.isEnabled())
                .filter_map(|item| native_id(&item))
                .collect(),
            ..Target::default()
        };
        if let Some(hit) = hit {
            target.link = url_text(hit, c"absoluteLinkURL");
            target.link_text = text(hit, c"linkLabel");
            target.image = url_text(hit, c"absoluteImageURL");
            let media = url_text(hit, c"absoluteMediaURL");
            let kind = integer(hit, c"elementType");
            if media.is_some() || kind != 0 {
                target.media = media;
                target.media_kind = Some(if kind == 1 {
                    MediaKind::Audio
                } else {
                    MediaKind::Video
                });
            }
            target.editable = flag(hit, c"isContentEditable");
            target.link_frame = value(hit, c"frameInfo")
                .and_then(|frame| value(&frame, c"request"))
                .and_then(|request| url_text(&request, c"URL"));
        }
        unsafe {
            target.page = web
                .URL()
                .and_then(|u| u.absoluteString())
                .map(|u| u.to_string());
            target.page_title = web.title().map(|t| t.to_string()).unwrap_or_default();
            target.can_go_back = web.canGoBack();
            target.can_go_forward = web.canGoForward();
            let undo: Option<Retained<AnyObject>> = msg_send![web, undoManager];
            if let Some(undo) = undo {
                target.can_undo = msg_send![&*undo, canUndo];
                target.can_redo = msg_send![&*undo, canRedo];
            }
        }
        if target.editable {
            target.pasteable = pasteable();
        }
        let window: Option<Retained<AnyObject>> = unsafe { msg_send![web, window] };
        let mut media_point = (0.0, 0.0);
        if let Some(window) = window {
            let in_window: NSPoint =
                unsafe { msg_send![&*window, mouseLocationOutsideOfEventStream] };
            target.point = (in_window.x, in_window.y);
            let boxed = hit.and_then(|hit| rect(hit, c"elementBoundingBox"));
            let in_view = match boxed {
                Some(b)
                    if target.media_kind.is_some() && b.size.width > 0.0 && b.size.height > 0.0 =>
                {
                    NSPoint::new(
                        b.origin.x + b.size.width / 2.0,
                        b.origin.y + b.size.height / 2.0,
                    )
                }
                _ => unsafe {
                    msg_send![web, convertPoint: in_window, fromView: Option::<&AnyObject>::None]
                },
            };
            let scale = unsafe { web.pageZoom() * web.magnification() }.max(0.01);
            media_point = (in_view.x / scale, in_view.y / scale);
        }
        (target, media_point)
    }

    pub(crate) fn present(
        web: &WKWebView,
        proposed: &NSMenu,
        element: &AnyObject,
        handler: &block2::DynBlock<dyn Fn(*mut AnyObject)>,
        emit: Emit,
        tab_can_go_back: bool,
    ) {
        let handler = handler.copy();
        let reply: Reply = Answer::new(
            Some(proposed.retain()),
            move |menu: Option<Retained<NSMenu>>| {
                let pointer = menu.as_ref().map_or(std::ptr::null_mut(), |m| {
                    Retained::as_ptr(m).cast_mut().cast::<AnyObject>()
                });
                handler.call((pointer,));
            },
        );
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let (mut target, media_point) = target_of(web, proposed, element);
        target.can_go_back |= tab_can_go_back;
        let frame = value(element, c"hitTestResult")
            .and_then(|hit| value(&hit, c"frameInfo"))
            .and_then(|frame| frame.downcast::<WKFrameInfo>().ok());
        let ctx = Rc::new(Ctx {
            mtm,
            emit,
            web: Weak::new(web),
            frame,
            page: target.page.clone(),
            media: target.media.clone().unwrap_or_default(),
            media_point,
        });
        read_selection(ctx, proposed.retain(), target, reply);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn titles_of(entries: &[Entry]) -> Vec<&str> {
        entries.iter().map(Entry::title).collect()
    }

    fn page() -> Target {
        Target {
            page: Some("https://example.com/a".into()),
            page_title: "Example".into(),
            search_engine: "Google".into(),
            native: vec![
                "DownloadLinkedFile".into(),
                "DownloadImage".into(),
                "CopyImage".into(),
                "InspectElement".into(),
            ],
            ..Target::default()
        }
    }

    #[test]
    fn a_link_gets_ardias_items_and_keeps_webkits_save_and_inspect() {
        let target = Target {
            link: Some("https://example.com/next".into()),
            link_text: "Next".into(),
            ..page()
        };
        let menu = build(&target);
        assert_eq!(
            titles_of(&menu),
            [
                "Open Link in New Tab",
                "Open Link in Split View",
                "Open Link in",
                "",
                "Save Link As…",
                "Copy Link Address",
                "Share…",
                "",
                "Inspect",
            ]
        );
        let Entry::Submenu { children, .. } = &menu[2] else {
            panic!("Open Link in is a submenu");
        };
        assert_eq!(titles_of(children), ["New Window", "Incognito Window"]);
        assert_eq!(
            menu[1],
            item(
                "Open Link in Split View",
                Act::Command(MenuCommand::Open {
                    url: "https://example.com/next".into(),
                    place: OpenMode::Split
                })
            )
        );
        let Entry::Item {
            act: Act::Command(MenuCommand::Share(share)),
            ..
        } = &menu[6]
        else {
            panic!("the share item shares the link");
        };
        assert_eq!(share["kind"], "link");
        assert_eq!(share["url"], "https://example.com/next");
        assert_eq!(share["title"], "Next");
    }

    #[test]
    fn a_linked_image_lists_both_and_names_each_share() {
        let target = Target {
            link: Some("https://example.com/next".into()),
            image: Some("https://example.com/a.png".into()),
            ..page()
        };
        let menu = titles_of(&build(&target)).join(" | ");
        assert_eq!(
            menu,
            "Open Link in New Tab | Open Link in Split View | Open Link in |  | Save Link As… | Copy Link Address | Share Link… |  | Open Image in New Tab | Save Image As… | Copy Image | Copy Image Address | Share Image… |  | Inspect"
        );
    }

    #[test]
    fn the_shared_hostile_inputs_give_a_plain_png_name_and_decode_only_png_data_urls() {
        for value in crate::control_ops::tests::shared_hostile_values() {
            let Some(text) = value.as_str() else {
                continue;
            };
            for media in [text.to_owned(), format!("https://v.example/{text}")] {
                let name = frame_file_name(&media);
                let stem = name.strip_suffix(".png").expect("a png name");
                assert!(!stem.is_empty(), "{media:?}");
                assert!(!stem.starts_with('.'), "{name:?}");
                assert!(stem.chars().count() <= 80, "{name:?}");
                assert!(
                    !stem
                        .chars()
                        .any(|c| c == '/' || c == '\\' || c == ':' || c.is_control()),
                    "{name:?}"
                );
            }
            if png_of_data_url(text).is_some() {
                assert!(text.starts_with("data:image/png;base64,"), "{text:?}");
            }
        }
        assert_eq!(
            frame_file_name("https://v.example/a/My%20Clip.mp4"),
            "My Clip.png"
        );
        assert_eq!(
            frame_file_name("blob:https://v.example/1234"),
            "Video Frame.png"
        );
        assert_eq!(
            png_of_data_url("data:image/png;base64,AAEC"),
            Some(vec![0, 1, 2])
        );
        assert_eq!(png_of_data_url("data:image/png;base64,"), None);
    }

    #[test]
    fn save_video_frame_reports_unavailable_capture_and_never_opens_save_sheet() {
        use ardia_state::windows::ToastKind;

        let _scope = crate::control_scope::ControlScope::isolated();
        let _telemetry = crate::telemetry::test_client::start_isolated(true);
        let consent = ardia_telemetry::consent_now();
        let taken = || ardia_telemetry::counts::take(consent.as_ref());
        let count_of = |counts: &serde_json::Map<String, Value>, name: &str| {
            counts.get(name).and_then(Value::as_u64).unwrap_or(0)
        };
        let (app, window) = menu_app("bb8-frame-fail");
        let listed = app
            .store()
            .snapshot()
            .active_tab(window.as_str())
            .expect("a tab")
            .as_ref()
            .clone();
        taken();

        for bad in [
            None,
            Some(""),
            Some("data:,"),
            Some("data:image/png;base64,"),
            Some("data:image/jpeg;base64,AAEC"),
            Some("data:image/png;base64,not*base64"),
        ] {
            let mut opened = false;
            let captured = finish_video_frame_capture(
                bad,
                |_| opened = true,
                || {
                    app.on_webkit_menu(
                        &listed,
                        MenuCommand::VideoFrameSaveFailed(VideoFrameFailure::Unavailable),
                    );
                },
            );
            assert!(!captured, "{bad:?}");
            assert!(!opened, "{bad:?} must not open the save sheet");
            let counts = taken();
            assert_eq!(
                count_of(&counts, "webkit_video_frame_save_failures"),
                1,
                "{bad:?}"
            );
            assert_eq!(count_of(&counts, "webkit_video_frames_saved"), 0, "{bad:?}");
            assert_eq!(
                count_of(&counts, "webkit_context_menu_items_used"),
                0,
                "{bad:?} must not double-count menu item usage"
            );
            let state = app.store().snapshot();
            let toast = state.windows[&window]
                .chrome
                .toasts
                .back()
                .expect("a failure toast");
            assert_eq!(toast.kind, ToastKind::Error, "{bad:?}");
            assert_eq!(toast.message, VIDEO_FRAME_UNAVAILABLE, "{bad:?}");
        }

        let toasts_before = app.store().snapshot().windows[&window].chrome.toasts.len();
        let mut received = None;
        let mut notified = false;
        assert!(finish_video_frame_capture(
            Some("data:image/png;base64,AAEC"),
            |bytes| received = Some(bytes),
            || notified = true,
        ));
        assert_eq!(received, Some(vec![0, 1, 2]));
        assert!(!notified);
        let counts = taken();
        assert_eq!(count_of(&counts, "webkit_video_frame_save_failures"), 0);
        assert_eq!(
            app.store().snapshot().windows[&window].chrome.toasts.len(),
            toasts_before
        );
    }

    #[test]
    fn video_frame_save_outcome_tracks_cancel_write_and_failure() {
        use ardia_state::windows::ToastKind;

        let _scope = crate::control_scope::ControlScope::isolated();
        let _telemetry = crate::telemetry::test_client::start_isolated(true);
        let consent = ardia_telemetry::consent_now();
        let taken = || ardia_telemetry::counts::take(consent.as_ref());
        let count_of = |counts: &serde_json::Map<String, Value>, name: &str| {
            counts.get(name).and_then(Value::as_u64).unwrap_or(0)
        };
        let (app, window) = menu_app("bb8-frame-save");
        let listed = app
            .store()
            .snapshot()
            .active_tab(window.as_str())
            .expect("a tab")
            .as_ref()
            .clone();
        taken();

        let mut wrote = false;
        let mut marked = None;
        let mut failed = false;
        let canceled = finish_video_frame_save::<std::path::PathBuf, std::io::Error>(
            None,
            |_| {
                wrote = true;
                Ok(())
            },
            |path| marked = Some(path.clone()),
            |_| failed = true,
        );
        assert_eq!(canceled, SaveFrameOutcome::Canceled);
        assert!(!wrote);
        assert!(marked.is_none());
        assert!(!failed);
        let counts = taken();
        assert_eq!(count_of(&counts, "webkit_video_frames_saved"), 0);
        assert_eq!(count_of(&counts, "webkit_video_frame_save_failures"), 0);

        let dir = tempfile::tempdir().expect("tempdir");
        let dest = dir.path().join("Clip.png");
        let png = vec![0x89, b'P', b'N', b'G'];
        let saved = finish_video_frame_save(
            Some(dest.clone()),
            |path| std::fs::write(path, &png),
            |path| marked = Some(path.clone()),
            |_| failed = true,
        );
        assert_eq!(saved, SaveFrameOutcome::Saved);
        assert_eq!(marked.as_ref(), Some(&dest));
        assert!(!failed);
        assert_eq!(std::fs::read(&dest).expect("written png"), png);
        let counts = taken();
        assert_eq!(count_of(&counts, "webkit_video_frames_saved"), 1);
        assert_eq!(count_of(&counts, "webkit_video_frame_save_failures"), 0);

        let missing_dir = dir.path().join("missing").join("Clip.png");
        marked = None;
        let write_failed = finish_video_frame_save(
            Some(missing_dir),
            |path| std::fs::write(path, &png),
            |path| marked = Some(path.clone()),
            |_| {
                failed = true;
                app.on_webkit_menu(
                    &listed,
                    MenuCommand::VideoFrameSaveFailed(VideoFrameFailure::WriteFailed),
                );
            },
        );
        assert_eq!(write_failed, SaveFrameOutcome::Failed);
        assert!(marked.is_none());
        assert!(failed);
        let counts = taken();
        assert_eq!(count_of(&counts, "webkit_video_frames_saved"), 0);
        assert_eq!(count_of(&counts, "webkit_video_frame_save_failures"), 1);
        assert_eq!(count_of(&counts, "webkit_context_menu_items_used"), 0);
        let state = app.store().snapshot();
        let toast = state.windows[&window]
            .chrome
            .toasts
            .back()
            .expect("a write failure toast");
        assert_eq!(toast.kind, ToastKind::Error);
        assert_eq!(toast.message, VIDEO_FRAME_WRITE_FAILED);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn captured_data_url_treats_null_and_non_strings_as_unavailable() {
        use objc2::rc::Retained;
        use objc2::runtime::AnyObject;
        use objc2_foundation::{NSNumber, NSString};

        let null: Retained<AnyObject> = unsafe { objc2::msg_send![objc2::class!(NSNull), null] };
        assert_eq!(super::mac::captured_data_url(Some(null)), None);
        assert_eq!(super::mac::captured_data_url(None), None);
        let number: Retained<AnyObject> =
            NSNumber::new_bool(false).into_super().into_super().into();
        assert_eq!(super::mac::captured_data_url(Some(number)), None);
        let text: Retained<AnyObject> = NSString::from_str("data:image/png;base64,AAEC")
            .into_super()
            .into();
        assert_eq!(
            super::mac::captured_data_url(Some(text)),
            Some("data:image/png;base64,AAEC".to_owned())
        );
        assert!(FRAME_CAPTURE.contains("!m.videoWidth || !m.videoHeight"));
        assert!(FRAME_CAPTURE.contains("try { g.drawImage(m, 0, 0); return c.toDataURL('image/png'); } catch (e) { return null; }"));
    }

    #[test]
    fn a_video_gets_the_media_items() {
        let target = Target {
            media: Some("https://example.com/v.mp4".into()),
            media_kind: Some(MediaKind::Video),
            media_loops: Some(true),
            native: vec![
                "DownloadMedia".into(),
                "TogglePictureInPicture".into(),
                "InspectElement".into(),
            ],
            ..page()
        };
        let menu = build(&target);
        assert_eq!(
            titles(&menu),
            "Loop | Show All Controls | Open Video in New Tab | Save Video Frame As… | Save Video As… | Copy Video Frame | Copy Video Address | Picture in Picture | Share… | Inspect"
        );
        assert!(matches!(
            menu[0],
            Entry::Item {
                checked: Some(true),
                ..
            }
        ));
        assert!(matches!(
            menu[1],
            Entry::Item {
                checked: Some(false),
                ..
            }
        ));
    }

    #[test]
    fn a_selection_offers_copy_search_and_the_highlight_link() {
        let target = Target {
            selection: "rust   ownership".into(),
            native: vec![
                "LookUp".into(),
                "Translate".into(),
                "Copy".into(),
                "CopyLinkWithHighlight".into(),
                "InspectElement".into(),
                "SpeechMenu".into(),
            ],
            ..page()
        };
        assert_eq!(
            titles(&build(&target)),
            "LookUp | Translate | Copy | Copy Link to Highlight | Search Google for \u{201c}rust ownership\u{201d} | Print… | Share… | Inspect | Speech"
        );
        let without = Target {
            native: Vec::new(),
            ..target
        };
        let menu = build(&without);
        assert!(menu.contains(&Entry::Item {
            title: "Copy Link to Highlight".into(),
            act: Act::Nothing,
            enabled: false,
            checked: None,
        }));
    }

    #[test]
    fn a_field_gets_the_editing_items() {
        let target = Target {
            editable: true,
            selection: "abc".into(),
            pasteable: true,
            can_undo: true,
            native: vec!["Paste".into()],
            ..page()
        };
        let menu = build(&target);
        assert_eq!(
            titles(&menu),
            "Emoji & Symbols | Undo | Redo | Cut | Copy | Paste | Paste and Match Style | Select All | Print… | Writing Direction | Inspect"
        );
        assert!(menu.contains(&responder("Redo", c"redo:", false)));
        assert!(menu.contains(&Entry::Native {
            id: "Paste",
            title: Some("Paste"),
            enabled: Some(true)
        }));
    }

    #[test]
    fn an_empty_spot_gets_navigation_print_and_share_page() {
        let target = Target {
            can_go_back: true,
            ..page()
        };
        let menu = build(&target);
        assert_eq!(
            titles(&menu),
            "Back | Forward | Reload | Save As… | Print… | Share… | View Page Source | Inspect"
        );
        assert!(matches!(&menu[1], Entry::Item { enabled: false, .. }));
        let local = Target {
            page: Some("file:///tmp/a.html".into()),
            ..page()
        };
        assert_eq!(
            titles(&build(&local)),
            "Back | Forward | Reload | Save As… | Print… | View Page Source | Inspect"
        );
        let uninspectable = Target {
            native: Vec::new(),
            ..page()
        };
        assert_eq!(
            build(&uninspectable).last(),
            Some(&item("Inspect", Act::Command(MenuCommand::Inspect)))
        );
    }

    #[test]
    fn only_page_safe_addresses_open_from_the_menu() {
        assert!(opens_from_page("https://a.com", None));
        assert!(opens_from_page("about:blank", None));
        assert!(!opens_from_page("about:config", None));
        assert!(!opens_from_page(
            "javascript:alert(1)",
            Some("https://a.com")
        ));
        assert!(!opens_from_page(
            "file:///etc/passwd",
            Some("https://a.com")
        ));
        assert!(opens_from_page(
            "file:///tmp/b.html",
            Some("file:///tmp/a.html")
        ));
    }

    #[test]
    fn a_field_whose_selection_the_page_cannot_read_keeps_cut_and_copy() {
        let target = Target {
            editable: true,
            selection: String::new(),
            native: vec!["Cut".into(), "Copy".into(), "Paste".into()],
            native_enabled: vec!["Cut".into(), "Copy".into(), "Paste".into()],
            ..page()
        };
        let menu = build(&target);
        assert!(menu.contains(&responder("Cut", c"cut:", true)));
        assert!(menu.contains(&responder("Copy", c"copy:", true)));
        let caret_only = Target {
            native_enabled: vec!["Paste".into()],
            ..target.clone()
        };
        let menu = build(&caret_only);
        assert!(
            menu.contains(&responder("Cut", c"cut:", false)),
            "WebKit's disabled Copy at a collapsed caret leaves Cut disabled"
        );
        assert!(menu.contains(&responder("Copy", c"copy:", false)));
        let nothing = Target {
            native: vec!["Paste".into()],
            native_enabled: vec!["Paste".into()],
            ..target
        };
        let menu = build(&nothing);
        assert!(menu.contains(&responder("Cut", c"cut:", false)));
        assert!(menu.contains(&responder("Copy", c"copy:", false)));
    }

    #[test]
    fn only_web_images_offer_share() {
        for image in [
            "data:image/png;base64,AAAA",
            "blob:https://a.com/1",
            "file:///tmp/a.png",
        ] {
            let target = Target {
                image: Some(image.into()),
                ..page()
            };
            assert!(target.shares().is_empty(), "{image}");
            assert!(!titles(&build(&target)).contains("Share"), "{image}");
        }
        let web = Target {
            image: Some("https://a.com/a.png".into()),
            ..page()
        };
        assert_eq!(web.shares(), vec![ShareKind::Image]);
    }

    fn menu_app(
        label: &str,
    ) -> (
        std::sync::Arc<crate::coordinator::AppCoordinator>,
        ardia_state::WindowId,
    ) {
        use std::sync::Arc;

        use ardia_engine::{BrowserEngine, MockBrowserEngine};
        use ardia_state::actions::Action;
        use ardia_state::ids::IdGen;
        use ardia_state::persistence::session::{LoadOptions, SessionData};
        use ardia_state::windows::WindowKind;

        let store = Arc::new(ardia_state::BrowserStore::in_memory(
            ardia_state::BrowserState::from_session(
                SessionData::fresh(LoadOptions::default()),
                1_795_000_000_000,
            ),
            IdGen::with_launch(label),
        ));
        let engine: Arc<dyn BrowserEngine> = Arc::new(MockBrowserEngine::started());
        let app = crate::coordinator::AppCoordinator::new(
            store,
            engine,
            crate::coordinator::CoordinatorConfig::default(),
        );
        app.dispatch_action(Action::OpenWindow {
            kind: WindowKind::Main,
            profile: None,
            url: Some("https://start.example/".into()),
            frame: None,
        })
        .expect("a window");
        let window = app
            .store()
            .snapshot()
            .window_order
            .first()
            .cloned()
            .expect("the window is listed");
        (app, window)
    }

    #[test]
    fn split_view_opens_beside_the_pane_that_was_right_clicked() {
        use ardia_state::actions::{Action, NewTab};
        use ardia_state::splits::SplitSide;

        let _scope = crate::control_scope::ControlScope::isolated();
        let _quiet = crate::telemetry::test_client::quiet_unless_counting();
        let search = MenuCommand::Search {
            text: "rust".into(),
            engine: String::new(),
            mode: OpenMode::Split,
        };
        let link = MenuCommand::Open {
            url: "https://linked.example/".into(),
            place: OpenMode::Split,
        };
        for (label, command) in [("bb8-split", link), ("bb8-split-search", search)] {
            let (app, window) = menu_app(label);
            let opened = match &command {
                MenuCommand::Search { text, .. } => app
                    .store()
                    .snapshot()
                    .default_search_engine()
                    .search_url(text),
                MenuCommand::Open { url, .. } => url.clone(),
                _ => unreachable!(),
            };
            let left = app
                .dispatch_action(Action::NewTab {
                    window: window.clone(),
                    tab: NewTab {
                        url: Some("https://left.example/".into()),
                        ..NewTab::default()
                    },
                })
                .expect("tab")
                .tab
                .expect("made");
            app.dispatch_action(Action::ActivateTab { tab: left.clone() })
                .expect("shown");
            app.dispatch_action(Action::OpenSplitPane {
                window: window.clone(),
                side: SplitSide::Right,
                url: Some("https://right.example/".into()),
            })
            .expect("split");
            let state = app.store().snapshot();
            let right = state
                .active_tab(window.as_str())
                .expect("right pane")
                .id
                .clone();
            assert_ne!(right, left, "the new right pane is the one shown");

            let listed = state.tab(left.as_str()).expect("left").as_ref().clone();
            app.on_webkit_menu(&listed, command);
            let state = app.store().snapshot();
            let split = state.split_of(left.as_str()).expect("still split");
            let order: Vec<String> = split
                .tab_ids()
                .iter()
                .map(|id| {
                    state
                        .tab(id.as_str())
                        .map(|t| t.url.clone())
                        .unwrap_or_default()
                })
                .collect();
            assert_eq!(
                order,
                [
                    "https://left.example/".to_owned(),
                    opened,
                    "https://right.example/".to_owned()
                ],
                "{label} opens right beside the pane whose page was right-clicked"
            );
        }
    }

    #[test]
    fn links_the_menu_cannot_open_get_disabled_open_items() {
        let target = Target {
            link: Some("mailto:someone@example.com".into()),
            ..page()
        };
        let menu = build(&target);
        let enabled = |title: &str| {
            fn find<'a>(entries: &'a [Entry], title: &str) -> Option<&'a Entry> {
                entries.iter().find_map(|e| match e {
                    Entry::Submenu { children, .. } => find(children, title),
                    e if e.title() == title => Some(e),
                    _ => None,
                })
            }
            match find(&menu, title) {
                Some(Entry::Item { enabled, .. }) => *enabled,
                other => panic!("{title}: {other:?}"),
            }
        };
        for title in [
            "Open Link in New Tab",
            "Open Link in Split View",
            "New Window",
            "Incognito Window",
        ] {
            assert!(!enabled(title), "{title} can't open a mailto: link");
        }
        assert!(enabled("Copy Link Address"));
    }

    #[test]
    fn a_known_media_source_never_falls_back_to_another_video() {
        assert!(FIND_MEDIA.contains("(!src && all.length === 1 ? all[0] : null)"));
        let script = media_script((1.0, 2.0), "https://a.com/v.mp4", TOGGLE_LOOP);
        assert!(script.starts_with("const x = 1, y = 2, src = \"https://a.com/v.mp4\";"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn media_flags_read_only_a_two_boolean_list() {
        use objc2::rc::Retained;
        use objc2::runtime::AnyObject;
        use objc2_foundation::{NSArray, NSNumber, NSString};

        let flags = |object: Option<&AnyObject>| super::mac::media_flags(object);
        let null: Retained<AnyObject> = unsafe { objc2::msg_send![objc2::class!(NSNull), null] };
        assert_eq!(flags(Some(&null)), None, "a vanished video answers NSNull");
        assert_eq!(flags(None), None);
        let text = NSString::from_str("x");
        assert_eq!(flags(Some(&text)), None);
        let pair =
            NSArray::from_retained_slice(&[NSNumber::new_bool(true), NSNumber::new_bool(false)]);
        assert_eq!(flags(Some(&pair)), Some((true, false)));
        let one = NSArray::from_retained_slice(&[NSNumber::new_bool(true)]);
        assert_eq!(flags(Some(&one)), None);
        let strings =
            NSArray::from_retained_slice(&[NSString::from_str("a"), NSString::from_str("b")]);
        assert_eq!(flags(Some(&strings)), None);
    }

    #[test]
    fn search_uses_the_engine_its_menu_item_named() {
        let _scope = crate::control_scope::ControlScope::isolated();
        let _quiet = crate::telemetry::test_client::quiet_unless_counting();
        let (app, window) = menu_app("bb8-search");
        let state = app.store().snapshot();
        let default = state.default_search_engine();
        let other = state
            .search_engines()
            .into_iter()
            .find(|e| e.id != default.id)
            .expect("a second built-in engine");
        let listed = state
            .active_tab(window.as_str())
            .expect("a tab")
            .as_ref()
            .clone();
        app.on_webkit_menu(
            &listed,
            MenuCommand::Search {
                text: "rust".into(),
                engine: other.id.clone(),
                mode: OpenMode::Foreground,
            },
        );
        let state = app.store().snapshot();
        let opened: Vec<String> = state.windows[&window]
            .tab_ids
            .iter()
            .filter_map(|id| state.tab(id.as_str()).map(|t| t.url.clone()))
            .collect();
        assert!(
            opened.contains(&other.search_url("rust")),
            "{opened:?} has {}",
            other.search_url("rust")
        );
        assert!(!opened.contains(&default.search_url("rust")));
    }

    #[test]
    fn a_search_whose_engine_is_gone_opens_nothing() {
        let _scope = crate::control_scope::ControlScope::isolated();
        let _quiet = crate::telemetry::test_client::quiet_unless_counting();
        let (app, window) = menu_app("bb8-search-gone");
        let state = app.store().snapshot();
        let tabs_before = state.windows[&window].tab_ids.len();
        let listed = state
            .active_tab(window.as_str())
            .expect("a tab")
            .as_ref()
            .clone();
        app.on_webkit_menu(
            &listed,
            MenuCommand::Search {
                text: "rust".into(),
                engine: "removed-engine".into(),
                mode: OpenMode::Foreground,
            },
        );
        assert_eq!(
            app.store().snapshot().windows[&window].tab_ids.len(),
            tabs_before,
            "no other provider gets the query"
        );
    }

    #[test]
    fn a_file_link_from_a_remote_frame_cannot_open_from_a_local_page() {
        let local = Target {
            page: Some("file:///tmp/top.html".into()),
            link: Some("file:///etc/hosts".into()),
            ..page()
        };
        let enabled = |target: &Target| {
            build(target).iter().any(|e| {
                matches!(e, Entry::Item { title, enabled: true, .. } if title == "Open Link in New Tab")
            })
        };
        assert!(enabled(&local), "a local page may open its own file links");
        let framed = Target {
            link_frame: Some("https://remote.example/frame.html".into()),
            ..local
        };
        assert!(
            !enabled(&framed),
            "a link inside a remote frame is judged by that frame, not the top page"
        );
    }
}
