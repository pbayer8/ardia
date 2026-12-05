use std::collections::{HashMap, HashSet, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::task::{Context, Poll};

use futures::Stream;
use futures::task::AtomicWaker;
use parking_lot::{Mutex, RwLock};
use serde_json::Value;
use smallvec::SmallVec;

use crate::types::*;

#[derive(Clone, Debug, PartialEq)]
pub enum EngineEvent {
    Started,
    WillShutDown,
    QuitCancelled,
    EventsDropped {
        count: u64,
        resync: bool,
    },
    PermissionRequested {
        tab: Option<EngineTabId>,
        request: PermissionRequest,
    },
    PermissionDismissed {
        request_id: String,
    },
    ExtensionSidePanel {
        tab: Option<EngineTabId>,
        panel: Value,
    },
    ExtensionActionPopup {
        tab: Option<EngineTabId>,
        popup: Value,
    },
    ExtensionActionShortcut {
        tab: Option<EngineTabId>,
        shortcut: Value,
    },
    ExtensionInstallPrompt {
        profile: Option<EngineProfileId>,
        tab: Option<EngineTabId>,
        prompt: ExtensionInstallPrompt,
    },
    ExtensionInstallFailed {
        tab: Option<EngineTabId>,
        message: String,
    },
    ExtensionFilesDropped {
        tab: Option<EngineTabId>,
        paths: Vec<String>,
    },
    DeviceChooser {
        tab: Option<EngineTabId>,
        chooser: DeviceChooser,
    },
    CastDialog {
        tab: Option<EngineTabId>,
        dialog: CastDialog,
    },
    CastRoutes {
        profile: Option<EngineProfileId>,
        routes: Vec<CastRoute>,
    },
    WindowCreatedByEngine {
        window: EngineWindowId,
        profile: Option<EngineProfileId>,
        kind: NewBrowserKind,
    },
    TabInserted {
        window: EngineWindowId,
        tab: EngineTabId,
        opener: Option<EngineTabId>,
        disposition: String,
    },
    TabRemoved {
        window: EngineWindowId,
        tab: EngineTabId,
    },
    TabActivated {
        window: EngineWindowId,
        tab: EngineTabId,
    },
    DevToolsChanged {
        window: EngineWindowId,
        tab: EngineTabId,
        open: bool,
    },
    FullscreenChanged {
        window: EngineWindowId,
        tab: EngineTabId,
        fullscreen: bool,
    },
    PasswordPrompt {
        window: EngineWindowId,
        tab: EngineTabId,
        prompt: PasswordPrompt,
    },
    AutofillPrompt {
        window: EngineWindowId,
        tab: EngineTabId,
        prompt: AutofillPrompt,
    },
    ShowRequested {
        window: EngineWindowId,
        active: bool,
    },
    WindowCloseCancelled {
        window: EngineWindowId,
    },
    WindowCanTakeTabs {
        window: EngineWindowId,
    },
    ConfirmCloseWithDownloads {
        window: EngineWindowId,
        count: i32,
        request: u64,
    },
    WindowClosed {
        window: EngineWindowId,
    },
    TitleChanged {
        tab: EngineTabId,
        title: String,
    },
    ShownTitleChanged {
        tab: EngineTabId,
        title: String,
        url: String,
    },
    UrlChanged {
        tab: EngineTabId,
        url: String,
    },
    LoadingChanged {
        tab: EngineTabId,
        loading: bool,
    },
    ProgressChanged {
        tab: EngineTabId,
        progress: f64,
    },
    FaviconChanged {
        tab: EngineTabId,
        url: Option<String>,
    },
    NavigationStateChanged {
        tab: EngineTabId,
        can_go_back: bool,
        can_go_forward: bool,
    },
    FindMatches {
        tab: EngineTabId,
        matches: FindMatches,
    },
    PageMessage {
        tab: EngineTabId,
        message: PageMessage,
    },
    TabWillClose {
        tab: EngineTabId,
    },
    RendererGone {
        tab: EngineTabId,
        status: String,
        code: i32,
    },
    LoadFailed {
        tab: EngineTabId,
        url: String,
        code: i32,
        description: String,
    },
    StatusText {
        tab: EngineTabId,
        text: String,
    },
    AppUrlRequested {
        tab: EngineTabId,
        url: String,
        user_gesture: bool,
    },
    ThemeColorChanged {
        tab: EngineTabId,
        color: Option<String>,
    },
    DocumentCommitted {
        tab: EngineTabId,
    },
    FocusGained {
        tab: EngineTabId,
    },
    AudioChanged {
        tab: EngineTabId,
        audible: bool,
        muted: bool,
    },
    SecurityChanged {
        tab: EngineTabId,
    },
    ZoomChanged {
        tab: EngineTabId,
        zoom: f64,
    },
    PopupBlocked {
        tab: EngineTabId,
        popup: BlockedPopup,
    },
    PreferredSizeChanged {
        tab: EngineTabId,
        size: Size,
    },
    ExternalAppRequest {
        tab: EngineTabId,
        request: Value,
    },
    ActivationRequested {
        tab: EngineTabId,
        reason: String,
        from_other_app: bool,
    },
    PipActivity {
        tab: EngineTabId,
        name: String,
        payload: Value,
    },
    PipChanged {
        tab: EngineTabId,
        state: PipState,
    },
    AutofillSuggestionsShown {
        tab: EngineTabId,
        items: Vec<Value>,
    },
    RequestsBlocked {
        tab: EngineTabId,
        count: i32,
        last_url: String,
    },
    ContextMenuCommand {
        tab: EngineTabId,
        item: String,
        text: String,
        modifiers: Value,
    },
    ShareFromContextMenu {
        tab: EngineTabId,
        share: Value,
    },
    NotificationRefused {
        tab: EngineTabId,
        frame_id: String,
        id: String,
    },
    ContextMenuShown {
        tab: EngineTabId,
        items: Vec<Value>,
    },
    NavigationBecameDownload {
        tab: EngineTabId,
        url: String,
    },
    DiscardedChanged {
        tab: EngineTabId,
        discarded: bool,
        reason: Option<String>,
    },
    Unresponsive {
        tab: EngineTabId,
    },
    Responsive {
        tab: EngineTabId,
    },
    MediaAccessChanged {
        tab: EngineTabId,
        access: MediaAccess,
    },
    TabOffered {
        offer: TabOffer,
    },
    PageScroll {
        view: ViewToken,
        ack: PageScrollAck,
        consumed: bool,
    },
    PageOverscroll {
        view: ViewToken,
        allows_horizontal: bool,
    },
    Download(DownloadEvent),
    Service(ServiceEvent),
    OpenUrls {
        urls: Vec<String>,
        sender: Option<UrlSender>,
    },
    ContinuedActivity {
        url: String,
    },
    DockReopen {
        has_visible_windows: bool,
    },
    MenuCommand {
        command: String,
        arg: Option<String>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum CoalesceKey {
    Progress(EngineTabId),
    Status(EngineTabId),
    Title(EngineTabId),
    Favicon(EngineTabId),
    NavigationState(EngineTabId),
    Zoom(EngineTabId),
    PreferredSize(EngineTabId),
    MediaAccess(EngineTabId),
    Audio(EngineTabId),
    Find(EngineTabId),
    Blocked(EngineTabId),
    Overscroll(ViewToken),
}

impl EngineEvent {
    pub fn tab(&self) -> Option<EngineTabId> {
        use EngineEvent::*;
        match self {
            PermissionRequested { tab, .. }
            | ExtensionSidePanel { tab, .. }
            | ExtensionActionPopup { tab, .. }
            | ExtensionActionShortcut { tab, .. }
            | ExtensionInstallPrompt { tab, .. }
            | ExtensionInstallFailed { tab, .. }
            | ExtensionFilesDropped { tab, .. }
            | DeviceChooser { tab, .. }
            | CastDialog { tab, .. } => *tab,
            TabInserted { tab, .. }
            | TabRemoved { tab, .. }
            | TabActivated { tab, .. }
            | DevToolsChanged { tab, .. }
            | FullscreenChanged { tab, .. }
            | PasswordPrompt { tab, .. }
            | AutofillPrompt { tab, .. }
            | TitleChanged { tab, .. }
            | ShownTitleChanged { tab, .. }
            | UrlChanged { tab, .. }
            | LoadingChanged { tab, .. }
            | ProgressChanged { tab, .. }
            | FaviconChanged { tab, .. }
            | NavigationStateChanged { tab, .. }
            | FindMatches { tab, .. }
            | PageMessage { tab, .. }
            | TabWillClose { tab }
            | RendererGone { tab, .. }
            | LoadFailed { tab, .. }
            | StatusText { tab, .. }
            | AppUrlRequested { tab, .. }
            | ThemeColorChanged { tab, .. }
            | DocumentCommitted { tab }
            | FocusGained { tab }
            | AudioChanged { tab, .. }
            | SecurityChanged { tab }
            | ZoomChanged { tab, .. }
            | PopupBlocked { tab, .. }
            | PreferredSizeChanged { tab, .. }
            | ExternalAppRequest { tab, .. }
            | ActivationRequested { tab, .. }
            | PipActivity { tab, .. }
            | PipChanged { tab, .. }
            | AutofillSuggestionsShown { tab, .. }
            | RequestsBlocked { tab, .. }
            | ContextMenuCommand { tab, .. }
            | ShareFromContextMenu { tab, .. }
            | NotificationRefused { tab, .. }
            | ContextMenuShown { tab, .. }
            | NavigationBecameDownload { tab, .. }
            | DiscardedChanged { tab, .. }
            | Unresponsive { tab }
            | Responsive { tab }
            | MediaAccessChanged { tab, .. } => Some(*tab),
            _ => None,
        }
    }

    pub fn window(&self) -> Option<EngineWindowId> {
        use EngineEvent::*;
        match self {
            WindowCreatedByEngine { window, .. }
            | TabInserted { window, .. }
            | TabRemoved { window, .. }
            | TabActivated { window, .. }
            | DevToolsChanged { window, .. }
            | FullscreenChanged { window, .. }
            | PasswordPrompt { window, .. }
            | AutofillPrompt { window, .. }
            | ShowRequested { window, .. }
            | WindowCloseCancelled { window }
            | WindowCanTakeTabs { window }
            | ConfirmCloseWithDownloads { window, .. }
            | WindowClosed { window } => Some(*window),
            _ => None,
        }
    }

    fn coalesce_key(&self) -> Option<CoalesceKey> {
        use EngineEvent::*;
        Some(match self {
            ProgressChanged { tab, .. } => CoalesceKey::Progress(*tab),
            StatusText { tab, .. } => CoalesceKey::Status(*tab),
            TitleChanged { tab, .. } => CoalesceKey::Title(*tab),
            FaviconChanged { tab, .. } => CoalesceKey::Favicon(*tab),
            NavigationStateChanged { tab, .. } => CoalesceKey::NavigationState(*tab),
            ZoomChanged { tab, .. } => CoalesceKey::Zoom(*tab),
            PreferredSizeChanged { tab, .. } => CoalesceKey::PreferredSize(*tab),
            MediaAccessChanged { tab, .. } => CoalesceKey::MediaAccess(*tab),
            AudioChanged { tab, .. } => CoalesceKey::Audio(*tab),
            FindMatches { tab, .. } => CoalesceKey::Find(*tab),
            RequestsBlocked { tab, .. } => CoalesceKey::Blocked(*tab),
            PageOverscroll { view, .. } => CoalesceKey::Overscroll(*view),
            _ => return None,
        })
    }

    pub fn is_droppable(&self) -> bool {
        use EngineEvent::*;
        self.coalesce_key().is_some()
            || matches!(
                self,
                PageMessage { .. }
                    | PageScroll { .. }
                    | ContextMenuShown { .. }
                    | AutofillSuggestionsShown { .. }
            )
            || (matches!(self, Service(_) | Download(DownloadEvent::Changed { .. }))
                && !self.settles_state())
    }

    pub fn settles_state(&self) -> bool {
        match self {
            EngineEvent::Service(service) => match service.topic_kind() {
                ServiceTopic::CliControl
                | ServiceTopic::ExtensionInstalled
                | ServiceTopic::ExtensionInstallInvalidated => true,
                ServiceTopic::CliDevTools => service.payload.get("closed").is_some(),
                _ => false,
            },
            EngineEvent::Download(DownloadEvent::Changed { item, .. }) => {
                !DOWNLOAD_PROGRESS_STATES.contains(&item.state.as_str())
            }
            EngineEvent::Download(DownloadEvent::Removed { .. }) => true,
            _ => false,
        }
    }

    pub fn prompt(&self) -> Option<PromptKey> {
        use EngineEvent::*;
        let named = |id: &str| (!id.is_empty()).then(|| id.to_owned());
        Some(match self {
            PermissionRequested { request, .. } => PromptKey::Permission(named(&request.id)?),
            ExtensionInstallPrompt { prompt, .. } => {
                PromptKey::ExtensionInstall(named(&prompt.request_id)?)
            }
            ExternalAppRequest { request, .. } => {
                PromptKey::ExternalApp(named(request.get("id")?.as_str()?)?)
            }
            DeviceChooser { chooser, .. } if chooser.open => PromptKey::DeviceChooser(chooser.id),
            CastDialog { dialog, .. } if dialog.open => PromptKey::CastDialog(dialog.id),
            ConfirmCloseWithDownloads { request, .. } => PromptKey::CloseWithDownloads(*request),
            TabOffered { offer } => PromptKey::TabOffer(named(&offer.id)?),
            MenuCommand { command, .. } if command == "terminateRequested" => PromptKey::Terminate,
            _ => return None,
        })
    }

    fn weight(&self) -> usize {
        use EngineEvent::*;
        match self {
            PageMessage { message, .. } => {
                message.json.len()
                    + message.kind.len()
                    + message.frame_id.len()
                    + message.origin.as_ref().map_or(0, String::len)
            }
            ExtensionSidePanel { panel: value, .. }
            | ExtensionActionPopup { popup: value, .. }
            | ExtensionActionShortcut {
                shortcut: value, ..
            }
            | ExternalAppRequest { request: value, .. }
            | PipActivity { payload: value, .. }
            | ShareFromContextMenu { share: value, .. } => value_weight(value),
            ContextMenuCommand {
                item,
                text,
                modifiers,
                ..
            } => item.len() + text.len() + value_weight(modifiers),
            AutofillSuggestionsShown { items, .. } | ContextMenuShown { items, .. } => {
                items.iter().map(value_weight).sum()
            }
            Service(service) => service.topic.len() + value_weight(&service.payload),
            OpenUrls { urls, .. } => urls.iter().map(String::len).sum(),
            ExtensionFilesDropped { paths, .. } => paths
                .iter()
                .map(|path| std::mem::size_of::<String>() + path.len())
                .sum(),
            ContinuedActivity { url } => url.len(),
            NotificationRefused { frame_id, id, .. } => frame_id.len() + id.len(),
            PermissionRequested { request, .. } => serialized_weight(request),
            ExtensionInstallPrompt { prompt, .. } => serialized_weight(prompt),
            TabOffered { offer } => offer.id.len() + offer.url.len() + offer.profile.len(),
            DeviceChooser { chooser, .. } => serialized_weight(chooser),
            PasswordPrompt { prompt, .. } => serialized_weight(prompt),
            AutofillPrompt { prompt, .. } => serialized_weight(prompt),
            CastDialog { dialog, .. } => serialized_weight(dialog),
            _ => 0,
        }
    }

    fn refusal(&self) -> Option<EngineEvent> {
        #[derive(serde::Deserialize)]
        struct Asked {
            id: String,
        }
        if self.settles_state() {
            return Some(self.clone());
        }
        let (tab, message) = match self {
            EngineEvent::NotificationRefused { .. } => return Some(self.clone()),
            EngineEvent::PageMessage { tab, message } => (tab, message),
            _ => return None,
        };
        if message.kind != "notification" || message.frame_id.len() > REFUSED_ID_LIMIT {
            return None;
        }
        let asked: Asked = serde_json::from_str(&message.json)
            .ok()
            .filter(|asked: &Asked| !asked.id.is_empty() && asked.id.len() <= REFUSED_ID_LIMIT)?;
        Some(EngineEvent::NotificationRefused {
            tab: *tab,
            frame_id: message.frame_id.clone(),
            id: asked.id,
        })
    }

    fn touches_prompts(&self) -> bool {
        use EngineEvent::*;
        matches!(
            self,
            PermissionRequested { .. }
                | PermissionDismissed { .. }
                | ExtensionInstallPrompt { .. }
                | ExternalAppRequest { .. }
                | DeviceChooser { .. }
                | CastDialog { .. }
                | ConfirmCloseWithDownloads { .. }
                | TabOffered { .. }
                | DocumentCommitted { .. }
                | TabWillClose { .. }
                | WindowClosed { .. }
                | QuitCancelled
                | WillShutDown
        ) || matches!(self, MenuCommand { command, .. } if TERMINATE_COMMANDS.contains(&command.as_str()))
    }

    fn merge_into(self, older: EngineEvent) -> EngineEvent {
        match (older, self) {
            (
                EngineEvent::RequestsBlocked { count: before, .. },
                EngineEvent::RequestsBlocked {
                    tab,
                    count,
                    last_url,
                },
            ) => EngineEvent::RequestsBlocked {
                tab,
                count: before.saturating_add(count),
                last_url,
            },
            (_, newer) => newer,
        }
    }
}

fn serialized_weight(value: &impl serde::Serialize) -> usize {
    serde_json::to_value(value).map_or(0, |value| value_weight(&value))
}

fn value_weight(value: &Value) -> usize {
    match value {
        Value::Null | Value::Bool(_) | Value::Number(_) => 8,
        Value::String(text) => text.len(),
        Value::Array(items) => 8 + items.iter().map(value_weight).sum::<usize>(),
        Value::Object(fields) => {
            8 + fields
                .iter()
                .map(|(key, value)| key.len() + value_weight(value))
                .sum::<usize>()
        }
    }
}

const TERMINATE_COMMANDS: &[&str] = &["terminateRequested", "terminateUnanswered"];

pub const UNNUMBERED_QUIT_PREFIX: &str = "~";

pub const DEFAULT_EVENT_CAPACITY: usize = 8192;
const DOWNLOAD_PROGRESS_STATES: [&str; 3] = ["downloading", "in_progress", ""];
pub const DEFAULT_EVENT_BYTES: usize = 16 * 1024 * 1024;
pub const OPEN_PROMPT_LIMIT: usize = 256;
pub const REFUSAL_LIMIT: usize = 256;
const SMALL_EVENT_BYTES: usize = 64 * 1024;
const REFUSED_ID_LIMIT: usize = 128;
const HARD_LIMIT_FACTOR: usize = 4;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PromptKey {
    Permission(String),
    ExtensionInstall(String),
    ExternalApp(String),
    DeviceChooser(i32),
    CastDialog(i32),
    CloseWithDownloads(u64),
    TabOffer(String),
    Terminate,
}

impl PromptKey {
    fn evictable(&self) -> bool {
        !matches!(self, Self::CloseWithDownloads(_) | Self::Terminate)
    }
}

#[derive(Default)]
struct OpenPrompts {
    open: VecDeque<(PromptKey, EngineEvent, EventStamp, usize)>,
    bytes: usize,
    quit_cancellations: u64,
    engine_shutting_down: bool,
    quit_requests: u64,
}

pub const OPEN_PROMPT_BYTES: usize = 16 * 1024 * 1024;

impl OpenPrompts {
    fn settle(&mut self, key: &PromptKey) -> Option<EngineEvent> {
        let index = self.open.iter().position(|(open, _, _, _)| open == key)?;
        self.remove(index)
    }

    fn remove(&mut self, index: usize) -> Option<EngineEvent> {
        let (_, event, _, weight) = self.open.remove(index)?;
        self.bytes = self.bytes.saturating_sub(weight);
        Some(event)
    }

    fn retain(&mut self, keep: impl Fn(&EngineEvent) -> bool) {
        let mut dropped = 0;
        self.open.retain(|(_, event, _, weight)| {
            let kept = keep(event);
            if !kept {
                dropped += *weight;
            }
            kept
        });
        self.bytes = self.bytes.saturating_sub(dropped);
    }

    fn clear(&mut self) {
        self.open.clear();
        self.bytes = 0;
    }

    fn evict_over_bytes(&mut self) {
        while self.bytes > OPEN_PROMPT_BYTES {
            let Some(oldest) = self
                .open
                .iter()
                .position(|(open, _, _, _)| open.evictable())
            else {
                break;
            };
            self.remove(oldest);
        }
    }

    fn quit_attempt(&self) -> Option<Option<String>> {
        self.open
            .iter()
            .find_map(|(key, event, _, _)| match (key, event) {
                (PromptKey::Terminate, EngineEvent::MenuCommand { arg, .. }) => Some(arg.clone()),
                _ => None,
            })
    }

    fn end_quit(&mut self, attempt: Option<&str>) {
        let Some(open) = self.quit_attempt() else {
            return;
        };
        if attempt.is_none() || open.as_deref() == attempt {
            self.settle(&PromptKey::Terminate);
        }
    }

    fn observe(&mut self, event: &EngineEvent, stamp: &EventStamp) {
        use EngineEvent::*;
        match event {
            PermissionDismissed { request_id } => {
                self.settle(&PromptKey::Permission(request_id.clone()));
            }
            DeviceChooser { chooser, .. } if !chooser.open => {
                self.settle(&PromptKey::DeviceChooser(chooser.id));
            }
            CastDialog { dialog, .. } if !dialog.open => {
                self.settle(&PromptKey::CastDialog(dialog.id));
            }
            DocumentCommitted { tab } => self.retain(|open| {
                !(open.tab() == Some(*tab) && matches!(open, ExternalAppRequest { .. }))
            }),
            TabWillClose { tab } => self.retain(|open| open.tab() != Some(*tab)),
            WindowClosed { window } => self.retain(|open| open.window() != Some(*window)),
            QuitCancelled => {
                self.quit_cancellations += 1;
                self.engine_shutting_down = false;
                self.end_quit(None);
            }
            WillShutDown => self.engine_shutting_down = true,
            MenuCommand { command, arg } if command == "terminateUnanswered" => {
                self.end_quit(arg.as_deref());
            }
            _ => {
                if let Some(key) = event.prompt() {
                    if key == PromptKey::Terminate {
                        self.quit_requests += 1;
                    }
                    self.settle(&key);
                    if self.open.len() >= OPEN_PROMPT_LIMIT {
                        match self
                            .open
                            .iter()
                            .position(|(open, _, _, _)| open.evictable())
                        {
                            Some(oldest) => {
                                self.remove(oldest);
                            }
                            None if key != PromptKey::Terminate => {
                                log::warn!(
                                    "the open prompt ledger is full of unanswered confirmations; {key:?} isn't held for a resync"
                                );
                                return;
                            }
                            None => {}
                        }
                    }
                    let weight = event.weight();
                    self.bytes += weight;
                    self.open
                        .push_back((key, event.clone(), stamp.clone(), weight));
                    self.evict_over_bytes();
                }
            }
        }
    }
}

type WakeHook = Arc<dyn Fn() + Send + Sync>;
type Tap = Arc<dyn Fn(&EngineEvent) + Send + Sync>;
pub type EventStamp = Option<Arc<str>>;
type StampHook = Arc<dyn Fn() -> EventStamp + Send + Sync>;

#[derive(Clone, Copy)]
struct Limits {
    events: usize,
    bytes: usize,
}

struct QueueState {
    slots: VecDeque<Option<(EngineEvent, Option<CoalesceKey>, EventStamp)>>,
    head_seq: u64,
    live: usize,
    bytes: usize,
    latest: HashMap<CoalesceKey, u64>,
    lost_scrolls: HashSet<ViewToken>,
    refused: VecDeque<(EngineEvent, EventStamp)>,
    dropped: u64,
    dropped_stamp: EventStamp,
    resync: bool,
    capacity: usize,
    byte_budget: usize,
    finished: bool,
}

impl QueueState {
    fn new(limits: Limits, finished: bool) -> Self {
        Self {
            slots: VecDeque::new(),
            head_seq: 0,
            live: 0,
            bytes: 0,
            latest: HashMap::new(),
            lost_scrolls: HashSet::new(),
            refused: VecDeque::new(),
            dropped: 0,
            dropped_stamp: None,
            resync: false,
            capacity: limits.events.max(1),
            byte_budget: limits.bytes.max(1),
            finished,
        }
    }

    fn insert(&mut self, mut event: EngineEvent, stamp: EventStamp) {
        if self.finished {
            return;
        }
        let key = event.coalesce_key();
        if let Some(key) = key
            && let Some(&seq) = self.latest.get(&key)
            && seq >= self.head_seq
        {
            let index = (seq - self.head_seq) as usize;
            if let Some(slot) = self.slots.get_mut(index)
                && let Some((older, _, _)) = slot.take()
            {
                self.live -= 1;
                self.bytes -= older.weight();
                event = event.merge_into(older);
            }
        }
        if let EngineEvent::PageScroll { view, ack, .. } = &event {
            if *ack == PageScrollAck::Begin {
                self.lost_scrolls.remove(view);
            } else if self.lost_scrolls.contains(view) {
                self.dropped += 1;
                self.dropped_stamp = stamp;
                return;
            }
        }
        let weight = event.weight();
        let droppable = event.is_droppable();
        let over_bytes = weight > 0
            && self.bytes + weight > self.byte_budget
            && (droppable || weight > SMALL_EVENT_BYTES)
            && event.prompt().is_none()
            && !matches!(
                event,
                EngineEvent::PasswordPrompt { .. }
                    | EngineEvent::AutofillPrompt { .. }
                    | EngineEvent::DeviceChooser { .. }
                    | EngineEvent::CastDialog { .. }
            );
        if over_bytes || (self.live >= self.capacity && droppable) {
            self.dropped += 1;
            self.dropped_stamp = stamp.clone();
            if let EngineEvent::PageScroll { view, .. } = &event {
                self.lost_scrolls.insert(*view);
            }
            self.refuse(&event, &stamp);
            return;
        }
        if self.live >= self.capacity * HARD_LIMIT_FACTOR
            || self.bytes + weight > self.byte_budget.saturating_mul(HARD_LIMIT_FACTOR)
        {
            self.dropped_stamp = stamp.clone();
            self.resync = true;
            let lost: Vec<(EngineEvent, EventStamp)> = self
                .slots
                .drain(..)
                .flatten()
                .map(|(lost, _, stamp)| (lost, stamp))
                .chain(std::iter::once((event, stamp)))
                .collect();
            self.dropped += lost.len() as u64;
            for (lost, stamp) in &lost {
                if let EngineEvent::PageScroll { view, .. } = lost {
                    self.lost_scrolls.insert(*view);
                }
                self.refuse(lost, stamp);
            }
            self.latest.clear();
            self.live = 0;
            self.bytes = 0;
            return;
        }
        let seq = self.head_seq + self.slots.len() as u64;
        if let Some(key) = key {
            self.latest.insert(key, seq);
        }
        self.slots.push_back(Some((event, key, stamp)));
        self.live += 1;
        self.bytes += weight;
        if self.slots.len() > self.live * 2 + 32 {
            self.compact();
        }
    }

    fn refuse(&mut self, lost: &EngineEvent, stamp: &EventStamp) {
        let Some(refusal) = lost.refusal() else {
            return;
        };
        if self.refused.len() >= REFUSAL_LIMIT && self.refused.pop_front().is_some() {
            self.dropped += 1;
        }
        self.refused.push_back((refusal, stamp.clone()));
    }

    fn compact(&mut self) {
        let slots = std::mem::take(&mut self.slots);
        self.latest.clear();
        for (event, key, stamp) in slots.into_iter().flatten() {
            if let Some(key) = key {
                self.latest
                    .insert(key, self.head_seq + self.slots.len() as u64);
            }
            self.slots.push_back(Some((event, key, stamp)));
        }
    }

    fn pop(&mut self) -> Option<EngineEvent> {
        self.pop_stamped().map(|(event, _)| event)
    }

    fn pop_stamped(&mut self) -> Option<(EngineEvent, EventStamp)> {
        if self.dropped > 0 {
            let count = std::mem::take(&mut self.dropped);
            let resync = std::mem::take(&mut self.resync);
            let stamp = self.dropped_stamp.take();
            return Some((EngineEvent::EventsDropped { count, resync }, stamp));
        }
        if let Some(refusal) = self.refused.pop_front() {
            return Some(refusal);
        }
        while let Some(slot) = self.slots.pop_front() {
            let seq = self.head_seq;
            self.head_seq += 1;
            if let Some((event, key, stamp)) = slot {
                self.live -= 1;
                self.bytes -= event.weight();
                if let Some(key) = key
                    && self.latest.get(&key) == Some(&seq)
                {
                    self.latest.remove(&key);
                }
                return Some((event, stamp));
            }
        }
        None
    }

    fn is_empty(&self) -> bool {
        self.live == 0 && self.dropped == 0 && self.refused.is_empty()
    }
}

struct Queue {
    state: Mutex<QueueState>,
    waker: AtomicWaker,
    hook: Mutex<Option<WakeHook>>,
    tap: Mutex<Option<Tap>>,
    stamp: Mutex<Option<StampHook>>,
}

impl Queue {
    fn stamp_now(&self) -> EventStamp {
        let hook = self.stamp.lock().clone();
        hook.and_then(|stamp| stamp())
    }

    fn insert(&self, event: EngineEvent, stamp: EventStamp) -> bool {
        let mut state = self.state.lock();
        let was_empty = state.is_empty();
        state.insert(event, stamp);
        was_empty && !state.is_empty()
    }

    fn mark_finished(&self) {
        self.state.lock().finished = true;
    }

    fn wake(&self) {
        let hook = self.hook.lock().clone();
        let woke = catch_unwind(AssertUnwindSafe(|| {
            self.waker.wake();
            if let Some(hook) = hook {
                hook();
            }
        }));
        if woke.is_err() {
            log::error!("an engine event subscriber's wake hook panicked");
        }
    }
}

#[derive(Default)]
struct Registry {
    queues: Vec<Arc<Queue>>,
    closed: bool,
}

struct BusInner {
    registry: RwLock<Registry>,
    ledger: Mutex<OpenPrompts>,
    limits: Limits,
    published: AtomicU64,
}

#[derive(Clone)]
pub struct EventBus {
    inner: Arc<BusInner>,
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for EventBus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EventBus")
            .field("subscribers", &self.subscriber_count())
            .field("published", &self.published())
            .finish()
    }
}

impl EventBus {
    pub fn new() -> Self {
        Self::with_capacity(DEFAULT_EVENT_CAPACITY)
    }

    pub fn with_capacity(capacity: usize) -> Self {
        Self::with_limits(capacity, DEFAULT_EVENT_BYTES)
    }

    pub fn with_limits(capacity: usize, bytes: usize) -> Self {
        Self {
            inner: Arc::new(BusInner {
                registry: RwLock::new(Registry::default()),
                ledger: Mutex::new(OpenPrompts::default()),
                limits: Limits {
                    events: capacity.max(1),
                    bytes: bytes.max(1),
                },
                published: AtomicU64::new(0),
            }),
        }
    }

    pub fn subscribe(&self) -> EventSubscription {
        let mut registry = self.inner.registry.write();
        let queue = Arc::new(Queue {
            state: Mutex::new(QueueState::new(self.inner.limits, registry.closed)),
            waker: AtomicWaker::new(),
            hook: Mutex::new(None),
            tap: Mutex::new(None),
            stamp: Mutex::new(None),
        });
        if !registry.closed {
            registry.queues.push(queue.clone());
        }
        drop(registry);
        EventSubscription {
            queue,
            bus: Arc::downgrade(&self.inner),
        }
    }

    pub fn publish(&self, mut event: EngineEvent) {
        self.tap(&event);
        let targets: SmallVec<[(Arc<Queue>, EventStamp); 4]> = {
            let queues: SmallVec<[Arc<Queue>; 4]> = {
                let registry = self.inner.registry.read();
                if registry.closed {
                    return;
                }
                registry.queues.iter().cloned().collect()
            };
            queues
                .into_iter()
                .map(|queue| {
                    let stamp = queue.stamp_now();
                    (queue, stamp)
                })
                .collect()
        };
        let mut ledger = self.inner.ledger.lock();
        if self.inner.registry.read().closed {
            return;
        }
        if let EngineEvent::MenuCommand { command, arg } = &mut event
            && command == "terminateRequested"
            && arg.is_none()
        {
            *arg = Some(format!(
                "{UNNUMBERED_QUIT_PREFIX}{}",
                ledger.quit_requests + 1
            ));
        }
        if event.touches_prompts() {
            let stamp = targets.iter().find_map(|(_, stamp)| stamp.clone());
            ledger.observe(&event, &stamp);
        }
        self.inner.published.fetch_add(1, Ordering::Relaxed);
        let mut ready: SmallVec<[bool; 4]> = SmallVec::new();
        if let Some(((last, last_stamp), rest)) = targets.split_last() {
            for (queue, stamp) in rest {
                ready.push(queue.insert(event.clone(), stamp.clone()));
            }
            ready.push(last.insert(event, last_stamp.clone()));
        }
        drop(ledger);
        for ((queue, _), ready) in targets.iter().zip(ready) {
            if ready {
                queue.wake();
            }
        }
    }

    fn tap(&self, event: &EngineEvent) {
        let taps: SmallVec<[Tap; 2]> = {
            let registry = self.inner.registry.read();
            if registry.closed {
                return;
            }
            registry
                .queues
                .iter()
                .filter_map(|queue| queue.tap.lock().clone())
                .collect()
        };
        for tap in taps {
            if catch_unwind(AssertUnwindSafe(|| tap(event))).is_err() {
                log::error!("an engine event subscriber's tap panicked");
            }
        }
    }

    pub fn open_prompts(&self) -> Vec<EngineEvent> {
        self.inner
            .ledger
            .lock()
            .open
            .iter()
            .map(|(_, event, _, _)| event.clone())
            .collect()
    }

    pub fn open_prompts_stamped(&self) -> Vec<(EngineEvent, EventStamp)> {
        self.inner
            .ledger
            .lock()
            .open
            .iter()
            .map(|(_, event, stamp, _)| (event.clone(), stamp.clone()))
            .collect()
    }

    pub fn settle_prompt(&self, key: &PromptKey) -> Option<EngineEvent> {
        self.inner.ledger.lock().settle(key)
    }

    pub fn has_open_prompt(&self, key: &PromptKey) -> bool {
        self.inner
            .ledger
            .lock()
            .open
            .iter()
            .any(|(open, _, _, _)| open == key)
    }

    pub fn quit_cancellations(&self) -> u64 {
        self.inner.ledger.lock().quit_cancellations
    }

    pub fn open_quit(&self) -> Option<(Option<String>, u64)> {
        let ledger = self.inner.ledger.lock();
        ledger
            .quit_attempt()
            .map(|attempt| (attempt, ledger.quit_requests))
    }

    pub fn settle_quit(&self, request: u64) -> bool {
        let mut ledger = self.inner.ledger.lock();
        if ledger.quit_attempt().is_some() && ledger.quit_requests == request {
            ledger.settle(&PromptKey::Terminate).is_some()
        } else {
            false
        }
    }

    pub fn engine_shutting_down(&self) -> bool {
        self.inner.ledger.lock().engine_shutting_down
    }

    pub fn open_quit_attempt(&self) -> Option<Option<String>> {
        self.inner.ledger.lock().quit_attempt()
    }

    pub fn has_subscribers(&self) -> bool {
        self.subscriber_count() > 0
    }

    pub fn subscriber_count(&self) -> usize {
        self.inner.registry.read().queues.len()
    }

    pub fn published(&self) -> u64 {
        self.inner.published.load(Ordering::Relaxed)
    }

    pub fn close(&self) {
        let queues = {
            let mut ledger = self.inner.ledger.lock();
            let mut registry = self.inner.registry.write();
            if registry.closed {
                return;
            }
            registry.closed = true;
            ledger.clear();
            std::mem::take(&mut registry.queues)
        };
        for queue in &queues {
            queue.mark_finished();
        }
        for queue in &queues {
            queue.wake();
        }
    }

    pub fn is_closed(&self) -> bool {
        self.inner.registry.read().closed
    }
}

pub struct EventSubscription {
    queue: Arc<Queue>,
    bus: Weak<BusInner>,
}

impl EventSubscription {
    pub fn is_queued(&self, event: &EngineEvent) -> bool {
        self.queue
            .state
            .lock()
            .slots
            .iter()
            .flatten()
            .any(|(queued, _, _)| queued == event)
    }

    pub fn quit_cancellations_in_flight(&self) -> Option<(u64, u64)> {
        let bus = self.bus.upgrade()?;
        let ledger = bus.ledger.lock();
        let state = self.queue.state.lock();
        let queued = state
            .slots
            .iter()
            .flatten()
            .filter(|(event, _, _)| matches!(event, EngineEvent::QuitCancelled))
            .count() as u64;
        Some((ledger.quit_cancellations, queued))
    }
}

impl std::fmt::Debug for EventSubscription {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EventSubscription")
            .field("pending", &self.pending())
            .finish()
    }
}

impl EventSubscription {
    pub fn try_next(&self) -> Option<EngineEvent> {
        self.queue.state.lock().pop()
    }

    pub fn drain(&self) -> Vec<EngineEvent> {
        let mut state = self.queue.state.lock();
        let mut events =
            Vec::with_capacity(state.live + state.refused.len() + usize::from(state.dropped > 0));
        while let Some(event) = state.pop() {
            events.push(event);
        }
        events
    }

    pub fn drain_stamped(&self) -> Vec<(EngineEvent, EventStamp)> {
        let mut state = self.queue.state.lock();
        let mut events =
            Vec::with_capacity(state.live + state.refused.len() + usize::from(state.dropped > 0));
        while let Some(stamped) = state.pop_stamped() {
            events.push(stamped);
        }
        events
    }

    pub fn set_stamp(&self, stamp: impl Fn() -> EventStamp + Send + Sync + 'static) {
        *self.queue.stamp.lock() = Some(Arc::new(stamp));
    }

    pub fn pending(&self) -> usize {
        let state = self.queue.state.lock();
        state.live + state.refused.len() + usize::from(state.dropped > 0)
    }

    pub fn set_wake_hook(&self, hook: impl Fn() + Send + Sync + 'static) {
        *self.queue.hook.lock() = Some(Arc::new(hook));
        let ready = !self.queue.state.lock().is_empty();
        if ready {
            self.queue.wake();
        }
    }

    pub fn clear_wake_hook(&self) {
        *self.queue.hook.lock() = None;
    }

    pub fn set_tap(&self, tap: impl Fn(&EngineEvent) + Send + Sync + 'static) {
        *self.queue.tap.lock() = Some(Arc::new(tap));
    }

    pub fn is_finished(&self) -> bool {
        let state = self.queue.state.lock();
        state.finished && state.is_empty()
    }
}

impl Drop for EventSubscription {
    fn drop(&mut self) {
        *self.queue.hook.lock() = None;
        *self.queue.tap.lock() = None;
        *self.queue.stamp.lock() = None;
        if let Some(bus) = self.bus.upgrade() {
            bus.registry
                .write()
                .queues
                .retain(|queue| !Arc::ptr_eq(queue, &self.queue));
        }
    }
}

impl Stream for EventSubscription {
    type Item = EngineEvent;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<EngineEvent>> {
        if let Some(event) = self.try_next() {
            return Poll::Ready(Some(event));
        }
        self.queue.waker.register(cx.waker());
        let mut state = self.queue.state.lock();
        match state.pop() {
            Some(event) => Poll::Ready(Some(event)),
            None if state.finished => Poll::Ready(None),
            None => Poll::Pending,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt;
    use futures::executor::block_on;
    use std::sync::atomic::AtomicUsize;

    fn tab(raw: u64) -> EngineTabId {
        EngineTabId::from_raw(raw).unwrap()
    }

    fn window(raw: u64) -> EngineWindowId {
        EngineWindowId::from_raw(raw).unwrap()
    }

    #[test]
    fn a_large_extension_drop_uses_the_event_byte_budget() {
        let bus = EventBus::with_limits(10, 1024);
        let events = bus.subscribe();
        bus.publish(EngineEvent::ExtensionFilesDropped {
            tab: Some(tab(1)),
            paths: vec![format!("/{}.crx", "x".repeat(16 * 1024))],
        });
        assert!(matches!(
            events.drain().as_slice(),
            [EngineEvent::EventsDropped { count: 1, .. }]
        ));
    }

    #[test]
    fn state_events_coalesce_to_the_latest_in_order() {
        let bus = EventBus::new();
        let events = bus.subscribe();
        bus.publish(EngineEvent::ProgressChanged {
            tab: tab(1),
            progress: 0.1,
        });
        bus.publish(EngineEvent::DocumentCommitted { tab: tab(1) });
        bus.publish(EngineEvent::ProgressChanged {
            tab: tab(1),
            progress: 0.5,
        });
        bus.publish(EngineEvent::ProgressChanged {
            tab: tab(2),
            progress: 0.2,
        });
        bus.publish(EngineEvent::ProgressChanged {
            tab: tab(1),
            progress: 0.9,
        });
        assert_eq!(
            events.drain(),
            vec![
                EngineEvent::DocumentCommitted { tab: tab(1) },
                EngineEvent::ProgressChanged {
                    tab: tab(2),
                    progress: 0.2
                },
                EngineEvent::ProgressChanged {
                    tab: tab(1),
                    progress: 0.9
                },
            ]
        );
        bus.publish(EngineEvent::ProgressChanged {
            tab: tab(1),
            progress: 1.0,
        });
        assert_eq!(
            events.drain(),
            vec![EngineEvent::ProgressChanged {
                tab: tab(1),
                progress: 1.0
            }]
        );
    }

    #[test]
    fn blocked_request_counts_add_up() {
        let bus = EventBus::new();
        let events = bus.subscribe();
        bus.publish(EngineEvent::RequestsBlocked {
            tab: tab(1),
            count: 2,
            last_url: "a".into(),
        });
        bus.publish(EngineEvent::RequestsBlocked {
            tab: tab(1),
            count: 3,
            last_url: "b".into(),
        });
        assert_eq!(
            events.drain(),
            vec![EngineEvent::RequestsBlocked {
                tab: tab(1),
                count: 5,
                last_url: "b".into()
            }]
        );
    }

    #[test]
    fn lifecycle_events_are_never_coalesced_or_dropped() {
        let bus = EventBus::with_capacity(2);
        let events = bus.subscribe();
        for n in 0..10 {
            bus.publish(EngineEvent::StatusText {
                tab: tab(n + 1),
                text: format!("{n}"),
            });
        }
        bus.publish(EngineEvent::TabWillClose { tab: tab(1) });
        bus.publish(EngineEvent::TabRemoved {
            window: window(1),
            tab: tab(1),
        });
        bus.publish(EngineEvent::WindowClosed { window: window(1) });
        let drained = events.drain();
        assert_eq!(
            drained[0],
            EngineEvent::EventsDropped {
                count: 8,
                resync: false
            }
        );
        assert_eq!(
            &drained[1..3],
            &[
                EngineEvent::StatusText {
                    tab: tab(1),
                    text: "0".into()
                },
                EngineEvent::StatusText {
                    tab: tab(2),
                    text: "1".into()
                },
            ]
        );
        assert_eq!(
            &drained[3..],
            &[
                EngineEvent::TabWillClose { tab: tab(1) },
                EngineEvent::TabRemoved {
                    window: window(1),
                    tab: tab(1)
                },
                EngineEvent::WindowClosed { window: window(1) },
            ]
        );
    }

    fn service(topic: &str, payload: serde_json::Value) -> EngineEvent {
        EngineEvent::Service(ServiceEvent {
            topic: topic.into(),
            profile: None,
            off_the_record: false,
            payload,
        })
    }

    #[test]
    fn devtools_closes_and_control_statuses_survive_a_full_queue_in_order() {
        let closed = service(
            "cliDevTools",
            serde_json::json!({ "session": 31, "closed": "tab-closed" }),
        );
        let connected = service(
            "cliControl",
            serde_json::json!({ "state": "on", "connections": 1 }),
        );
        let idle = service(
            "cliControl",
            serde_json::json!({ "state": "on", "connections": 0 }),
        );
        let page_event = service(
            "cliDevTools",
            serde_json::json!({ "session": 31, "method": "Page.loadEventFired" }),
        );
        let bus = EventBus::with_capacity(2);
        let events = bus.subscribe();
        for n in 0..4 {
            bus.publish(service("history.changed", serde_json::json!({ "n": n })));
        }
        bus.publish(connected.clone());
        bus.publish(page_event.clone());
        bus.publish(closed.clone());
        bus.publish(idle.clone());
        let drained = events.drain();
        assert!(
            !drained.contains(&page_event),
            "a page's DevTools event still drops when the queue is full: {drained:?}"
        );
        let lifecycle: Vec<&EngineEvent> = drained
            .iter()
            .filter(|event| event.settles_state())
            .collect();
        assert_eq!(lifecycle, vec![&connected, &closed, &idle]);

        let bus = EventBus::with_capacity(1);
        let events = bus.subscribe();
        bus.publish(connected.clone());
        bus.publish(closed.clone());
        bus.publish(idle.clone());
        bus.publish(EngineEvent::TabWillClose { tab: tab(1) });
        bus.publish(EngineEvent::TabWillClose { tab: tab(2) });
        let drained = events.drain();
        assert!(
            matches!(drained[0], EngineEvent::EventsDropped { resync: true, .. }),
            "{drained:?}"
        );
        let lifecycle: Vec<&EngineEvent> = drained
            .iter()
            .filter(|event| event.settles_state())
            .collect();
        assert_eq!(
            lifecycle,
            vec![&connected, &closed, &idle],
            "a hard overflow still hands the lifecycle events over, oldest first"
        );
    }

    #[test]
    fn a_download_that_finishes_while_the_queue_is_full_still_reports_it() {
        let download = |state: &str| {
            EngineEvent::Download(DownloadEvent::Changed {
                profile: None,
                item: Box::new(DownloadItem {
                    id: "d1".into(),
                    state: state.into(),
                    ..DownloadItem::default()
                }),
            })
        };
        let bus = EventBus::with_capacity(1);
        let events = bus.subscribe();
        bus.publish(download("downloading"));
        bus.publish(download("downloading"));
        bus.publish(download("finished"));
        bus.publish(download("downloading"));
        let drained = events.drain();
        let states: Vec<&str> = drained
            .iter()
            .filter_map(|event| match event {
                EngineEvent::Download(DownloadEvent::Changed { item, .. }) => {
                    Some(item.state.as_str())
                }
                _ => None,
            })
            .collect();
        assert_eq!(states, vec!["downloading", "finished"], "{drained:?}");

        let finished = download("finished");
        let removed = EngineEvent::Download(DownloadEvent::Removed {
            profile: None,
            id: "d1".into(),
            off_the_record: false,
        });
        let bus = EventBus::with_capacity(1);
        let events = bus.subscribe();
        bus.publish(download("finished"));
        bus.publish(removed.clone());
        for raw in 1..=4 {
            bus.publish(EngineEvent::TabWillClose { tab: tab(raw) });
        }
        let drained = events.drain();
        assert!(
            matches!(drained[0], EngineEvent::EventsDropped { resync: true, .. }),
            "{drained:?}"
        );
        let kept: Vec<&EngineEvent> = drained
            .iter()
            .filter(|event| matches!(event, EngineEvent::Download(_)))
            .collect();
        assert_eq!(
            kept,
            vec![&finished, &removed],
            "a hard overflow keeps a finished download and its removal, in order"
        );
    }

    #[test]
    fn the_drop_marker_carries_the_stamp_of_the_newest_event_it_dropped() {
        let bus = EventBus::with_capacity(1);
        let events = bus.subscribe();
        let epoch = Arc::new(AtomicUsize::new(1));
        let current = epoch.clone();
        events.set_stamp(move || Some(Arc::from(format!("e{}", current.load(Ordering::SeqCst)))));
        for n in 0..3 {
            if n == 2 {
                epoch.store(2, Ordering::SeqCst);
            }
            bus.publish(service("history.changed", serde_json::json!({ "n": n })));
        }
        let drained = events.drain_stamped();
        assert!(
            matches!(drained[0].0, EngineEvent::EventsDropped { count: 2, .. }),
            "{drained:?}"
        );
        assert_eq!(drained[0].1.as_deref(), Some("e2"));

        let bus = EventBus::with_capacity(1);
        let events = bus.subscribe();
        let epoch = Arc::new(AtomicUsize::new(1));
        let current = epoch.clone();
        events.set_stamp(move || Some(Arc::from(format!("e{}", current.load(Ordering::SeqCst)))));
        let notification = |n: usize| EngineEvent::PageMessage {
            tab: tab(1),
            message: PageMessage {
                kind: "notification".into(),
                json: serde_json::json!({ "id": format!("n{n}") }).to_string(),
                frame_id: "1:1".into(),
                main_frame: true,
                origin: Some("https://chat.example".into()),
            },
        };
        for n in 0..=REFUSAL_LIMIT + 1 {
            if n == REFUSAL_LIMIT + 1 {
                epoch.store(2, Ordering::SeqCst);
            }
            bus.publish(notification(n));
        }
        let drained = events.drain_stamped();
        assert!(
            matches!(drained[0].0, EngineEvent::EventsDropped { .. }),
            "{:?}",
            drained[0]
        );
        assert_eq!(
            drained[0].1.as_deref(),
            Some("e2"),
            "an older refusal pushed out of the full lane keeps the newest drop's stamp"
        );
    }

    #[test]
    fn every_subscriber_gets_every_event() {
        let bus = EventBus::new();
        let first = bus.subscribe();
        let second = bus.subscribe();
        bus.publish(EngineEvent::Started);
        assert_eq!(first.drain(), vec![EngineEvent::Started]);
        assert_eq!(second.drain(), vec![EngineEvent::Started]);
        drop(second);
        bus.publish(EngineEvent::QuitCancelled);
        assert_eq!(bus.subscriber_count(), 1);
        assert_eq!(first.try_next(), Some(EngineEvent::QuitCancelled));
        assert_eq!(bus.published(), 2);
    }

    #[test]
    fn wake_hook_fires_once_per_empty_to_ready_edge() {
        let bus = EventBus::new();
        let events = bus.subscribe();
        let wakes = Arc::new(AtomicUsize::new(0));
        let counter = wakes.clone();
        events.set_wake_hook(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        });
        bus.publish(EngineEvent::Started);
        bus.publish(EngineEvent::QuitCancelled);
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
        events.drain();
        bus.publish(EngineEvent::WillShutDown);
        assert_eq!(wakes.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn stream_ends_after_close_and_drain() {
        let bus = EventBus::new();
        let mut events = bus.subscribe();
        bus.publish(EngineEvent::Started);
        bus.close();
        bus.publish(EngineEvent::QuitCancelled);
        assert_eq!(block_on(events.next()), Some(EngineEvent::Started));
        assert_eq!(block_on(events.next()), None);
        assert!(events.is_finished());
    }

    #[test]
    fn stream_wakes_a_waiting_task_from_another_thread() {
        let bus = EventBus::new();
        let mut events = bus.subscribe();
        let sender = bus;
        let thread = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(20));
            sender.publish(EngineEvent::TabWillClose { tab: tab(9) });
        });
        assert_eq!(
            block_on(events.next()),
            Some(EngineEvent::TabWillClose { tab: tab(9) })
        );
        thread.join().unwrap();
    }

    #[test]
    fn scroll_acks_keep_every_first_update_in_order() {
        let bus = EventBus::new();
        let events = bus.subscribe();
        let view = NativeViewHandle(8 as *mut _).token();
        let ack = |ack, consumed| EngineEvent::PageScroll {
            view,
            ack,
            consumed,
        };
        let sent = vec![
            ack(PageScrollAck::Begin, true),
            ack(PageScrollAck::Update, true),
            ack(PageScrollAck::Update, false),
            ack(PageScrollAck::Begin, true),
            ack(PageScrollAck::Update, false),
        ];
        for event in sent.clone() {
            bus.publish(event);
        }
        assert_eq!(events.drain(), sent);
    }

    #[test]
    fn page_messages_stay_inside_the_byte_budget() {
        let bus = EventBus::with_limits(64, 3000);
        let events = bus.subscribe();
        let tab = tab(1);
        let big = |kind: &str| EngineEvent::PageMessage {
            tab,
            message: PageMessage {
                kind: kind.into(),
                json: "x".repeat(1000),
                frame_id: String::new(),
                main_frame: true,
                origin: None,
            },
        };
        for _ in 0..5 {
            bus.publish(big("nowPlaying"));
        }
        bus.publish(EngineEvent::TabWillClose { tab });
        let drained = events.drain();
        assert_eq!(
            drained[0],
            EngineEvent::EventsDropped {
                count: 3,
                resync: false
            }
        );
        assert_eq!(drained.len(), 4);
        assert_eq!(drained[3], EngineEvent::TabWillClose { tab });
        bus.publish(big("nowPlaying"));
        assert_eq!(events.drain().len(), 1);
    }

    #[test]
    fn large_shares_count_against_the_byte_budget_and_small_requests_still_arrive() {
        let bus = EventBus::with_limits(64, 4000);
        let events = bus.subscribe();
        let tab = tab(1);
        bus.publish(EngineEvent::PageMessage {
            tab,
            message: PageMessage {
                kind: "nowPlaying".into(),
                json: "x".repeat(3000),
                frame_id: String::new(),
                main_frame: true,
                origin: None,
            },
        });
        bus.publish(EngineEvent::ShareFromContextMenu {
            tab,
            share: serde_json::json!({ "kind": "image", "image": "x".repeat(SMALL_EVENT_BYTES + 1) }),
        });
        let command = EngineEvent::ContextMenuCommand {
            tab,
            item: "search".into(),
            text: "y".repeat(2000),
            modifiers: Value::Null,
        };
        bus.publish(command.clone());
        let drained = events.drain();
        assert_eq!(
            drained[0],
            EngineEvent::EventsDropped {
                count: 1,
                resync: false
            }
        );
        assert!(
            !drained
                .iter()
                .any(|event| matches!(event, EngineEvent::ShareFromContextMenu { .. }))
        );
        assert_eq!(drained.last(), Some(&command));
    }

    #[test]
    fn a_dropped_notification_request_comes_back_as_a_refusal_for_its_frame() {
        let bus = EventBus::with_limits(64, 2000);
        let events = bus.subscribe();
        let tab = tab(1);
        let message = |kind: &str, json: String| EngineEvent::PageMessage {
            tab,
            message: PageMessage {
                kind: kind.into(),
                json,
                frame_id: "4:9".into(),
                main_frame: false,
                origin: Some("https://chat.example".into()),
            },
        };
        bus.publish(message("nowPlaying", "x".repeat(1900)));
        bus.publish(message(
            "notification",
            serde_json::json!({ "id": "4:9:1", "title": "t", "body": "b".repeat(500) }).to_string(),
        ));
        let drained = events.drain();
        assert_eq!(drained.get(1), Some(&refused(tab, "4:9", "4:9:1")));
        let bus = EventBus::with_capacity(1);
        let events = bus.subscribe();
        for n in 0..6 {
            bus.publish(EngineEvent::TabWillClose { tab });
            bus.publish(message(
                "notification",
                serde_json::json!({ "id": format!("4:9:{n}") }).to_string(),
            ));
        }
        let refused = events
            .drain()
            .into_iter()
            .filter(|event| matches!(event, EngineEvent::NotificationRefused { .. }))
            .count();
        assert!(refused >= 5, "{refused} refusals came back");
    }

    #[test]
    fn refusals_stay_bounded_and_pages_cannot_forge_them() {
        let bus = EventBus::with_capacity(1);
        let events = bus.subscribe();
        let tab = tab(1);
        let message = |kind: &str, n: usize| EngineEvent::PageMessage {
            tab,
            message: PageMessage {
                kind: kind.into(),
                json: serde_json::json!({ "id": format!("4:9:{n}") }).to_string(),
                frame_id: "4:9".into(),
                main_frame: false,
                origin: Some("https://chat.example".into()),
            },
        };
        for n in 0..3000 {
            bus.publish(message("notification", n));
            assert!(
                events.pending() <= 300,
                "{} events queued after {n} requests",
                events.pending()
            );
        }
        let drained = events.drain();
        assert!(
            drained
                .iter()
                .any(|event| *event == refused(tab, "4:9", "4:9:2999")),
            "the newest refusal is kept"
        );
        let bus = EventBus::with_capacity(1);
        let events = bus.subscribe();
        for n in 0..3000 {
            bus.publish(message("notificationRefused", n));
        }
        assert!(
            events.pending() <= 8,
            "{} forged refusals kept",
            events.pending()
        );
    }

    fn refused(tab: EngineTabId, frame: &str, id: &str) -> EngineEvent {
        EngineEvent::NotificationRefused {
            tab,
            frame_id: frame.into(),
            id: id.into(),
        }
    }

    #[test]
    fn a_lost_scroll_ack_holds_back_the_rest_of_that_gesture() {
        let bus = EventBus::with_capacity(1);
        let events = bus.subscribe();
        let view = NativeViewHandle(8 as *mut _).token();
        let ack = |ack, consumed| EngineEvent::PageScroll {
            view,
            ack,
            consumed,
        };
        bus.publish(ack(PageScrollAck::Begin, true));
        bus.publish(ack(PageScrollAck::Update, true));
        assert_eq!(
            events.drain(),
            vec![
                EngineEvent::EventsDropped {
                    count: 1,
                    resync: false
                },
                ack(PageScrollAck::Begin, true),
            ]
        );
        bus.publish(ack(PageScrollAck::Update, false));
        assert!(
            !events
                .drain()
                .iter()
                .any(|event| matches!(event, EngineEvent::PageScroll { .. })),
            "a later update stood in for the lost first one"
        );
        bus.publish(ack(PageScrollAck::Begin, true));
        assert_eq!(events.drain(), vec![ack(PageScrollAck::Begin, true)]);
        bus.publish(ack(PageScrollAck::Update, false));
        assert_eq!(events.drain(), vec![ack(PageScrollAck::Update, false)]);
    }

    #[test]
    fn every_event_keeps_the_stamp_it_was_published_under() {
        let bus = EventBus::with_limits(64, 2000);
        let events = bus.subscribe();
        let current: Arc<parking_lot::Mutex<EventStamp>> = Arc::default();
        let stamp = current.clone();
        events.set_stamp(move || stamp.lock().clone());
        let tab = tab(1);
        let title = |title: &str| EngineEvent::TitleChanged {
            tab,
            title: title.into(),
        };
        *current.lock() = Some(Arc::from("first"));
        bus.publish(EngineEvent::QuitCancelled);
        bus.publish(title("a"));
        *current.lock() = Some(Arc::from("second"));
        bus.publish(title("b"));
        let message = |kind: &str, json: String| EngineEvent::PageMessage {
            tab,
            message: PageMessage {
                kind: kind.into(),
                json,
                frame_id: "4:9".into(),
                main_frame: false,
                origin: Some("https://chat.example".into()),
            },
        };
        bus.publish(message("nowPlaying", "x".repeat(1900)));
        *current.lock() = Some(Arc::from("third"));
        bus.publish(message(
            "notification",
            serde_json::json!({ "id": "4:9:1", "title": "t", "body": "b".repeat(500) }).to_string(),
        ));
        *current.lock() = None;
        let stamped = events.drain_stamped();
        let of = |stamp: &str| Some(Arc::<str>::from(stamp));
        let stamp_of = |wanted: fn(&EngineEvent) -> bool| {
            stamped
                .iter()
                .find(|(event, _)| wanted(event))
                .map(|(_, stamp)| stamp.clone())
        };
        assert_eq!(
            stamp_of(|e| matches!(e, EngineEvent::QuitCancelled)),
            Some(of("first"))
        );
        assert_eq!(
            stamp_of(|e| matches!(e, EngineEvent::TitleChanged { .. })),
            Some(of("second"))
        );
        assert_eq!(
            stamp_of(|e| matches!(e, EngineEvent::NotificationRefused { .. })),
            Some(of("third"))
        );
        assert_eq!(
            stamp_of(|e| matches!(e, EngineEvent::EventsDropped { .. })),
            Some(of("third"))
        );
    }

    #[test]
    fn a_stamp_hook_that_publishes_never_deadlocks_the_bus() {
        let bus = Arc::new(EventBus::with_capacity(16));
        let events = bus.subscribe();
        let again = Arc::downgrade(&bus);
        let once = Arc::new(std::sync::atomic::AtomicBool::new(false));
        events.set_stamp(move || {
            if !once.swap(true, Ordering::SeqCst)
                && let Some(bus) = again.upgrade()
            {
                bus.publish(EngineEvent::QuitCancelled);
            }
            None
        });
        let (done, finished) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            bus.publish(EngineEvent::WillShutDown);
            let _ = done.send(());
        });
        assert!(
            finished
                .recv_timeout(std::time::Duration::from_secs(5))
                .is_ok(),
            "a publish from inside the stamp hook deadlocked the bus"
        );
        assert_eq!(events.pending(), 2);
    }

    #[test]
    fn taps_see_every_event_as_it_is_published() {
        let bus = EventBus::with_capacity(1);
        let events = bus.subscribe();
        let seen = Arc::new(AtomicUsize::new(0));
        let counter = seen.clone();
        events.set_tap(move |event| {
            if matches!(event, EngineEvent::WillShutDown) {
                counter.fetch_add(1, Ordering::SeqCst);
            }
        });
        bus.publish(EngineEvent::QuitCancelled);
        bus.publish(EngineEvent::WillShutDown);
        assert_eq!(seen.load(Ordering::SeqCst), 1);
        assert_eq!(events.pending(), 2);
    }

    #[test]
    fn events_report_their_tab_and_window() {
        let event = EngineEvent::TabInserted {
            window: window(2),
            tab: tab(3),
            opener: None,
            disposition: "foreground".into(),
        };
        assert_eq!(event.tab(), Some(tab(3)));
        assert_eq!(event.window(), Some(window(2)));
        assert_eq!(EngineEvent::Started.tab(), None);
    }

    #[test]
    fn wake_hooks_may_subscribe_and_publish_without_deadlocking() {
        let bus = EventBus::new();
        let events = bus.subscribe();
        let inner = bus.clone();
        let extra = Arc::new(Mutex::new(Vec::new()));
        let keep = extra.clone();
        events.set_wake_hook(move || {
            keep.lock().push(inner.subscribe());
            inner.publish(EngineEvent::QuitCancelled);
        });
        bus.publish(EngineEvent::Started);
        assert_eq!(
            events.drain(),
            vec![EngineEvent::Started, EngineEvent::QuitCancelled]
        );
        assert_eq!(extra.lock().len(), 1);
    }

    #[test]
    fn subscribing_after_close_ends_at_once() {
        let bus = EventBus::new();
        bus.close();
        let mut late = bus.subscribe();
        bus.publish(EngineEvent::Started);
        assert_eq!(block_on(late.next()), None);
        assert_eq!(bus.subscriber_count(), 0);
        assert!(bus.is_closed());
    }

    #[test]
    fn a_finished_stream_never_receives_more() {
        let bus = EventBus::new();
        let mut events = bus.subscribe();
        let publisher = bus.clone();
        bus.close();
        publisher.publish(EngineEvent::QuitCancelled);
        assert_eq!(block_on(events.next()), None);
        assert_eq!(events.try_next(), None);
    }

    #[test]
    fn close_wakes_hooks_outside_the_registry_lock() {
        let bus = EventBus::new();
        let events = bus.subscribe();
        let inner = bus.clone();
        let late = Arc::new(Mutex::new(None));
        let keep = late.clone();
        events.set_wake_hook(move || {
            *keep.lock() = Some(inner.subscribe());
        });
        bus.close();
        assert!(
            late.lock()
                .as_ref()
                .is_some_and(EventSubscription::is_finished)
        );
    }

    #[test]
    fn dropped_subscriptions_unlink_immediately() {
        let bus = EventBus::new();
        let first = bus.subscribe();
        bus.publish(EngineEvent::Started);
        assert_eq!(bus.subscriber_count(), 1);
        drop(first);
        assert_eq!(bus.subscriber_count(), 0);
        assert!(!bus.has_subscribers());
    }

    #[test]
    fn a_stalled_subscriber_is_told_to_resync_instead_of_growing() {
        let bus = EventBus::with_capacity(4);
        let stalled = bus.subscribe();
        for n in 0..100u64 {
            bus.publish(EngineEvent::TabWillClose { tab: tab(n + 1) });
        }
        assert!(stalled.queue.state.lock().live <= 16);
        let drained = stalled.drain();
        assert!(matches!(
            drained[0],
            EngineEvent::EventsDropped { resync: true, .. }
        ));
        let EngineEvent::EventsDropped { count, .. } = drained[0] else {
            unreachable!()
        };
        assert_eq!(count as usize + drained.len() - 1, 100);
    }

    fn permission(tab_raw: u64, id: &str) -> EngineEvent {
        EngineEvent::PermissionRequested {
            tab: Some(tab(tab_raw)),
            request: PermissionRequest {
                id: id.into(),
                ..PermissionRequest::default()
            },
        }
    }

    #[test]
    fn a_publish_racing_close_never_reopens_a_prompt() {
        let bus = Arc::new(EventBus::with_capacity(16));
        let events = bus.subscribe();
        let closing = Arc::downgrade(&bus);
        events.set_stamp(move || {
            if let Some(bus) = closing.upgrade() {
                bus.close();
            }
            None
        });
        bus.publish(permission(3, "p1"));
        assert!(
            bus.open_prompts().is_empty(),
            "a prompt published while the bus closed was left open"
        );
    }

    #[test]
    fn a_recovered_prompt_keeps_the_stamp_it_was_published_under() {
        let bus = EventBus::with_capacity(16);
        let events = bus.subscribe();
        events.set_stamp(|| Some(Arc::from("asked")));
        bus.publish(permission(3, "p1"));
        assert_eq!(
            bus.open_prompts_stamped(),
            vec![(permission(3, "p1"), Some(Arc::<str>::from("asked")))]
        );
    }

    #[test]
    fn prompts_dropped_by_an_overflow_stay_answerable() {
        let bus = EventBus::with_capacity(2);
        let stalled = bus.subscribe();
        bus.publish(EngineEvent::ConfirmCloseWithDownloads {
            window: window(1),
            count: 2,
            request: 7,
        });
        bus.publish(permission(3, "p1"));
        bus.publish(permission(4, "p2"));
        for n in 0..40u64 {
            bus.publish(EngineEvent::TabWillClose { tab: tab(100 + n) });
        }
        assert!(matches!(
            stalled.drain()[0],
            EngineEvent::EventsDropped { resync: true, .. }
        ));
        assert_eq!(
            bus.open_prompts(),
            vec![
                EngineEvent::ConfirmCloseWithDownloads {
                    window: window(1),
                    count: 2,
                    request: 7
                },
                permission(3, "p1"),
                permission(4, "p2"),
            ]
        );
        bus.publish(EngineEvent::PermissionDismissed {
            request_id: "p1".into(),
        });
        bus.publish(EngineEvent::TabWillClose { tab: tab(4) });
        assert_eq!(
            bus.settle_prompt(&PromptKey::CloseWithDownloads(7))
                .and_then(|event| event.window()),
            Some(window(1))
        );
        assert!(bus.open_prompts().is_empty());
        assert_eq!(bus.settle_prompt(&PromptKey::CloseWithDownloads(7)), None);
    }

    #[test]
    fn a_system_quit_dropped_by_an_overflow_stays_open_until_answered() {
        use crate::BrowserEngine;
        let engine = crate::MockBrowserEngine::with_bus(EventBus::with_capacity(2));
        let stalled = engine.events().subscribe();
        let asked = EngineEvent::MenuCommand {
            command: "terminateRequested".into(),
            arg: None,
        };
        engine.emit(asked);
        for n in 0..40u64 {
            engine.emit(EngineEvent::TabWillClose { tab: tab(100 + n) });
            engine.emit(EngineEvent::WindowClosed {
                window: window(n + 1),
            });
        }
        assert!(matches!(
            stalled.drain()[0],
            EngineEvent::EventsDropped { resync: true, .. }
        ));
        assert_eq!(
            engine.events().open_prompts(),
            vec![EngineEvent::MenuCommand {
                command: "terminateRequested".into(),
                arg: Some(format!("{UNNUMBERED_QUIT_PREFIX}1")),
            }],
            "the ledger stamps an unnumbered request with its own identity"
        );
        engine.answer_terminate(false).expect("answered");
        assert!(engine.events().open_prompts().is_empty());
    }

    #[test]
    fn queued_prompts_count_against_the_byte_budget() {
        let bus = EventBus::with_limits(1024, 64 * 1024);
        let stalled = bus.subscribe();
        for n in 0..40u64 {
            bus.publish(EngineEvent::PermissionRequested {
                tab: None,
                request: PermissionRequest {
                    id: format!("p{n}"),
                    origin: "x".repeat(8 * 1024),
                    ..PermissionRequest::default()
                },
            });
        }
        let drained = stalled.drain();
        assert!(
            matches!(drained[0], EngineEvent::EventsDropped { resync: true, .. }),
            "large queued prompts trip the byte hard limit and resync from the ledger"
        );
        assert!(drained.len() < 40);
        assert_eq!(
            bus.open_prompts().len(),
            40,
            "the ledger still holds every prompt"
        );
    }

    #[test]
    fn large_offers_never_grow_the_ledger_past_its_byte_bound() {
        let bus = EventBus::new();
        for n in 0..40 {
            bus.publish(EngineEvent::TabOffered {
                offer: TabOffer {
                    id: format!("offered:{n}"),
                    url: "x".repeat(1024 * 1024),
                    ..TabOffer::default()
                },
            });
        }
        let open = bus.open_prompts();
        assert!(open.len() <= OPEN_PROMPT_BYTES / (1024 * 1024));
        assert!(
            matches!(open.last(), Some(EngineEvent::TabOffered { offer }) if offer.id == "offered:39"),
            "the newest offers stay"
        );
    }

    #[test]
    fn a_large_prompt_is_never_dropped_alone_by_the_soft_byte_limit() {
        let bus = EventBus::with_limits(1024, 128 * 1024);
        let stalled = bus.subscribe();
        bus.publish(EngineEvent::PageMessage {
            tab: tab(1),
            message: PageMessage {
                kind: "k".into(),
                json: "x".repeat(100 * 1024),
                frame_id: String::new(),
                main_frame: true,
                origin: None,
            },
        });
        let mut prompt = AutofillPrompt {
            id: 2,
            ..AutofillPrompt::default()
        };
        prompt
            .extra
            .insert("lines".into(), Value::Array(vec![Value::Null; 10_000]));
        let shown = EngineEvent::AutofillPrompt {
            window: window(1),
            tab: tab(1),
            prompt,
        };
        bus.publish(shown.clone());
        let closed = EngineEvent::CastDialog {
            tab: Some(tab(1)),
            dialog: CastDialog {
                id: 3,
                open: false,
                sinks: vec![
                    CastSink {
                        name: "x".repeat(100),
                        ..CastSink::default()
                    };
                    1024
                ],
                ..CastDialog::default()
            },
        };
        bus.publish(closed.clone());
        let drained = stalled.drain();
        assert!(drained.contains(&shown), "the prompt waits in the queue");
        assert!(drained.contains(&closed), "so does a cast dialog closing");
    }

    #[test]
    fn a_full_ledger_still_holds_the_open_quit() {
        let bus = EventBus::new();
        for request in 0..OPEN_PROMPT_LIMIT as u64 {
            bus.publish(EngineEvent::ConfirmCloseWithDownloads {
                window: window(1),
                count: 1,
                request,
            });
        }
        bus.publish(quit_asked(Some("1")));
        assert_eq!(bus.open_quit_attempt(), Some(Some("1".into())));
        assert_eq!(bus.open_prompts().len(), OPEN_PROMPT_LIMIT + 1);
    }

    fn quit_asked(attempt: Option<&str>) -> EngineEvent {
        EngineEvent::MenuCommand {
            command: "terminateRequested".into(),
            arg: attempt.map(str::to_owned),
        }
    }

    fn quit_unanswered(attempt: Option<&str>) -> EngineEvent {
        EngineEvent::MenuCommand {
            command: "terminateUnanswered".into(),
            arg: attempt.map(str::to_owned),
        }
    }

    #[test]
    fn a_cancelled_or_unanswered_quit_leaves_the_ledger() {
        let bus = EventBus::new();
        bus.publish(quit_asked(None));
        bus.publish(EngineEvent::QuitCancelled);
        assert!(
            bus.open_prompts().is_empty(),
            "a resync never asks a cancelled quit again"
        );
        bus.publish(quit_asked(Some("3")));
        assert_eq!(bus.open_quit_attempt(), Some(Some("3".into())));
        bus.publish(quit_unanswered(Some("3")));
        assert!(bus.open_prompts().is_empty());
        assert_eq!(bus.open_quit_attempt(), None);
        bus.publish(quit_asked(None));
        bus.publish(quit_unanswered(None));
        assert!(bus.open_prompts().is_empty());
    }

    #[test]
    fn a_numbered_notice_never_ends_an_unnumbered_quit() {
        let bus = EventBus::new();
        bus.publish(quit_asked(None));
        bus.publish(quit_unanswered(Some("4")));
        assert_eq!(bus.open_quit_attempt(), Some(Some("~1".into())));
        bus.publish(quit_unanswered(None));
        assert_eq!(bus.open_quit_attempt(), None);
    }

    #[test]
    fn an_unanswered_notice_for_an_older_attempt_keeps_the_newer_quit_open() {
        let bus = EventBus::new();
        bus.publish(quit_asked(Some("4")));
        bus.publish(quit_asked(Some("5")));
        bus.publish(quit_unanswered(Some("4")));
        assert_eq!(bus.open_prompts(), vec![quit_asked(Some("5"))]);
        assert_eq!(bus.open_quit_attempt(), Some(Some("5".into())));
    }

    #[test]
    fn prompts_follow_their_window_and_their_open_flag() {
        let bus = EventBus::new();
        bus.publish(EngineEvent::ConfirmCloseWithDownloads {
            window: window(2),
            count: 1,
            request: 1,
        });
        bus.publish(EngineEvent::DeviceChooser {
            tab: Some(tab(1)),
            chooser: DeviceChooser {
                id: 5,
                open: true,
                ..DeviceChooser::default()
            },
        });
        bus.publish(EngineEvent::DeviceChooser {
            tab: Some(tab(1)),
            chooser: DeviceChooser {
                id: 5,
                open: true,
                options: vec![DeviceOption::default()],
                ..DeviceChooser::default()
            },
        });
        assert_eq!(bus.open_prompts().len(), 2);
        bus.publish(EngineEvent::WindowClosed { window: window(2) });
        bus.publish(EngineEvent::DeviceChooser {
            tab: Some(tab(1)),
            chooser: DeviceChooser {
                id: 5,
                open: false,
                ..DeviceChooser::default()
            },
        });
        assert!(bus.open_prompts().is_empty());
        bus.publish(permission(1, ""));
        assert!(bus.open_prompts().is_empty());
        bus.publish(EngineEvent::ConfirmCloseWithDownloads {
            window: window(3),
            count: 1,
            request: 99,
        });
        for n in 0..(OPEN_PROMPT_LIMIT as u64 + 5) {
            bus.publish(permission(n + 10, &format!("p{n}")));
        }
        let open = bus.open_prompts();
        assert_eq!(open.len(), OPEN_PROMPT_LIMIT);
        assert_eq!(
            open[0].prompt(),
            Some(PromptKey::CloseWithDownloads(99)),
            "a window waiting on its answer is never evicted"
        );
        assert_eq!(open[1].prompt(), Some(PromptKey::Permission("p6".into())));
        for n in 0..(OPEN_PROMPT_LIMIT as u64 + 3) {
            bus.publish(EngineEvent::ConfirmCloseWithDownloads {
                window: window(4),
                count: 1,
                request: 1000 + n,
            });
        }
        let open = bus.open_prompts();
        assert!(
            open.iter()
                .all(|event| matches!(event, EngineEvent::ConfirmCloseWithDownloads { .. }))
        );
        assert_eq!(
            open.len(),
            OPEN_PROMPT_LIMIT,
            "unanswered confirmations never grow the ledger past its limit"
        );
        assert_eq!(
            open.last().and_then(EngineEvent::prompt),
            Some(PromptKey::CloseWithDownloads(
                1000 + OPEN_PROMPT_LIMIT as u64 - 2
            )),
            "the newest confirmations past the limit aren't held"
        );
        bus.close();
        assert!(bus.open_prompts().is_empty());
        bus.publish(permission(1, "late"));
        assert!(bus.open_prompts().is_empty());
    }

    #[test]
    fn every_subscriber_sees_events_in_the_order_the_ledger_did() {
        let bus = EventBus::new();
        let first = bus.subscribe();
        let second = bus.subscribe();
        let publisher = bus.clone();
        first.set_wake_hook(move || {
            if publisher
                .open_prompts()
                .iter()
                .any(|e| e.prompt() == Some(PromptKey::Permission("p".into())))
            {
                publisher.publish(EngineEvent::PermissionDismissed {
                    request_id: "p".into(),
                });
            }
        });
        bus.publish(permission(1, "p"));
        let order = |events: Vec<EngineEvent>| {
            events
                .iter()
                .map(|event| matches!(event, EngineEvent::PermissionRequested { .. }))
                .collect::<Vec<_>>()
        };
        assert_eq!(order(first.drain()), vec![true, false]);
        assert_eq!(order(second.drain()), vec![true, false]);
        assert!(bus.open_prompts().is_empty());
    }

    #[test]
    fn a_panicking_hook_cannot_stop_teardown() {
        let bus = EventBus::new();
        let first = bus.subscribe();
        let second = bus.subscribe();
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        first.set_wake_hook(|| panic!("hook failure"));
        second.set_wake_hook(move || {
            seen.fetch_add(1, Ordering::SeqCst);
        });
        bus.publish(EngineEvent::Started);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        second.drain();
        first.drain();
        bus.close();
        assert!(first.is_finished());
        assert!(second.is_finished());
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn heavy_publish_load_stays_bounded() {
        let bus = EventBus::with_capacity(64);
        let events = bus.subscribe();
        for n in 0..100_000u64 {
            bus.publish(EngineEvent::ProgressChanged {
                tab: tab(n % 16 + 1),
                progress: n as f64,
            });
        }
        assert!(events.queue.state.lock().slots.len() <= 16 * 2 + 33);
        let drained = events.drain();
        assert_eq!(drained.len(), 16);
        assert!(
            drained
                .iter()
                .all(|event| matches!(event, EngineEvent::ProgressChanged { .. }))
        );
        assert_eq!(
            drained.last(),
            Some(&EngineEvent::ProgressChanged {
                tab: tab(16),
                progress: 99_999.0
            })
        );
    }

    #[test]
    fn document_commit_settles_only_that_tabs_external_app_prompts_even_across_overflow() {
        let bus = EventBus::with_capacity(4);
        let events = bus.subscribe();
        bus.publish(EngineEvent::ExternalAppRequest {
            tab: tab(1),
            request: serde_json::json!({ "id": "x1", "app": "Zoom", "title": "Open Zoom?" }),
        });
        bus.publish(EngineEvent::PermissionRequested {
            tab: Some(tab(1)),
            request: PermissionRequest {
                id: "p1".into(),
                origin: "https://a.test".into(),
                permissions: vec!["camera".into()],
                ..Default::default()
            },
        });
        bus.publish(EngineEvent::ExternalAppRequest {
            tab: tab(2),
            request: serde_json::json!({ "id": "x2", "app": "Slack", "title": "Open Slack?" }),
        });
        bus.publish(EngineEvent::DocumentCommitted { tab: tab(1) });
        for n in 0..32u64 {
            bus.publish(EngineEvent::TabWillClose { tab: tab(100 + n) });
        }
        let drained = events.drain();
        assert!(
            matches!(
                drained.first(),
                Some(EngineEvent::EventsDropped { resync: true, .. })
            ),
            "overflow should trigger resync and drop DocumentCommitted from the queue"
        );
        assert!(!bus.has_open_prompt(&PromptKey::ExternalApp("x1".into())));
        assert!(bus.has_open_prompt(&PromptKey::Permission("p1".into())));
        assert!(bus.has_open_prompt(&PromptKey::ExternalApp("x2".into())));
        bus.publish(EngineEvent::ExternalAppRequest {
            tab: tab(1),
            request: serde_json::json!({ "id": "x3", "app": "Zoom", "title": "Open Zoom?" }),
        });
        assert!(bus.has_open_prompt(&PromptKey::ExternalApp("x3".into())));
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UrlSender {
    pub bundle_id: Option<String>,
    pub app_name: Option<String>,
}
