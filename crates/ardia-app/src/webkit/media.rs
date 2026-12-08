use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use ardia_state::TabId;
use ardia_ui::host_data::HostTopics;
use ardia_ui::media::session::MediaCommand;
use serde_json::Value;

use super::services::{self, PageMessage, js_string};
use crate::coordinator::AppCoordinator;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SightAction {
    None,
    Open,
    Close,
    HeldForFullScreen,
    CloseHeldForFullScreen,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reported {
    pub close_again: bool,
    pub held_now: bool,
    pub reopened_next_video: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PipReport {
    pub active: bool,
    pub unloaded: bool,
    pub ended: bool,
}

pub fn pip_report(data: &Value) -> Option<PipReport> {
    let active = data.get("active")?.as_bool()?;
    let unloaded = match data.get("unloaded") {
        None => false,
        Some(flag) => flag.as_bool()?,
    };
    let ended = match data.get("ended") {
        None => false,
        Some(flag) => flag.as_bool()?,
    };
    Some(PipReport {
        active,
        unloaded,
        ended,
    })
}

pub const PIP_RETURN_POLL_MS: u64 = 16;
pub const PIP_RETURN_MAX_RETRIES: u8 = 15;
pub const NOT_READY_RETRY_MS: u64 = 250;
pub const NOT_READY_MAX_RETRIES: u8 = 8;

pub fn should_defer_pip_close(
    shown_in_window: Option<bool>,
    held_in_full_screen: Option<bool>,
    view_seen: bool,
    pip_open: bool,
    retries: u8,
) -> bool {
    shown_in_window == Some(true)
        && held_in_full_screen.is_none()
        && !view_seen
        && pip_open
        && retries < PIP_RETURN_MAX_RETRIES
}

pub fn full_screen_on(state: isize) -> bool {
    matches!(state, 1 | 2)
}

pub fn tab_in_sight(
    shown_in_window: Option<bool>,
    held_in_full_screen: Option<bool>,
    hosted: bool,
    window_seen: Option<bool>,
    view_seen: impl FnOnce() -> bool,
) -> Option<bool> {
    if let Some(full_screen_window_seen) = held_in_full_screen {
        return Some(full_screen_window_seen);
    }
    match shown_in_window {
        Some(false) => Some(false),
        Some(true) if hosted => window_seen,
        Some(true) => Some(window_seen.unwrap_or_else(view_seen)),
        None => Some(view_seen()),
    }
}

#[derive(Debug, Default)]
pub struct WindowSights {
    seen: HashMap<usize, bool>,
}

impl WindowSights {
    pub fn note(&mut self, window: usize, shows: bool) {
        self.seen.insert(window, shows);
    }

    pub fn forget(&mut self, window: usize) {
        self.seen.remove(&window);
    }

    pub fn seen(&self, window: usize) -> bool {
        self.seen.get(&window).copied().unwrap_or(true)
    }
}

pub const PICTURE_IN_PICTURE_FRAME_LIMIT: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PipClose {
    Dismissed,
    Ended,
    Unloaded,
}

pub fn pick_pip_frame(
    automatic: bool,
    selected: Option<&str>,
    awaiting_frame: Option<&str>,
    last_playing_video: Option<&str>,
    playing_videos: &HashSet<String>,
) -> Option<String> {
    if !automatic {
        return selected.map(str::to_owned);
    }
    if let Some(frame) = awaiting_frame
        .filter(|frame| !frame.is_empty())
        .filter(|frame| playing_videos.contains(*frame))
    {
        return Some(frame.to_owned());
    }
    if let Some(frame) = selected.filter(|frame| playing_videos.contains(*frame)) {
        return Some(frame.to_owned());
    }
    if let Some(frame) = last_playing_video.filter(|frame| playing_videos.contains(*frame)) {
        return Some(frame.to_owned());
    }
    if let Some(frame) = playing_videos.iter().next() {
        return Some(frame.clone());
    }
    selected.map(str::to_owned)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AutoPipAnswer {
    Opened,
    NotReady,
    NothingPlaying,
    Failed,
}

fn auto_pip_answer(answer: Option<&Value>) -> AutoPipAnswer {
    if answer_opened(answer) {
        AutoPipAnswer::Opened
    } else if answer.and_then(Value::as_str) == Some("notReady") {
        AutoPipAnswer::NotReady
    } else if answer.and_then(Value::as_str) == Some("nothingPlaying") {
        AutoPipAnswer::NothingPlaying
    } else {
        AutoPipAnswer::Failed
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutoPip {
    seen: bool,
    auto_opened: bool,
    reported_active: bool,
    full_screen: bool,
    settling_from_full_screen: bool,
    seen_in_full_screen: bool,
    open_requests: u64,
    held_until_back: bool,
    awaiting_next_play_frame: Option<String>,
    awaiting_next_video_after_end: bool,
    pending_next_video_reopen_request: Option<u64>,
    not_ready_retries: u8,
    close_asked: bool,
    held_while_away: bool,
    cancelled_request: Option<u64>,
    following_tab: Option<TabId>,
    picture_in_picture_frames: HashSet<String>,
}

impl Default for AutoPip {
    fn default() -> Self {
        AutoPip {
            seen: true,
            auto_opened: false,
            reported_active: false,
            full_screen: false,
            settling_from_full_screen: false,
            seen_in_full_screen: false,
            open_requests: 0,
            held_until_back: false,
            awaiting_next_play_frame: None,
            awaiting_next_video_after_end: false,
            pending_next_video_reopen_request: None,
            not_ready_retries: 0,
            close_asked: false,
            held_while_away: false,
            cancelled_request: None,
            following_tab: None,
            picture_in_picture_frames: HashSet::new(),
        }
    }
}

impl AutoPip {
    pub fn opens_over_full_screen(&self) -> bool {
        self.full_screen && self.seen_in_full_screen
    }

    pub fn open_requests(&self) -> u64 {
        self.open_requests
    }

    pub fn held_until_back(&self) -> bool {
        self.held_until_back
    }

    pub fn awaiting_next_play(&self) -> bool {
        self.awaiting_next_play_frame.is_some()
    }

    pub fn awaiting_next_play_frame(&self) -> Option<&str> {
        self.awaiting_next_play_frame
            .as_deref()
            .filter(|frame| !frame.is_empty())
    }

    pub fn active_or_opening(&self) -> bool {
        self.reported_active || self.auto_opened
    }

    pub fn reported_active(&self) -> bool {
        self.reported_active
    }

    pub fn picture_in_picture_frame_count(&self) -> usize {
        self.picture_in_picture_frames.len()
    }

    pub fn picture_in_picture_frames(&self) -> impl Iterator<Item = &str> {
        self.picture_in_picture_frames.iter().map(String::as_str)
    }

    pub fn committed(&mut self) {
        self.auto_opened = false;
        self.cancelled_request = None;
        self.awaiting_next_play_frame = None;
        self.awaiting_next_video_after_end = false;
        self.pending_next_video_reopen_request = None;
        self.not_ready_retries = 0;
    }

    pub fn clear_pending_reopen_for_frame(&mut self, frame: &str) -> bool {
        if self.awaiting_next_play_frame.as_deref() == Some(frame) {
            self.awaiting_next_play_frame = None;
            self.awaiting_next_video_after_end = false;
            self.pending_next_video_reopen_request = None;
            self.not_ready_retries = 0;
            return true;
        }
        false
    }

    pub fn report(&mut self, data: &Value, frame: &str) -> Option<(bool, Reported)> {
        let report = pip_report(data)?;
        if !report.active && report.unloaded {
            self.clear_pending_reopen_for_frame(frame);
        }
        let active = self.picture_in_picture(frame, report.active)?;
        let close = if report.unloaded {
            PipClose::Unloaded
        } else if report.ended {
            PipClose::Ended
        } else {
            PipClose::Dismissed
        };
        Some((
            active,
            self.reported_close_in_frame(active, close, Some(frame)),
        ))
    }

    pub fn page_full_screen(&mut self, on: bool, tab: &TabId) {
        if self.following_tab.as_ref() != Some(tab) {
            self.following_tab = Some(tab.clone());
            self.settling_from_full_screen = false;
        } else if on == self.full_screen {
            return;
        } else {
            self.settling_from_full_screen = !on
                && (self.full_screen || self.settling_from_full_screen)
                && !self.auto_opened
                && !self.reported_active;
        }
        self.full_screen = on;
        self.seen_in_full_screen = false;
    }

    pub fn answered(&mut self, request: u64, opened: bool) {
        self.answered_with_retry(request, opened, false);
    }

    pub fn answered_with_retry(&mut self, request: u64, opened: bool, not_ready: bool) -> bool {
        self.answered_with_retry_in_frame(request, opened, not_ready, None)
    }

    pub fn answered_with_retry_in_frame(
        &mut self,
        request: u64,
        opened: bool,
        not_ready: bool,
        frame: Option<&str>,
    ) -> bool {
        let answer = if opened {
            AutoPipAnswer::Opened
        } else if not_ready {
            AutoPipAnswer::NotReady
        } else {
            AutoPipAnswer::Failed
        };
        self.answered_open_in_frame(request, answer, frame)
    }

    pub fn answered_open_in_frame(
        &mut self,
        request: u64,
        answer: AutoPipAnswer,
        frame: Option<&str>,
    ) -> bool {
        if request != self.open_requests {
            return false;
        }
        if answer == AutoPipAnswer::Opened {
            self.not_ready_retries = 0;
            return false;
        }
        self.auto_opened = false;
        if self.cancelled_request == Some(request) {
            self.cancelled_request = None;
            return false;
        }
        let still_away = !self.seen && !self.reported_active && !self.held_until_back;
        if answer == AutoPipAnswer::NotReady && still_away {
            self.awaiting_next_play_frame = Some(frame.unwrap_or_default().to_owned());
            if self.not_ready_retries < NOT_READY_MAX_RETRIES {
                self.not_ready_retries += 1;
                return true;
            }
            return false;
        }
        if self.pending_next_video_reopen_request == Some(request) {
            self.pending_next_video_reopen_request = None;
            if answer == AutoPipAnswer::NothingPlaying
                && still_away
                && self.awaiting_next_video_after_end
            {
                self.awaiting_next_play_frame = Some(frame.unwrap_or_default().to_owned());
                return false;
            }
            self.awaiting_next_video_after_end = false;
        }
        false
    }

    pub fn sight(
        &mut self,
        now_seen: bool,
        user_in: bool,
        inline: bool,
        enabled: bool,
        playing: bool,
    ) -> SightAction {
        if self.held_until_back {
            if !(now_seen && user_in) {
                return SightAction::None;
            }
            self.held_until_back = false;
        }
        if now_seen && (inline || !self.settling_from_full_screen) {
            self.settling_from_full_screen = false;
            self.held_while_away = false;
            self.seen_in_full_screen = self.full_screen;
            if !self.full_screen {
                self.cancelled_request = None;
            }
        }
        let held = !now_seen
            && ((self.full_screen && !self.seen_in_full_screen) || self.settling_from_full_screen);
        let slipped = held && self.auto_opened;
        let action = self.follow(now_seen || held, enabled, playing);
        if !held || self.held_while_away {
            return action;
        }
        if action == SightAction::Close {
            self.held_while_away = true;
            if !slipped {
                self.close_asked = false;
                return SightAction::None;
            }
            self.cancelled_request = Some(self.open_requests);
            return SightAction::CloseHeldForFullScreen;
        }
        if action != SightAction::None || !enabled || !playing {
            return action;
        }
        self.held_while_away = true;
        SightAction::HeldForFullScreen
    }

    fn follow(&mut self, now_seen: bool, enabled: bool, playing: bool) -> SightAction {
        if now_seen {
            self.awaiting_next_play_frame = None;
            self.awaiting_next_video_after_end = false;
            self.pending_next_video_reopen_request = None;
            self.not_ready_retries = 0;
        }
        if now_seen == self.seen {
            if !now_seen
                && self.awaiting_next_play_frame.is_some()
                && enabled
                && playing
                && !self.reported_active
                && !self.auto_opened
            {
                self.awaiting_next_play_frame = None;
                self.auto_opened = true;
                self.open_requests += 1;
                self.pending_next_video_reopen_request = self
                    .awaiting_next_video_after_end
                    .then_some(self.open_requests);
                return SightAction::Open;
            }
            return SightAction::None;
        }
        self.seen = now_seen;
        if !now_seen {
            if !enabled || !playing || self.reported_active {
                return SightAction::None;
            }
            self.awaiting_next_play_frame = None;
            self.awaiting_next_video_after_end = false;
            self.pending_next_video_reopen_request = None;
            self.auto_opened = true;
            self.open_requests += 1;
            return SightAction::Open;
        }
        if !self.auto_opened && !self.reported_active {
            return SightAction::None;
        }
        self.auto_opened = false;
        self.close_asked = true;
        SightAction::Close
    }

    pub fn note_requested_close(&mut self) {
        if self.reported_active {
            self.close_asked = true;
        }
    }

    pub fn requested_close_failed(&mut self) {
        self.close_asked = false;
    }

    pub fn picture_in_picture(&mut self, frame: &str, active: bool) -> Option<bool> {
        if active {
            if !self.picture_in_picture_frames.contains(frame)
                && self.picture_in_picture_frames.len() >= PICTURE_IN_PICTURE_FRAME_LIMIT
            {
                return None;
            }
            self.picture_in_picture_frames.insert(frame.to_owned());
            self.held_until_back = false;
            return Some(true);
        }
        if !self.picture_in_picture_frames.remove(frame)
            || !self.picture_in_picture_frames.is_empty()
        {
            return None;
        }
        Some(false)
    }

    pub fn reported(&mut self, active: bool, dismissed: bool) -> Reported {
        self.reported_close(
            active,
            if dismissed {
                PipClose::Dismissed
            } else {
                PipClose::Unloaded
            },
        )
    }

    pub fn reported_close(&mut self, active: bool, close: PipClose) -> Reported {
        self.reported_close_in_frame(active, close, None)
    }

    pub fn reported_close_in_frame(
        &mut self,
        active: bool,
        close: PipClose,
        frame: Option<&str>,
    ) -> Reported {
        let mut result = Reported::default();
        if active {
            self.awaiting_next_play_frame = None;
            self.awaiting_next_video_after_end = false;
            self.not_ready_retries = 0;
            if self.pending_next_video_reopen_request.take().is_some() {
                result.reopened_next_video = true;
            }
        }
        if !active && self.reported_active {
            self.auto_opened = false;
            self.cancelled_request = None;
            if !self.close_asked && !self.seen && !self.held_until_back {
                match close {
                    PipClose::Dismissed => {
                        self.held_until_back = true;
                        self.awaiting_next_play_frame = None;
                        self.awaiting_next_video_after_end = false;
                        self.pending_next_video_reopen_request = None;
                        result.held_now = true;
                    }
                    PipClose::Ended => {
                        self.awaiting_next_play_frame = Some(frame.unwrap_or_default().to_owned());
                        self.awaiting_next_video_after_end = true;
                        self.pending_next_video_reopen_request = None;
                    }
                    PipClose::Unloaded => {
                        self.awaiting_next_play_frame = None;
                        self.awaiting_next_video_after_end = false;
                        self.pending_next_video_reopen_request = None;
                        self.not_ready_retries = 0;
                    }
                }
            }
        }
        if active
            && self.cancelled_request == Some(self.open_requests)
            && (self.full_screen || self.settling_from_full_screen)
        {
            self.cancelled_request = None;
            result.close_again = true;
        }
        self.reported_active = active;
        self.close_asked = false;
        result
    }

    pub fn page_gone(&mut self) -> bool {
        let was_active = self.reported_active;
        self.picture_in_picture_frames.clear();
        self.reported_active = false;
        self.auto_opened = false;
        self.awaiting_next_play_frame = None;
        self.awaiting_next_video_after_end = false;
        self.pending_next_video_reopen_request = None;
        self.not_ready_retries = 0;
        self.close_asked = false;
        was_active
    }
}

#[derive(Default)]
struct TabMedia {
    playing: HashSet<String>,
    playing_videos: HashSet<String>,
    last_playing_video_frame: Option<String>,
    rule: AutoPip,
    held_in_sight: bool,
    full_screen_state: isize,
    kept_shown_counted: bool,
    pip_return_retries: u8,
    pip_return_scheduled: bool,
    not_ready_scheduled: bool,
    document_generation: u64,
}

#[derive(Default)]
struct Book {
    tabs: HashMap<TabId, TabMedia>,
}

static BOOK: Mutex<Option<Book>> = Mutex::new(None);

fn with_book<R>(run: impl FnOnce(&mut Book) -> R) -> R {
    let mut slot = BOOK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    run(slot.get_or_insert_with(Book::default))
}

pub fn media_script(action: &str, seconds: f64) -> String {
    let seconds = if seconds.is_finite() { seconds } else { 0.0 };
    format!(
        "window.__ardia && window.__ardia.media({}, {seconds})",
        js_string(action)
    )
}

pub fn pip_script(on: bool, automatic: bool, over_full_screen: bool) -> String {
    format!(
        "window.__ardia ? window.__ardia.pictureInPicture({on}, {automatic}, {over_full_screen}) : false"
    )
}

#[cfg(target_os = "macos")]
mod sight {
    use std::cell::RefCell;
    use std::sync::Once;

    use block2::RcBlock;
    use objc2::msg_send;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2_foundation::{NSArray, NSString};

    use ardia_state::TabId;

    pub fn seen(tab: &TabId) -> bool {
        let Some(web) = crate::webkit::page::web_of(tab) else {
            return false;
        };
        unsafe {
            let hidden: bool = msg_send![&*web, isHiddenOrHasHiddenAncestor];
            if hidden {
                return false;
            }
            let window: Option<Retained<AnyObject>> = msg_send![&*web, window];
            let Some(window) = window else {
                return false;
            };
            if std::env::var_os("ARDIA_BACKGROUND").is_some_and(|v| !v.is_empty() && v != "0") {
                return true;
            }
            let state: usize = msg_send![&*window, occlusionState];
            let miniaturized: bool = msg_send![&*window, isMiniaturized];
            state & (1 << 1) != 0 && !miniaturized
        }
    }

    pub fn full_screen_state(tab: &TabId) -> isize {
        let Some(web) = crate::webkit::page::web_of(tab) else {
            return 0;
        };
        unsafe {
            let answers: bool = msg_send![&*web, respondsToSelector: objc2::sel!(fullscreenState)];
            if !answers {
                return 0;
            }
            msg_send![&*web, fullscreenState]
        }
    }

    pub fn held_in_full_screen(tab: &TabId, state: isize) -> Option<bool> {
        if state == 0 {
            return None;
        }
        let web = crate::webkit::page::web_of(tab)?;
        unsafe {
            let superview: Option<Retained<AnyObject>> = msg_send![&*web, superview];
            let superview = superview?;
            let class = NSString::from_class(superview.class());
            if class.to_string() == "GPUINativeViewContainer" {
                return None;
            }
            let window: Option<Retained<AnyObject>> = msg_send![&*web, window];
            let Some(window) = window else {
                return Some(false);
            };
            let state: usize = msg_send![&*window, occlusionState];
            Some(state & (1 << 1) != 0)
        }
    }

    unsafe extern "C" {
        fn ardia_pip_user_in_another_app() -> bool;
    }

    pub fn user_in() -> bool {
        !unsafe { ardia_pip_user_in_another_app() }
    }

    type SightChanged = std::rc::Rc<dyn Fn(bool)>;

    thread_local! {
        static SIGHTS: RefCell<super::WindowSights> = RefCell::new(super::WindowSights::default());
        static CHANGED: RefCell<Option<SightChanged>> = const { RefCell::new(None) };
    }

    pub fn full_screen_changed() {
        let changed = CHANGED.with(|changed| changed.borrow().clone());
        if let Some(changed) = changed {
            changed(false);
        }
    }

    fn background() -> bool {
        std::env::var_os("ARDIA_BACKGROUND").is_some_and(|v| !v.is_empty() && v != "0")
    }

    unsafe fn shows(window: *mut AnyObject) -> bool {
        unsafe {
            let visible: bool = msg_send![window, isVisible];
            let miniaturized: bool = msg_send![window, isMiniaturized];
            if !visible || miniaturized {
                return false;
            }
            let state: usize = msg_send![window, occlusionState];
            let style: usize = msg_send![window, styleMask];
            state & (1 << 1) != 0 || style & (1 << 14) != 0
        }
    }

    fn note_window(window: *mut AnyObject) {
        if window.is_null() {
            return;
        }
        let shows = unsafe { shows(window) };
        SIGHTS.with(|sights| sights.borrow_mut().note(window as usize, shows));
    }

    fn note_every_window() {
        let Some(apps) = AnyClass::get(c"NSApplication") else {
            return;
        };
        unsafe {
            let app: *mut AnyObject = msg_send![apps, sharedApplication];
            if app.is_null() {
                return;
            }
            let windows: Option<Retained<NSArray<AnyObject>>> = msg_send![app, windows];
            for window in windows.iter().flat_map(|windows| windows.to_vec()) {
                note_window(Retained::as_ptr(&window).cast_mut());
            }
        }
    }

    pub fn window_seen(handle: ardia_engine::NativeWindowHandle) -> Option<bool> {
        if !crate::acted_full_screen::plausible_object(handle) {
            return None;
        }
        if background() {
            return Some(true);
        }
        let window = handle.0.cast::<AnyObject>();
        let miniaturized: bool = unsafe { msg_send![window, isMiniaturized] };
        if miniaturized {
            return Some(false);
        }
        Some(SIGHTS.with(|sights| sights.borrow().seen(window as usize)))
    }

    pub fn watch(changed: impl Fn(bool) + 'static) {
        static ONCE: Once = Once::new();
        let changed: SightChanged = std::rc::Rc::new(changed);
        CHANGED.with(|slot| {
            slot.borrow_mut().get_or_insert_with(|| changed.clone());
        });
        ONCE.call_once(|| {
            let Some(centers) = AnyClass::get(c"NSNotificationCenter") else {
                return;
            };
            unsafe {
                let center: Retained<AnyObject> = msg_send![centers, defaultCenter];
                for (name, scope) in [
                    ("NSWindowDidChangeOcclusionStateNotification", Scope::Window),
                    ("NSWindowDidMiniaturizeNotification", Scope::Window),
                    ("NSWindowDidDeminiaturizeNotification", Scope::Window),
                    ("NSWindowWillCloseNotification", Scope::Closing),
                    ("NSApplicationDidHideNotification", Scope::App),
                    ("NSApplicationDidUnhideNotification", Scope::App),
                    ("NSApplicationDidResignActiveNotification", Scope::App),
                    (
                        "NSApplicationDidBecomeActiveNotification",
                        Scope::BecameActive,
                    ),
                ] {
                    let changed = changed.clone();
                    let block = RcBlock::new(move |note: *mut AnyObject| {
                        let object: *mut AnyObject = if note.is_null() {
                            std::ptr::null_mut()
                        } else {
                            msg_send![note, object]
                        };
                        match scope {
                            Scope::Window => note_window(object),
                            Scope::Closing => {
                                SIGHTS.with(|sights| sights.borrow_mut().forget(object as usize))
                            }
                            Scope::App | Scope::BecameActive => note_every_window(),
                        }
                        changed(matches!(scope, Scope::BecameActive))
                    });
                    let observer: Option<Retained<AnyObject>> = msg_send![
                        &*center,
                        addObserverForName: &*NSString::from_str(name),
                        object: std::ptr::null::<AnyObject>(),
                        queue: std::ptr::null::<AnyObject>(),
                        usingBlock: &*block
                    ];
                    std::mem::forget(observer);
                }
            }
        });
    }

    #[derive(Clone, Copy)]
    enum Scope {
        Window,
        Closing,
        App,
        BecameActive,
    }
}

#[cfg(not(target_os = "macos"))]
mod sight {
    use ardia_state::TabId;

    pub fn seen(_: &TabId) -> bool {
        true
    }

    pub fn full_screen_state(_: &TabId) -> isize {
        0
    }

    pub fn held_in_full_screen(_: &TabId, _: isize) -> Option<bool> {
        None
    }

    pub fn user_in() -> bool {
        true
    }

    pub fn full_screen_changed() {}

    pub fn window_seen(_: ardia_engine::NativeWindowHandle) -> Option<bool> {
        None
    }

    pub fn watch(_: impl Fn(bool) + 'static) {}
}

pub fn page_full_screen_changed() {
    sight::full_screen_changed();
}

pub fn page_gone(tab: &TabId) -> bool {
    with_book(|book| {
        book.tabs
            .get_mut(tab)
            .is_some_and(|media| media.rule.page_gone())
    })
}

fn answer_opened(answer: Option<&Value>) -> bool {
    answer.and_then(Value::as_bool) == Some(true)
}

impl AppCoordinator {
    pub(crate) fn webkit_media_message(&self, tab: &TabId, message: &PageMessage) {
        if !self.media_tab_is_live(tab) {
            return;
        }
        match message.kind.as_str() {
            "nowPlaying" => {
                let page = ardia_engine::PageMessage {
                    kind: message.kind.clone(),
                    json: message.data.to_string(),
                    frame_id: message.frame.clone(),
                    main_frame: message.main_frame,
                    origin: message.origin.clone(),
                };
                self.media_page_message(tab, &page);
            }
            "media" => {
                let playing = message.data.get("playing").and_then(Value::as_bool) == Some(true);
                let has_video = message
                    .data
                    .get("hasVideo")
                    .and_then(Value::as_bool)
                    .unwrap_or(playing);
                with_book(|book| {
                    let media = book.tabs.entry(tab.clone()).or_default();
                    if playing {
                        media.playing.insert(message.frame.clone());
                    } else {
                        media.playing.remove(&message.frame);
                    }
                    if playing && has_video {
                        media.playing_videos.insert(message.frame.clone());
                        media.last_playing_video_frame = Some(message.frame.clone());
                    } else {
                        media.playing_videos.remove(&message.frame);
                        if media.last_playing_video_frame.as_deref() == Some(message.frame.as_str())
                        {
                            media.last_playing_video_frame =
                                media.playing_videos.iter().next().cloned();
                        }
                    }
                });
                self.webkit_watch_sight();
                self.webkit_update_sight(tab);
            }
            "pip" => {
                let (was_held, reported) = with_book(|book| {
                    let media = book.tabs.entry(tab.clone()).or_default();
                    let was_held = media.rule.held_until_back();
                    let was_awaiting_this_frame =
                        media.rule.awaiting_next_play_frame() == Some(message.frame.as_str());
                    let reported = media.rule.report(&message.data, &message.frame);
                    if was_awaiting_this_frame && media.rule.awaiting_next_play_frame().is_none() {
                        media.document_generation = media.document_generation.wrapping_add(1);
                        media.not_ready_scheduled = false;
                        media.pip_return_scheduled = false;
                        media.pip_return_retries = 0;
                    }
                    if reported.is_some_and(|(active, _)| !active)
                        && media.rule.awaiting_next_play()
                    {
                        media.playing.remove(&message.frame);
                        media.playing_videos.remove(&message.frame);
                        if media.last_playing_video_frame.as_deref() == Some(message.frame.as_str())
                        {
                            media.last_playing_video_frame =
                                media.playing_videos.iter().next().cloned();
                        }
                    }
                    (was_held && !media.rule.held_until_back(), reported)
                });
                let Some((active, reported)) = reported else {
                    return;
                };
                if reported.reopened_next_video {
                    ardia_telemetry::counts::count("webkit_auto_pip_reopened_next_video");
                }
                if reported.close_again {
                    self.webkit_close_pip(tab, None);
                }
                if reported.held_now {
                    ardia_telemetry::counts::count("auto_pip_held_after_close");
                } else if was_held {
                    self.webkit_update_sight(tab);
                }
                let changed = self.bridge.lock().media.book.set_pip(tab, active);
                if changed {
                    self.signal.emit(HostTopics::PAGE);
                    self.wake_lifecycle();
                }
            }
            _ => {}
        }
    }

    fn webkit_selected_frame(&self, tab: &TabId) -> Option<String> {
        self.bridge
            .lock()
            .media
            .frames
            .get(tab)
            .map(|frames| frames.selected_frame().to_owned())
            .filter(|frame| !frame.is_empty())
    }

    pub(crate) fn webkit_media_command(&self, tab: &TabId, command: MediaCommand) -> bool {
        if !crate::webkit::page::has(tab) {
            return false;
        }
        let (action, seconds) = command.wire();
        let frame = self.webkit_selected_frame(tab);
        services::run(tab, frame.as_deref(), &media_script(action, seconds), None);
        true
    }

    pub(crate) fn webkit_set_pip(&self, tab: &TabId, on: bool, automatic: bool) -> bool {
        if !crate::webkit::page::has(tab) {
            return false;
        }
        if on {
            self.webkit_open_pip(tab, automatic, false, None);
            return true;
        }
        with_book(|book| {
            if let Some(media) = book.tabs.get_mut(tab) {
                media.rule.note_requested_close();
            }
        });
        let tab_again = tab.clone();
        self.webkit_close_pip(
            tab,
            Some(Box::new(move |answer| {
                if !answer_opened(answer.as_ref()) {
                    with_book(|book| {
                        if let Some(media) = book.tabs.get_mut(&tab_again) {
                            media.rule.requested_close_failed();
                        }
                    });
                }
            })),
        );
        true
    }

    fn webkit_pip_target_frame(
        &self,
        tab: &TabId,
        automatic: bool,
        awaiting_frame: Option<&str>,
    ) -> Option<String> {
        let selected = self.webkit_selected_frame(tab);
        with_book(|book| {
            let Some(media) = book.tabs.get(tab) else {
                return selected;
            };
            pick_pip_frame(
                automatic,
                selected.as_deref(),
                awaiting_frame,
                media.last_playing_video_frame.as_deref(),
                &media.playing_videos,
            )
        })
    }

    fn webkit_open_pip(
        &self,
        tab: &TabId,
        automatic: bool,
        over_full_screen: bool,
        preferred_frame: Option<&str>,
    ) {
        let code = pip_script(true, automatic, over_full_screen);
        let frame = self.webkit_pip_target_frame(tab, automatic, preferred_frame);
        let consent = ardia_telemetry::counts::consent_in_scope();
        let (request, doc_gen) = with_book(|book| {
            book.tabs
                .get(tab)
                .map(|media| (media.rule.open_requests(), media.document_generation))
                .unwrap_or_default()
        });
        let tab_again = tab.clone();
        let target_frame = frame.clone();
        let me = self.weak();
        services::run(
            tab,
            frame.as_deref(),
            &code,
            Some(Box::new(move |answer| {
                if !automatic {
                    return;
                }
                let reply = auto_pip_answer(answer.as_ref());
                let schedule_retry = with_book(|book| {
                    book.tabs.get_mut(&tab_again).is_some_and(|media| {
                        if media.document_generation != doc_gen {
                            return false;
                        }
                        let retry = media.rule.answered_open_in_frame(
                            request,
                            reply,
                            target_frame.as_deref(),
                        );
                        if reply == AutoPipAnswer::Opened {
                            media.not_ready_scheduled = false;
                        }
                        retry && !std::mem::replace(&mut media.not_ready_scheduled, true)
                    })
                });
                if schedule_retry && let Some(c) = me.upgrade() {
                    let tab_later = tab_again.clone();
                    services::later(
                        &c,
                        std::time::Duration::from_millis(NOT_READY_RETRY_MS),
                        move |c| {
                            let still_same_doc = with_book(|book| {
                                book.tabs.get_mut(&tab_later).is_some_and(|media| {
                                    if media.document_generation != doc_gen {
                                        return false;
                                    }
                                    media.not_ready_scheduled = false;
                                    true
                                })
                            });
                            if still_same_doc {
                                c.webkit_update_sight(&tab_later);
                            }
                        },
                    );
                }
                if reply == AutoPipAnswer::NothingPlaying {
                    ardia_telemetry::counts::add_for(
                        consent.as_ref(),
                        "auto_pip_nothing_playing",
                        1,
                    );
                }
            })),
        );
    }

    fn webkit_close_pip(&self, tab: &TabId, answered: Option<Box<dyn FnOnce(Option<Value>)>>) {
        let code = pip_script(false, false, false);
        let subframes: Vec<String> = with_book(|book| {
            book.tabs
                .get(tab)
                .map(|media| {
                    let mut targets: HashSet<String> = media.playing.iter().cloned().collect();
                    for frame in media.rule.picture_in_picture_frames() {
                        targets.insert(frame.to_owned());
                    }
                    targets
                        .into_iter()
                        .filter(|frame| !services::is_main_frame(tab, frame))
                        .collect()
                })
                .unwrap_or_default()
        });
        if let Some(answered) = answered {
            struct CloseAggregate {
                remaining: usize,
                any_closed: bool,
                answered: Option<Box<dyn FnOnce(Option<Value>)>>,
            }
            let total = subframes.len() + 1;
            let state = std::rc::Rc::new(std::cell::RefCell::new(CloseAggregate {
                remaining: total,
                any_closed: false,
                answered: Some(answered),
            }));
            let make_cb = || {
                let state = state.clone();
                Box::new(move |value: Option<Value>| {
                    let done = {
                        let mut guard = state.borrow_mut();
                        if answer_opened(value.as_ref()) {
                            guard.any_closed = true;
                        }
                        guard.remaining = guard.remaining.saturating_sub(1);
                        if guard.remaining == 0 {
                            guard.answered.take().map(|cb| (cb, guard.any_closed))
                        } else {
                            None
                        }
                    };
                    if let Some((cb, any_closed)) = done {
                        cb(Some(Value::Bool(any_closed)));
                    }
                }) as Box<dyn FnOnce(Option<Value>)>
            };
            for frame in subframes {
                services::run(tab, Some(&frame), &code, Some(make_cb()));
            }
            services::run(tab, None, &code, Some(make_cb()));
        } else {
            for frame in subframes {
                services::run(tab, Some(&frame), &code, None);
            }
            services::run(tab, None, &code, None);
        }
        if self.bridge.lock().media.book.set_pip(tab, false) {
            self.signal.emit(HostTopics::PAGE);
            self.wake_lifecycle();
        }
    }

    pub(crate) fn webkit_watch_sight(&self) {
        let me = self.weak();
        sight::watch(move |became_active| {
            if let Some(c) = me.upgrade() {
                if became_active {
                    services::later(&c, std::time::Duration::ZERO, |c| {
                        c.webkit_reconsider_sight();
                    });
                }
                c.webkit_reconsider_sight();
            }
        });
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn webkit_focus_held_full_screen(&self, pip_key_window: Option<usize>) -> bool {
        let state = self.store().snapshot();
        let Some(window_id) = crate::menu_bridge::focused_window(&state) else {
            return false;
        };
        let Some(window) = state.window(window_id.as_str()) else {
            return false;
        };
        let owner = self
            .engine_window(&window.id)
            .and_then(|engine_window| self.hosted_native_window(engine_window))
            .map(|native| native.handle());
        crate::reconcile::shown_tabs(&state, window)
            .iter()
            .any(|tab| crate::webkit::page::focus_fullscreen_window(tab, owner, pip_key_window))
    }

    pub(crate) fn webkit_reconsider_sight(&self) {
        let tabs: Vec<TabId> = with_book(|book| book.tabs.keys().cloned().collect());
        for tab in tabs {
            self.webkit_update_sight(&tab);
        }
    }

    fn webkit_update_sight(&self, tab: &TabId) {
        if !crate::webkit::page::has(tab) {
            return;
        }
        let state = self.store().snapshot();
        let enabled = state.settings.auto_picture_in_picture;
        let home = state
            .tab(tab.as_str())
            .and_then(|listed| state.window(listed.window_id.as_str()));
        let shown_in_window =
            home.map(|window| crate::reconcile::shown_tabs(&state, window).contains(tab));
        let window_seen = home
            .and_then(|window| self.engine_window(&window.id))
            .and_then(|engine_window| self.hosted_native_window(engine_window))
            .and_then(|native| sight::window_seen(native.handle()));
        let full_screen_state = sight::full_screen_state(tab);
        let held_in_full_screen = sight::held_in_full_screen(tab, full_screen_state);
        let view_seen = sight::seen(tab);
        let hosted = self.config.hosts_native_windows;
        let user_in = sight::user_in();
        let Some(seen) = tab_in_sight(
            shown_in_window,
            held_in_full_screen,
            hosted,
            window_seen,
            || view_seen,
        ) else {
            return;
        };
        let (defer, schedule_retry, timed_out, doc_gen) = with_book(|book| {
            let media = book.tabs.entry(tab.clone()).or_default();
            let doc_gen = media.document_generation;
            if seen
                && should_defer_pip_close(
                    shown_in_window,
                    held_in_full_screen,
                    view_seen,
                    media.rule.active_or_opening(),
                    media.pip_return_retries,
                )
            {
                if media.pip_return_scheduled {
                    (true, false, false, doc_gen)
                } else {
                    media.pip_return_retries = media.pip_return_retries.saturating_add(1);
                    media.pip_return_scheduled = true;
                    (true, true, false, doc_gen)
                }
            } else {
                let timed_out = seen
                    && shown_in_window == Some(true)
                    && held_in_full_screen.is_none()
                    && !view_seen
                    && media.rule.active_or_opening()
                    && media.pip_return_retries >= PIP_RETURN_MAX_RETRIES;
                media.pip_return_retries = 0;
                if seen {
                    media.not_ready_scheduled = false;
                }
                (false, false, timed_out, doc_gen)
            }
        });
        if timed_out {
            ardia_telemetry::counts::count("webkit_pip_return_wait_timeouts");
        }
        if defer {
            if schedule_retry {
                let tab_again = tab.clone();
                services::later(
                    self,
                    std::time::Duration::from_millis(PIP_RETURN_POLL_MS),
                    move |c| {
                        c.webkit_retry_pip_return(&tab_again, doc_gen);
                    },
                );
            }
            return;
        }
        let (action, held, kept_shown, over_full_screen, preferred_frame) = with_book(|book| {
            let media = book.tabs.entry(tab.clone()).or_default();
            let preferred_frame = media.rule.awaiting_next_play_frame().map(str::to_owned);
            let playing = if let Some(expected) = preferred_frame.as_deref() {
                media.playing_videos.contains(expected)
            } else {
                !media.playing.is_empty()
            };
            if full_screen_state != media.full_screen_state {
                if full_screen_state == 1 {
                    media.kept_shown_counted = false;
                }
                media.full_screen_state = full_screen_state;
            }
            let kept_shown = shown_in_window == Some(false)
                && held_in_full_screen.is_some()
                && !std::mem::replace(&mut media.kept_shown_counted, true);
            media
                .rule
                .page_full_screen(full_screen_on(full_screen_state), tab);
            let holding = seen && held_in_full_screen.is_none() && !view_seen && enabled && playing;
            let held = holding && !std::mem::replace(&mut media.held_in_sight, holding);
            if !holding {
                media.held_in_sight = false;
            }
            let action = media.rule.sight(
                seen,
                user_in,
                held_in_full_screen.is_none(),
                enabled,
                playing,
            );
            (
                action,
                held,
                kept_shown,
                media.rule.opens_over_full_screen(),
                preferred_frame,
            )
        });
        if held {
            ardia_telemetry::counts::count("webkit_auto_pip_held_in_sight");
        }
        if kept_shown {
            crate::webkit::telemetry::note_webkit_count("fullscreenKeptShown");
        }
        match action {
            SightAction::Open => {
                self.webkit_open_pip(tab, true, over_full_screen, preferred_frame.as_deref())
            }
            SightAction::Close => self.webkit_close_pip(tab, None),
            SightAction::HeldForFullScreen => {
                crate::webkit::telemetry::note_webkit_count("autoPictureInPictureFullscreenHold");
            }
            SightAction::CloseHeldForFullScreen => {
                self.webkit_close_pip(tab, None);
                crate::webkit::telemetry::note_webkit_count("autoPictureInPictureFullscreenHold");
            }
            SightAction::None => {}
        }
    }

    fn webkit_retry_pip_return(&self, tab: &TabId, doc_gen: u64) {
        let still_same_doc = with_book(|book| {
            book.tabs.get_mut(tab).is_some_and(|media| {
                if media.document_generation != doc_gen {
                    return false;
                }
                media.pip_return_scheduled = false;
                true
            })
        });
        if still_same_doc {
            self.webkit_update_sight(tab);
        }
    }

    pub(crate) fn webkit_media_committed(&self, tab: &TabId) {
        with_book(|book| {
            if let Some(media) = book.tabs.get_mut(tab) {
                media.playing.clear();
                media.playing_videos.clear();
                media.last_playing_video_frame = None;
                media.not_ready_scheduled = false;
                media.pip_return_retries = 0;
                media.pip_return_scheduled = false;
                media.document_generation = media.document_generation.wrapping_add(1);
                media.rule.committed();
            }
        });
        self.reset_page_media(tab);
    }

    pub(crate) fn webkit_media_closed(&self, tab: &TabId) {
        with_book(|book| book.tabs.remove(tab));
        self.clear_page_media(tab);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::Arc;

    use ardia_state::actions::Action;
    use ardia_state::ids::IdGen;
    use ardia_state::persistence::session::{LoadOptions, SessionData};
    use ardia_state::windows::WindowKind;
    use ardia_state::{BrowserState, BrowserStore};
    use serde_json::json;

    use SightAction::{
        Close, CloseHeldForFullScreen as CloseHeld, HeldForFullScreen as HeldFs, None as Nothing,
        Open,
    };

    #[derive(Default)]
    struct Pip(AutoPip);

    impl Pip {
        fn open_away() -> Self {
            let mut p = Self::default();
            p.aways(&[(false, false, Open)]).rep(true);
            p
        }

        fn open_frame(frame: &str) -> Self {
            let mut p = Self::default();
            p.aways(&[(false, false, Open)])
                .pips(&[(frame, true, Some(true))])
                .rep(true);
            p
        }

        fn fs_on() -> Self {
            let mut p = Self::default();
            p.fs(true, 1);
            p
        }

        fn fs_cancel(pre_ans: Option<bool>) -> Self {
            let mut p = Self::default();
            p.sees(&[(false, Open)]);
            if let Some(ok) = pre_ans {
                p.ans(ok);
            }
            p.fs(true, 1).sees(&[(false, CloseHeld)]);
            p
        }

        fn active_away(frame: &str) -> Self {
            let mut p = Self::default();
            p.aways(&[(false, false, Open)])
                .rep_ok(frame, json!({"active": true}), true);
            p
        }

        fn ended_away(frame: &str) -> Self {
            let mut p = Self::active_away(frame);
            p.rep_ok(frame, json!({"active": false, "ended": true}), false);
            p
        }

        fn aways(&mut self, steps: &[(bool, bool, SightAction)]) -> &mut Self {
            for &(seen, user_in, exp) in steps {
                assert_eq!(self.0.sight(seen, user_in, true, true, true), exp);
            }
            self
        }

        fn sees(&mut self, steps: &[(bool, SightAction)]) -> &mut Self {
            for &(seen, exp) in steps {
                assert_eq!(self.0.sight(seen, true, true, true, true), exp);
            }
            self
        }

        fn looks(&mut self, steps: &[(bool, bool, bool, SightAction)]) -> &mut Self {
            for &(seen, en, pl, exp) in steps {
                assert_eq!(self.0.sight(seen, true, true, en, pl), exp);
            }
            self
        }

        fn rep(&mut self, active: bool) -> &mut Self {
            self.0.reported(active, true);
            self
        }

        fn held(&mut self, active: bool, exp: bool) -> &mut Self {
            assert_eq!(self.0.reported(active, true).held_now, exp);
            self
        }

        fn again(&mut self, active: bool, exp: bool) -> &mut Self {
            assert_eq!(self.0.reported(active, true).close_again, exp);
            self
        }

        fn fs(&mut self, on: bool, n: u32) -> &mut Self {
            self.0.page_full_screen(on, &TabId::new(format!("tab-{n}")));
            self
        }

        fn ans(&mut self, ok: bool) -> &mut Self {
            self.0.answered(self.0.open_requests(), ok);
            self
        }

        fn pips(&mut self, steps: &[(&str, bool, Option<bool>)]) -> &mut Self {
            for &(frame, active, exp) in steps {
                assert_eq!(self.0.picture_in_picture(frame, active), exp);
            }
            self
        }

        fn rep_ok(&mut self, frame: &str, data: Value, active: bool) -> &mut Self {
            assert_eq!(
                self.0.report(&data, frame),
                Some((active, Reported::default()))
            );
            self
        }

        fn rep_none(&mut self, frame: &str, data: Value) -> &mut Self {
            assert_eq!(self.0.report(&data, frame), None);
            self
        }

        fn reopened(&mut self, frame: &str) -> bool {
            let (_, r) = self.0.report(&json!({"active": true}), frame).unwrap();
            r.reopened_next_video
        }

        fn retry_in(&mut self, frame: &str) -> bool {
            self.0
                .answered_with_retry_in_frame(self.0.open_requests(), false, true, Some(frame))
        }

        fn answer_in(&mut self, answer: AutoPipAnswer, frame: &str) -> bool {
            self.0
                .answered_open_in_frame(self.0.open_requests(), answer, Some(frame))
        }
    }

    fn pip() -> Pip {
        Pip::default()
    }

    fn send_pip(app: &AppCoordinator, tab: &TabId, frame: &str, main_frame: bool, data: Value) {
        let origin = if main_frame {
            "https://example.test"
        } else {
            "https://embed.test"
        };
        app.webkit_media_message(
            tab,
            &PageMessage {
                kind: "pip".into(),
                data,
                frame: frame.into(),
                main_frame,
                origin: Some(origin.into()),
                autofill: false,
                page_url: Some("https://example.test/watch".into()),
            },
        );
    }

    #[test]
    fn leave_return_hold_glimpse_and_manual_close_transitions() {
        pip().aways(&[
            (false, true, Open),
            (false, true, Nothing),
            (true, true, Close),
            (true, true, Nothing),
        ]);
        for (en, pl) in [(false, true), (true, false)] {
            pip().looks(&[(false, en, pl, Nothing), (true, en, pl, Nothing)]);
        }
        Pip::open_away().held(false, true).aways(&[
            (false, false, Nothing),
            (true, true, Nothing),
            (false, false, Open),
        ]);

        let mut p = Pip::open_away();
        p.held(false, true);
        assert!(p.0.held_until_back());
        for _ in 0..3 {
            p.aways(&[(true, false, Nothing), (false, false, Nothing)]);
        }
        p.aways(&[(true, true, Nothing)]);
        assert!(!p.0.held_until_back());
        p.aways(&[(false, false, Open)]);

        let mut p = Pip::open_away();
        p.aways(&[(true, false, Close)]).held(false, false);
        assert!(!p.0.held_until_back());
        p.aways(&[(false, false, Open)]);

        let mut p = pip();
        p.aways(&[(true, true, Nothing)])
            .rep(true)
            .held(false, false);
        assert!(!p.0.held_until_back());
        p.aways(&[(false, false, Open)]);

        Pip::open_away()
            .aways(&[(true, false, Close)])
            .rep(true)
            .held(false, false)
            .aways(&[(false, false, Open)]);
        Pip::open_away()
            .held(false, true)
            .rep(true)
            .aways(&[(true, false, Nothing), (true, true, Close)]);

        let mut p = pip();
        p.rep(true);
        assert_eq!(p.0.sight(false, false, true, false, true), Nothing);
        assert_eq!(p.0.sight(true, true, true, false, true), Close);

        pip()
            .aways(&[(false, false, Open), (true, true, Close)])
            .rep(false)
            .aways(&[(false, false, Open)]);

        let mut p = Pip::open_away();
        p.0.note_requested_close();
        assert!(p.0.close_asked);
        p.held(false, false);
        assert!(!p.0.held_until_back());
        p.0.note_requested_close();
        assert!(!p.0.close_asked);
        p.rep(true);
        p.0.note_requested_close();
        p.0.requested_close_failed();
        assert!(!p.0.close_asked);
        p.held(false, true);
    }

    #[test]
    fn multi_frame_handoff_unload_process_death_and_frame_cap() {
        let mut p = Pip::open_frame("old");
        p.pips(&[("new", true, Some(true))])
            .rep(true)
            .pips(&[("old", false, None)]);
        assert!(!p.0.held_until_back() && p.0.reported_active());
        p.pips(&[("new", false, Some(false))]).held(false, true);

        pip().pips(&[
            ("stray", false, None),
            ("frame", true, Some(true)),
            ("frame", true, Some(true)),
            ("frame", false, Some(false)),
            ("frame", false, None),
        ]);

        let mut p = Pip::open_frame("old");
        p.pips(&[("old", false, Some(false))]).rep(false);
        assert!(p.0.held_until_back());
        p.pips(&[("new", true, Some(true))]);
        assert!(!p.0.held_until_back());
        p.rep(true);
        assert!(p.0.reported_active());

        let mut p = Pip::open_frame("frame");
        p.pips(&[("frame", false, Some(false))]);
        assert!(
            !p.0.reported(false, false).held_now
                && !p.0.held_until_back()
                && !p.0.reported_active()
        );

        let mut p = Pip::open_frame("dead");
        assert!(p.0.page_gone() && !p.0.held_until_back() && !p.0.reported_active());
        assert_eq!(p.0.picture_in_picture_frame_count(), 0);
        p.pips(&[("fresh", true, Some(true)), ("fresh", false, Some(false))]);
        assert!(!p.0.page_gone());

        let mut p = pip();
        for i in 0..PICTURE_IN_PICTURE_FRAME_LIMIT {
            assert_eq!(
                p.0.picture_in_picture(&format!("frame{i}"), true),
                Some(true)
            );
        }
        p.pips(&[("one too many", true, None), ("frame0", true, Some(true))]);
        assert_eq!(
            p.0.picture_in_picture_frame_count(),
            PICTURE_IN_PICTURE_FRAME_LIMIT
        );

        let mut p = pip();
        p.pips(&[("embed-iframe", true, Some(true))]);
        assert_eq!(
            p.0.picture_in_picture_frames().collect::<Vec<_>>(),
            ["embed-iframe"]
        );
    }

    #[test]
    fn full_screen_hold_space_leave_exit_settling_and_adoption() {
        Pip::fs_on()
            .sees(&[(false, HeldFs), (false, Nothing)])
            .fs(false, 1)
            .sees(&[(false, Nothing), (true, Nothing), (false, Open)]);

        let mut p = Pip::fs_on();
        assert!(!p.0.opens_over_full_screen());
        p.sees(&[(false, HeldFs), (true, Nothing)]);
        assert!(p.0.seen_in_full_screen);
        p.sees(&[(false, Open)]);
        assert!(p.0.opens_over_full_screen());
        p.sees(&[(true, Close)]);

        Pip::fs_on()
            .sees(&[(false, HeldFs), (true, Nothing)])
            .aways(&[(false, false, Open)])
            .fs(false, 1)
            .aways(&[(false, false, Nothing)])
            .again(true, false)
            .aways(&[(true, true, Close)]);

        let mut p = Pip::fs_on();
        p.sees(&[(true, Nothing)]).fs(false, 1);
        assert!(!p.0.seen_in_full_screen && !p.0.opens_over_full_screen());
        p.sees(&[(false, HeldFs)]).fs(false, 1).sees(&[
            (false, Nothing),
            (true, Nothing),
            (false, Open),
        ]);

        let mut p = Pip::fs_on();
        p.sees(&[(true, Nothing)])
            .fs(false, 1)
            .sees(&[(true, Nothing)])
            .fs(true, 1);
        assert!(!p.0.seen_in_full_screen);
        p.sees(&[(false, HeldFs)]);

        let mut p = Pip::fs_on();
        p.fs(false, 1);
        assert!(p.0.settling_from_full_screen);
        p.sees(&[(false, HeldFs)])
            .fs(true, 1)
            .fs(false, 1)
            .sees(&[(false, Nothing), (true, Nothing)]);
        assert!(!p.0.settling_from_full_screen);

        Pip::fs_on().looks(&[(false, false, true, Nothing)]);
        Pip::fs_on().looks(&[(false, true, false, Nothing), (false, true, true, HeldFs)]);

        let mut never = pip();
        never.fs(false, 1);
        assert!(!never.0.settling_from_full_screen);
        never.sees(&[(false, Open)]);

        let mut parked = Pip::fs_on();
        parked.fs(false, 1);
        assert!(parked.0.settling_from_full_screen);
        parked.fs(false, 2);
        assert!(!parked.0.settling_from_full_screen);
        parked.sees(&[(false, Open)]);

        let mut adopted = Pip::fs_on();
        adopted.fs(true, 2);
        assert!(adopted.0.full_screen);
        adopted.sees(&[(false, HeldFs)]).fs(false, 2);
        assert!(adopted.0.settling_from_full_screen);

        let mut exit = Pip::fs_on();
        assert_eq!(exit.0.sight(true, true, false, true, true), Nothing);
        exit.fs(false, 1);
        assert_eq!(exit.0.sight(true, true, false, true, true), Nothing);
        assert!(exit.0.settling_from_full_screen);
        exit.sees(&[(false, HeldFs), (true, Nothing)]);
        assert!(!exit.0.settling_from_full_screen);
        exit.sees(&[(false, Open)]);
    }

    #[test]
    fn full_screen_cancellation_late_reports_answers_and_manual_pip() {
        Pip::fs_cancel(None)
            .sees(&[(true, Nothing)])
            .again(true, true);
        Pip::fs_cancel(Some(true))
            .looks(&[(false, true, true, Nothing), (false, true, false, Nothing)]);
        pip()
            .sees(&[(false, Open)])
            .ans(false)
            .fs(true, 1)
            .looks(&[(false, true, false, Nothing), (false, true, true, HeldFs)]);
        Pip::fs_cancel(None)
            .ans(true)
            .again(true, true)
            .again(true, false);
        pip()
            .sees(&[(false, Open)])
            .ans(true)
            .again(true, false)
            .fs(true, 1)
            .sees(&[(false, CloseHeld)])
            .again(false, false)
            .again(true, false);
        Pip::fs_cancel(None).ans(false).again(true, false);
        Pip::fs_cancel(None)
            .fs(false, 1)
            .sees(&[(true, Nothing)])
            .again(true, false);

        let mut p = pip();
        p.sees(&[(false, Open)]);
        let older = p.0.open_requests();
        p.sees(&[(true, Close), (false, Open)]);
        p.0.answered(older, false);
        assert!(p.0.auto_opened);
        p.sees(&[(true, Close)]);

        for before_en in [false, true] {
            let mut p = pip();
            p.rep(true).looks(&[(false, before_en, true, Nothing)]);
            assert!(!p.0.auto_opened);
            p.fs(true, 1).looks(&[
                (false, before_en, true, Nothing),
                (false, true, true, Nothing),
            ]);
            assert!(p.0.reported_active());
        }

        let mut p = pip();
        p.looks(&[(false, false, true, Nothing)])
            .rep(true)
            .fs(true, 1)
            .looks(&[(false, false, true, Nothing)]);
        assert!(!p.0.close_asked);
    }

    #[test]
    fn pure_predicates_report_parsing_and_bridge_scripts() {
        let mut rule = AutoPip::default();
        for (s, active, unloaded, ended) in [
            (r#"{"active":true}"#, true, false, false),
            (r#"{"active":false,"unloaded":true}"#, false, true, false),
            (r#"{"active":false,"ended":true}"#, false, false, true),
            (r#"{"active":false,"ended":false}"#, false, false, false),
        ] {
            let v: Value = serde_json::from_str(s).unwrap();
            assert_eq!(
                pip_report(&v),
                Some(PipReport {
                    active,
                    unloaded,
                    ended
                })
            );
        }
        for hostile in [
            json!({"active": 1}),
            json!({"active": "true"}),
            json!({"active": true, "unloaded": 1}),
            json!({"active": true, "unloaded": null}),
            json!({"active": false, "ended": "yes"}),
            json!(null),
            json!([true]),
        ] {
            assert_eq!(pip_report(&hostile), None, "{hostile}");
            assert_eq!(rule.report(&hostile, "frame"), None, "{hostile}");
        }
        assert_eq!(rule.picture_in_picture_frame_count(), 0);
        assert_eq!(
            rule.report(&json!({"active": true}), "frame"),
            Some((true, Reported::default()))
        );

        for (state, on) in [(0, false), (1, true), (2, true), (3, false)] {
            assert_eq!(full_screen_on(state), on);
        }

        for (shown, held, hosted, win, view, exp) in [
            (Some(false), Some(true), true, Some(true), false, Some(true)),
            (Some(true), Some(false), true, Some(true), true, Some(false)),
            (None, Some(true), true, None, false, Some(true)),
            (Some(false), None, true, Some(true), true, Some(false)),
            (Some(true), None, true, Some(true), false, Some(true)),
            (Some(true), Some(true), true, Some(false), false, Some(true)),
            (Some(true), None, true, Some(false), true, Some(false)),
            (None, None, true, None, true, Some(true)),
            (Some(true), None, false, None, false, Some(false)),
            (Some(true), None, true, None, false, None),
        ] {
            assert_eq!(tab_in_sight(shown, held, hosted, win, || view), exp);
        }

        let max = PIP_RETURN_MAX_RETRIES;
        for (shown, held, view, pip, retries, defer) in [
            (Some(true), None, false, true, 0, true),
            (Some(true), None, false, true, max - 1, true),
            (Some(true), None, false, true, max, false),
            (Some(true), None, true, true, 0, false),
            (Some(true), None, false, false, 0, false),
            (Some(true), Some(false), false, true, 0, false),
            (Some(false), None, false, true, 0, false),
        ] {
            assert_eq!(
                should_defer_pip_close(shown, held, view, pip, retries),
                defer
            );
        }

        let mut playing = HashSet::new();
        let vf = Some("v");
        for (frames, auto, a, b, c, exp) in [
            (&["v"][..], false, Some("p"), None, vf, Some("p")),
            (&["v"], true, Some("a"), vf, None, vf),
            (&["v"], true, Some("old"), None, vf, vf),
            (&["v", "old"], true, Some("old"), None, vf, Some("old")),
            (&[], false, Some("m"), None, None, Some("m")),
        ] {
            playing.clear();
            playing.extend(frames.iter().map(|&f| f.to_owned()));
            assert_eq!(pick_pip_frame(auto, a, b, c, &playing).as_deref(), exp);
        }

        Pip::default().sees(&[(true, Nothing), (true, Nothing), (false, Open)]);

        let mut p = Pip::default();
        let mut sights = WindowSights::default();
        let w = 0x7000;
        assert_eq!(
            tab_in_sight(Some(true), None, true, Some(sights.seen(w)), || false),
            Some(true)
        );
        p.sees(&[(true, Nothing)]);
        sights.note(w, false);
        assert!(!sights.seen(w));
        p.sees(&[(false, Open)]);
        sights.note(w, true);
        p.sees(&[(sights.seen(w), Close)]);
        sights.forget(w);
        assert!(sights.seen(w));

        assert_eq!(
            media_script("seek", 3.5),
            "window.__ardia && window.__ardia.media(\"seek\", 3.5)"
        );
        assert!(media_script("play", f64::NAN).ends_with(", 0)"));
        for (auto, over) in [(false, false), (true, true)] {
            assert_eq!(
                pip_script(true, auto, over),
                format!(
                    "window.__ardia ? window.__ardia.pictureInPicture(true, {auto}, {over}) : false"
                )
            );
        }
    }

    const PAGE_SCRIPT_HARNESS: &str = r#"
import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";
const source = readFileSync(process.argv[1], "utf8");
class VideoElement { addEventListener() {} }
function pageWithVideos(videos, shown = {}, parent = null, audios = []) {
  const noop = () => {}, timers = [], listenerLists = {}, windowListeners = {}, posted = [];
  const listeners = new Proxy({}, { get: (_, name) => (event) => { for (const fn of listenerLists[name] || []) fn(event); } });
  const document = { readyState: "complete", addEventListener: (name, run) => (listenerLists[name] ??= []).push(run), removeEventListener: noop, querySelectorAll: (s) => (s === "video" ? videos.slice() : s === "video, audio" ? videos.concat(audios) : []), dispatchEvent: () => true, pictureInPictureElement: null, body: null, documentElement: {}, ...shown };
  const window = { document, addEventListener: (name, run) => (windowListeners[name] ??= []).push(run), location: { protocol: "https:", hostname: "example.test", origin: "https://example.test" }, navigator: {}, performance: { now: () => 0 }, setTimeout: (fn) => timers.push(fn), requestAnimationFrame: noop, EventTarget: class { addEventListener() {} }, HTMLMediaElement: VideoElement, HTMLVideoElement: VideoElement, webkit: { messageHandlers: { ardia: { postMessage: (m) => posted.push(m) } } } };
  window.window = window;
  window.parent = parent ?? window;
  window.top = parent ? (parent.top ?? parent) : window;
  runInNewContext(source, window);
  const pips = () => posted.filter((m) => m.kind === "pip").map((m) => m.data);
  const media = () => posted.filter((m) => m.kind === "media").map((m) => m.data);
  const flush = () => { while (timers.length) timers.shift()(); };
  const emit = (name, target, isTrusted = true) => listeners[name]?.({ type: name, target, isTrusted });
  const hide = (isTrusted = true) => { for (const run of windowListeners.pagehide) run({ isTrusted }); };
  return { ardia: window.__ardia, pips, media, flush, emit, hide };
}
function video(name, { paused = false, muted = false, volume = 1, ...extra } = {}) {
  const v = Object.assign(new VideoElement(), { tagName: "VIDEO", isConnected: true, name, paused, muted, volume, ended: false, clientWidth: 640, clientHeight: 360, webkitPresentationMode: "inline", entered: false }, extra);
  v.webkitSupportsPresentationMode = (mode) => mode === "picture-in-picture";
  v.webkitSetPresentationMode = (mode) => { v.webkitPresentationMode = mode; v.entered = mode === "picture-in-picture"; };
  return v;
}
const audio = (name, { paused = false, muted = false, volume = 1 } = {}) =>
  Object.assign(new VideoElement(), { tagName: "AUDIO", isConnected: true, name, paused, muted, volume, ended: false });
const srcVid = (name, src, extra = {}) => video(name, { readyState: 4, currentSrc: `https://example.test/${src}`, ...extra });
const endInPip = (p, v) => { p.emit("enterpictureinpicture", v); v.ended = true; p.emit("ended", v); p.emit("leavepictureinpicture", v); };
const playPick = (p, t) => { p.emit("playing", t); p.flush(); return p.ardia.pictureInPicture(true, true); };
const pipFlow = (name, src, extra, fn) => {
  const v = srcVid(name, src, extra), p = pageWithVideos([v]);
  p.emit("enterpictureinpicture", v); fn(p, v); p.emit("leavepictureinpicture", v);
  return p;
};
const splitRun = (vids, auds, play) => { const p = pageWithVideos(vids, {}, null, auds); p.emit("playing", play); p.flush(); return { media: p.media(), pick: p.ardia.pictureInPicture(true, true), p }; };
const out = {};
out.fs_keys = ["fullscreenElement", "webkitFullscreenElement"].map((key) => {
  const held = video("held"), asked = video("asked");
  return [pageWithVideos([held], { [key]: held }).ardia.pictureInPicture(true, true), !held.entered, pageWithVideos([asked], { [key]: asked }).ardia.pictureInPicture(true)];
});
const top = { document: { fullscreenElement: {}, querySelectorAll: () => [] } };
top.parent = top.top = top;
const sealed = Object.defineProperty({}, "document", { get() { throw new Error("cross-origin"); } });
sealed.parent = sealed.top = sealed;
const left = video("left"), loadingVid = video("loading", { readyState: 1 });
loadingVid.webkitSupportsPresentationMode = () => false;
out.auto_cases = [
  pageWithVideos([video("framed")], {}, top).ardia.pictureInPicture(true, true),
  pageWithVideos([video("free")], {}, sealed).ardia.pictureInPicture(true, true),
  pageWithVideos([video("playing"), video("native", { paused: true, webkitPresentationMode: "fullscreen" })]).ardia.pictureInPicture(true, true),
  pageWithVideos([left], { fullscreenElement: left }).ardia.pictureInPicture(true, true, true),
  pageWithVideos([video("plain")]).ardia.pictureInPicture(true, true),
  pageWithVideos([loadingVid]).ardia.pictureInPicture(true, true),
];
const [first, second] = [video("first"), video("second")];
const page = pageWithVideos([first, second]), forged = pageWithVideos([first, second]);
for (const [ev, t] of [["enterpictureinpicture", first], ["enterpictureinpicture", first], ["leavepictureinpicture", second], ["enterpictureinpicture", second], ["leavepictureinpicture", first]]) page.emit(ev, t);
page.hide(); page.hide();
for (const [ev, t, ok] of [["enterpictureinpicture", first, false], ["enterpictureinpicture", second, true], ["leavepictureinpicture", second, false]]) forged.emit(ev, t, ok);
forged.hide(false);
const shown = video("shown", { webkitPresentationMode: "picture-in-picture" }), presented = pageWithVideos([shown]);
presented.emit("webkitpresentationmodechanged", shown, false);
const presented_forged = presented.pips();
presented.emit("webkitpresentationmodechanged", shown, true);
shown.webkitPresentationMode = "inline";
presented.emit("webkitpresentationmodechanged", shown, false);
let exitPipCalls = 0, setModeCalls = [];
const smooth = video("smooth", { webkitPresentationMode: "picture-in-picture" });
smooth.webkitSetPresentationMode = (mode) => { setModeCalls.push(mode); smooth.webkitPresentationMode = mode; };
const smoothPage = pageWithVideos([smooth], { pictureInPictureElement: smooth, exitPictureInPicture: () => { exitPipCalls++; } });
out.close_webkit = [exitPipCalls, setModeCalls, smoothPage.ardia.pictureInPicture(false), pageWithVideos([]).ardia.pictureInPicture(false)];
const nextPage = pipFlow("next", "1.mp4", {}, (p, v) => { v.ended = true; p.emit("ended", v); v.ended = false; v.readyState = 1; });
nextPage.hide();
const rollover = (mode, reset) => pipFlow("r", "a.mp4", { webkitPresentationMode: mode }, (p, v) => { p.emit("ended", v); v.currentSrc = "https://example.test/b.mp4"; p.emit("playing", v); if (reset) v.webkitPresentationMode = "inline"; }).pips();
out.reports = [
  page.pips(), forged.pips(), presented_forged, presented.pips(), nextPage.pips(),
  rollover("inline", false), rollover("picture-in-picture", true),
  pipFlow("swapped", "x.mp4", {}, (_p, v) => { v.currentSrc = "https://example.test/y.mp4"; }).pips(),
  pipFlow("dismissed", "stay.mp4", {}, () => {}).pips(),
];
const [mp, ae, mm, sp, sm] = [video("p", { muted: true }), video("e"), video("mp", { muted: true }), video("sp", { muted: true }), video("sm")];
out.preview = [
  pageWithVideos([mp, ae]).ardia.pictureInPicture(true, true), mp.entered, ae.entered,
  pageWithVideos([mm]).ardia.pictureInPicture(true, false), mm.entered,
  pageWithVideos([sp, sm], {}, null, [audio("extra")]).ardia.pictureInPicture(true, true), sp.entered, sm.entered,
];
const sv = video("sv", { muted: true }), sa = audio("sa"), s1 = splitRun([sv], [sa], sa);
const iv = video("iv", { muted: true }), s2 = splitRun([iv], [audio("ia", { muted: true })], iv);
const [cp, ce, ca] = [video("cp", { muted: true }), video("ce", { muted: true }), audio("ca")];
const s3 = splitRun([cp, ce], [ca], ca), s3Entered = [cp.entered, ce.entered];
endInPip(s3.p, ce);
ce.ended = false; ce.paused = true;
const pausedPick = s3.p.ardia.pictureInPicture(true, true);
ce.paused = false;
const knownPick = playPick(s3.p, ce);
const [fe, ne] = [video("fe", { muted: true }), video("ne", { paused: true, muted: true })];
const np = pageWithVideos([fe, ne], {}, null, [audio("na")]);
endInPip(np, fe);
ne.paused = false;
out.split = [
  [s1.media, s1.pick, sv.entered],
  [s2.media, s2.pick, iv.entered],
  [s3.media, s3.pick, ...s3Entered],
  [pausedPick, knownPick, cp.entered, ce.entered, s3.p.media().at(-1)],
  [playPick(np, ne), fe.entered, ne.entered, np.media().at(-1)],
];
process.stdout.write(JSON.stringify(out));
"#;

    #[test]
    fn the_page_refuses_an_automatic_picture_in_picture_while_shown_full_screen_and_reports_each_video_once()
     {
        let dir = tempfile::tempdir().expect("temp dir");
        let script = dir.path().join("world.js");
        std::fs::write(&script, crate::webkit::services::WORLD_SCRIPT).expect("script");
        let output = std::process::Command::new("node")
            .args(["--input-type=module", "-e", PAGE_SCRIPT_HARNESS])
            .arg(&script)
            .output()
            .expect("node runs the page script");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let out: Value = serde_json::from_slice(&output.stdout).expect("json");
        let on = json!({"active": true});
        let ended = |flag| json!({"active": false, "ended": flag});
        let unloaded = json!({"active": false, "unloaded": true});
        let m =
            |playing, has_video| json!({"playing": playing, "hasVideo": has_video, "muted": false});
        assert_eq!(
            out,
            json!({
                "fs_keys": [[false, true, true], [false, true, true]],
                "auto_cases": [false, true, false, true, true, "notReady"],
                "close_webkit": [0, ["inline"], true, false],
                "reports": [
                    [on, on, unloaded],
                    [on],
                    [],
                    [on],
                    [on, ended(true), unloaded],
                    [on, ended(true)],
                    [on, ended(false)],
                    [on, ended(true)],
                    [on, ended(false)],
                ],
                "preview": [true, false, true, true, true, true, false, true],
                "split": [
                    [[m(true, true)], true, true],
                    [[m(false, false)], "nothingPlaying", false],
                    [[m(true, false)], "nothingPlaying", false, false],
                    ["nothingPlaying", true, false, true, m(true, true)],
                    [true, false, true, m(true, true)],
                ],
            })
        );
    }

    fn live_pip_tab(launch: &str) -> (Arc<AppCoordinator>, TabId) {
        let state = BrowserState::from_session(
            SessionData::fresh(LoadOptions::default()),
            1_795_000_000_000,
        );
        let store = Arc::new(BrowserStore::in_memory(state, IdGen::with_launch(launch)));
        let window = store
            .dispatch(Action::OpenWindow {
                kind: WindowKind::Main,
                profile: None,
                url: Some("https://example.test/watch".into()),
                frame: None,
            })
            .unwrap()
            .window
            .unwrap();
        let snap = store.snapshot();
        let tab = snap.active_tab(window.as_str()).unwrap().id.clone();
        let cfg = crate::CoordinatorConfig {
            scratch: true,
            ..Default::default()
        };
        let app = AppCoordinator::new(store, Arc::new(ardia_engine::MockBrowserEngine::new()), cfg);
        (app, tab)
    }

    #[test]
    fn hostile_pip_ended_and_unloaded_messages_do_not_mutate_state() {
        let (app, tab) = live_pip_tab("hostile-pip-tab");
        send_pip(&app, &tab, "main", true, json!({"active": true}));
        assert!(app.bridge.lock().media.book.pip_open.contains(&tab));
        for hostile in [
            json!({"active": false, "ended": "true"}),
            json!({"active": false, "ended": 1}),
            json!({"active": false, "ended": {}}),
            json!({"active": false, "ended": []}),
            json!({"active": false, "ended": null}),
            json!({"active": false, "unloaded": "true"}),
            json!({"active": false, "unloaded": 1}),
            json!({"active": false, "unloaded": null}),
            json!({"active": "false", "ended": true}),
        ] {
            send_pip(&app, &tab, "main", true, hostile);
            assert!(app.bridge.lock().media.book.pip_open.contains(&tab));
            with_book(|book| {
                let r = &book.tabs.get(&tab).expect("tab media").rule;
                assert!(r.reported_active() && !r.held_until_back() && !r.awaiting_next_play());
            });
        }
        app.webkit_media_closed(&tab);
    }

    #[test]
    fn autoplay_next_reopen_user_dismiss_unload_commit_and_frame_scoping() {
        let mut p = pip();
        p.aways(&[(false, true, Open)])
            .rep_ok("main", json!({"active": true}), true)
            .rep_ok("main", json!({"active": false, "ended": true}), false);
        assert!(!p.0.held_until_back() && p.0.awaiting_next_play());
        p.looks(&[(false, true, false, Nothing), (false, true, true, Open)]);
        p.0.answered_with_retry(p.0.open_requests(), false, true);
        assert!(p.0.awaiting_next_play());
        p.sees(&[(false, Open)]);
        assert!(!p.0.awaiting_next_play());
        p.sees(&[(true, Close)]);

        let mut p = Pip::active_away("main");
        let (_, r) =
            p.0.report(&json!({"active": false, "ended": false}), "main")
                .unwrap();
        assert!(r.held_now && p.0.held_until_back() && !p.0.awaiting_next_play());
        p.sees(&[(false, Nothing)]);

        let mut p = Pip::active_away("main");
        p.rep_ok("main", json!({"active": false, "unloaded": true}), false);
        assert!(!p.0.held_until_back() && !p.0.awaiting_next_play());
        p.sees(&[(false, Nothing)]);

        let mut p = Pip::ended_away("main");
        assert!(p.0.awaiting_next_play());
        p.0.committed();
        assert!(!p.0.awaiting_next_play());
        p.sees(&[(false, Nothing)]);

        let mut p = Pip::ended_away("embed-1");
        assert_eq!(p.0.awaiting_next_play_frame(), Some("embed-1"));
        p.rep_none("embed-1", json!({"active": false, "unloaded": true}));
        assert!(!p.0.awaiting_next_play() && p.0.awaiting_next_play_frame().is_none());
        p.sees(&[(false, Nothing)]);

        let mut p = pip();
        p.aways(&[(false, false, Open)]);
        assert!(p.0.active_or_opening());
        p.0.committed();
        assert!(!p.0.active_or_opening());
        p.looks(&[(true, true, false, Nothing)]);

        let mut p = Pip::active_away("main");
        p.0.committed();
        assert!(p.0.active_or_opening());
        p.sees(&[(true, Close)]);

        let mut scoped = Pip::ended_away("embed-1");
        let mut playing = HashSet::new();
        playing.insert("ad-iframe".to_owned());
        let exp = scoped.0.awaiting_next_play_frame().map(str::to_owned);
        let has = |s: &HashSet<String>| exp.as_deref().is_some_and(|f| s.contains(f));
        assert!(exp.as_deref() == Some("embed-1") && !has(&playing));
        scoped.looks(&[(false, true, false, Nothing)]);
        playing.insert("embed-1".to_owned());
        assert!(has(&playing));
        scoped.sees(&[(false, Open)]);
    }

    #[test]
    fn retry_cap_nothing_playing_and_iframe_unload_return_reset() {
        let mut initial = pip();
        initial.aways(&[(false, false, Open)]);
        assert!(initial.retry_in("main"));
        initial.sees(&[(false, Open)]);
        assert!(!initial.reopened("main"));

        let mut capped = Pip::ended_away("main");
        for _ in 0..NOT_READY_MAX_RETRIES {
            capped.sees(&[(false, Open)]);
            assert!(capped.retry_in("main"));
        }
        capped.sees(&[(false, Open)]);
        assert!(!capped.retry_in("main"));
        assert_eq!(capped.0.awaiting_next_play_frame(), Some("main"));
        capped.sees(&[(false, Open)]);
        assert!(capped.reopened("main") && !capped.reopened("other"));

        let mut initial_none = pip();
        initial_none.aways(&[(false, false, Open)]);
        assert!(!initial_none.answer_in(AutoPipAnswer::NothingPlaying, "main"));
        assert!(!initial_none.0.awaiting_next_play());
        initial_none.sees(&[(false, Nothing)]);

        for (frame, ans, unload) in [
            ("embed-1", AutoPipAnswer::NothingPlaying, false),
            ("embed-2", AutoPipAnswer::NothingPlaying, true),
            ("main", AutoPipAnswer::Failed, false),
        ] {
            let mut p = Pip::ended_away(frame);
            p.sees(&[(false, Open)]);
            assert!(!p.0.awaiting_next_play() && !p.answer_in(ans, frame));
            if ans == AutoPipAnswer::NothingPlaying {
                assert_eq!(p.0.awaiting_next_play_frame(), Some(frame));
                if !unload {
                    p.looks(&[(false, true, false, Nothing), (false, true, true, Open)]);
                    assert!(p.reopened(frame));
                    continue;
                }
                p.rep_none(frame, json!({"active": false, "unloaded": true}));
            }
            assert!(!p.0.awaiting_next_play());
            p.sees(&[(false, Nothing)]);
        }

        let (app, tab) = live_pip_tab("iframe-unload-return-reset-tab");
        with_book(|book| {
            let media = book.tabs.entry(tab.clone()).or_default();
            media.rule = Pip::ended_away("embed-1").0;
            media.pip_return_scheduled = true;
            media.pip_return_retries = 3;
        });
        send_pip(
            &app,
            &tab,
            "embed-1",
            false,
            json!({"active": false, "unloaded": true}),
        );
        with_book(|book| {
            let m = book.tabs.get(&tab).expect("tab media");
            assert!(!m.rule.awaiting_next_play() && !m.pip_return_scheduled);
            assert_eq!((m.pip_return_retries, m.document_generation), (0, 1));
        });
        app.webkit_media_closed(&tab);
    }
}
