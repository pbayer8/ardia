use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{Value, json};

pub const ID_PREFIX: &str = "wk-download-";
pub const STAGING_PREFIX: &str = ".ardia-download-";

pub type Reporter = Arc<dyn Fn(String, Value) + Send + Sync>;
pub type Answer = Box<dyn FnOnce(Option<PathBuf>, bool) + Send>;
pub type Resolver = Arc<dyn Fn(String, Answer) + Send + Sync>;

#[derive(Clone)]
struct Services {
    report: Reporter,
    resolve: Resolver,
}

fn services() -> &'static Mutex<Option<Services>> {
    static SERVICES: OnceLock<Mutex<Option<Services>>> = OnceLock::new();
    SERVICES.get_or_init(|| Mutex::new(None))
}

pub fn install(report: Reporter, resolve: Resolver) {
    if let Ok(mut slot) = services().lock() {
        *slot = Some(Services { report, resolve });
    }
}

fn current() -> Option<Services> {
    services().lock().ok().and_then(|s| s.clone())
}

pub fn handles(id: &str) -> bool {
    id.starts_with(ID_PREFIX)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Running,
    Pausing,
    Paused,
    Resuming,
    Finished,
    Failed,
    Cancelled,
}

impl Phase {
    pub fn is_done(self) -> bool {
        matches!(self, Phase::Finished | Phase::Failed | Phase::Cancelled)
    }

    pub fn is_paused(self) -> bool {
        matches!(self, Phase::Pausing | Phase::Paused | Phase::Resuming)
    }

    pub fn state(self) -> &'static str {
        match self {
            Phase::Running | Phase::Pausing | Phase::Paused | Phase::Resuming => "downloading",
            Phase::Finished => "finished",
            Phase::Failed => "failed",
            Phase::Cancelled => "cancelled",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResumeStep {
    Now,
    AfterPause,
    Ignore,
}

pub fn resume_step(phase: Phase) -> ResumeStep {
    match phase {
        Phase::Paused => ResumeStep::Now,
        Phase::Pausing => ResumeStep::AfterPause,
        _ => ResumeStep::Ignore,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PauseSettled {
    pub detach: bool,
    pub paused: bool,
    pub resume: bool,
    pub keeps_resume_data: bool,
}

pub fn pause_settled(phase: Phase, ours: bool, queued: bool) -> PauseSettled {
    let pausing = phase == Phase::Pausing;
    PauseSettled {
        detach: ours,
        paused: pausing,
        resume: pausing && queued,
        keeps_resume_data: matches!(phase, Phase::Pausing | Phase::Paused),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn report_json(
    id: &str,
    url: &str,
    filename: &str,
    path: &str,
    phase: Phase,
    received: i64,
    total: i64,
    speed: f64,
    mime_type: &str,
    profile: &str,
    private: bool,
    staging: Option<&str>,
    start_time: f64,
) -> Value {
    json!({
        "id": id, "url": url, "filename": filename, "path": path, "state": phase.state(),
        "paused": phase.is_paused(), "received": received as f64, "total": total as f64,
        "speed": speed, "mimeType": mime_type, "profile": profile, "offTheRecord": private,
        "staging": staging, "startTime": start_time,
    })
}

pub fn placed_candidates(final_path: &std::path::Path) -> impl Iterator<Item = PathBuf> + '_ {
    let stem = final_path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = final_path
        .extension()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let folder = final_path.parent().map(PathBuf::from).unwrap_or_default();
    (0..=9999).map(move |n| {
        let name = if n == 0 {
            final_path
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        } else if ext.is_empty() {
            format!("{stem} ({n})")
        } else {
            format!("{stem} ({n}).{ext}")
        };
        folder.join(name)
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResumeSource {
    ResumeData,
    Restart(String),
}

pub fn resume_source(has_resume_data: bool, url: &str) -> Option<ResumeSource> {
    if has_resume_data {
        return Some(ResumeSource::ResumeData);
    }
    url::Url::parse(url)
        .ok()
        .map(|parsed| ResumeSource::Restart(parsed.to_string()))
}

pub fn quarantine_url(url: &str) -> Option<String> {
    let mut parsed = url::Url::parse(url).ok()?;
    if !matches!(parsed.scheme(), "http" | "https" | "ftp") {
        return None;
    }
    let _ = parsed.set_username("");
    let _ = parsed.set_password(None);
    Some(parsed.to_string())
}

#[cfg(target_os = "macos")]
mod mac {
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;
    use std::ffi::{CString, c_void};
    use std::os::unix::ffi::OsStrExt as _;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Instant;

    use block2::RcBlock;
    use objc2::rc::{Retained, Weak};
    use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
    use objc2::{MainThreadMarker, MainThreadOnly, Message as _, define_class, msg_send, sel};
    use objc2_foundation::{NSString, NSURL};
    use objc2_web_kit::WKWebView;

    use super::*;

    struct Item {
        uuid: String,
        download: Option<Retained<AnyObject>>,
        progress: Option<ProgressWatch>,
        web: Option<Weak<WKWebView>>,
        url: String,
        referrer: Option<String>,
        profile: String,
        private: bool,
        phase: Phase,
        filename: String,
        path: String,
        final_path: Option<PathBuf>,
        replaces: Option<FileIdentity>,
        staging: Option<PathBuf>,
        received: i64,
        total: i64,
        speed: f64,
        mime_type: String,
        resume_data: Option<Retained<AnyObject>>,
        resume_queued: bool,
        sampled_at: Instant,
        sampled_bytes: i64,
        reported_at: Option<Instant>,
        started: f64,
    }

    impl Item {
        fn id(&self) -> String {
            format!("{ID_PREFIX}{}", self.uuid)
        }

        fn staging_file(&self) -> Option<PathBuf> {
            self.staging.as_ref().map(|s| {
                s.join(if self.filename.is_empty() {
                    "download"
                } else {
                    &self.filename
                })
            })
        }
    }

    struct ProgressWatch {
        progress: Retained<AnyObject>,
        observer: Retained<DownloadDelegate>,
    }

    impl ProgressWatch {
        fn start(progress: Retained<AnyObject>, observer: Retained<DownloadDelegate>) -> Self {
            unsafe {
                let _: () = msg_send![
                    &*progress,
                    addObserver: &*observer,
                    forKeyPath: &*NSString::from_str(PROGRESS_KEY_PATH),
                    options: 1usize,
                    context: std::ptr::null_mut::<c_void>()
                ];
            }
            Self { progress, observer }
        }
    }

    impl Drop for ProgressWatch {
        fn drop(&mut self) {
            unsafe {
                let _: () = msg_send![
                    &*self.progress,
                    removeObserver: &*self.observer,
                    forKeyPath: &*NSString::from_str(PROGRESS_KEY_PATH)
                ];
            }
        }
    }

    const PROGRESS_KEY_PATH: &str = "completedUnitCount";

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct FileIdentity {
        device: u64,
        inode: u64,
    }

    pub fn identity(path: &Path) -> Option<FileIdentity> {
        use std::os::unix::fs::MetadataExt as _;
        let meta = std::fs::symlink_metadata(path).ok()?;
        Some(FileIdentity {
            device: meta.dev(),
            inode: meta.ino(),
        })
    }

    pub(super) struct Destination {
        pub(super) accept: Box<dyn FnOnce(Option<PathBuf>, bool)>,
        pub(super) fallback: PathBuf,
        pub(super) name: String,
    }

    pub(super) fn park_destination(waiting: Destination) -> Option<u64> {
        if DESTINATIONS_CLOSED.with(Cell::get) {
            (waiting.accept)(None, false);
            return None;
        }
        let id = NEXT_DESTINATION.with(|next| {
            let id = next.get() + 1;
            next.set(id);
            id
        });
        DESTINATIONS.with(|parked| parked.borrow_mut().insert(id, waiting));
        Some(id)
    }

    pub(super) fn give_destination(id: u64, folder: Option<PathBuf>, ask: bool) {
        if MainThreadMarker::new().is_none() {
            crate::counted::main_queue::later_under(
                crate::counted::token(),
                std::time::Duration::ZERO,
                move || give_destination(id, folder, ask),
            );
            return;
        }
        let place = DESTINATIONS.with(|parked| {
            parked.borrow().get(&id).map(|waiting| {
                (
                    folder.unwrap_or_else(|| waiting.fallback.clone()),
                    waiting.name.clone(),
                )
            })
        });
        let Some((folder, name)) = place else {
            return;
        };
        if !ask || background() {
            finish_destination(id, Some(folder.join(&name)), false);
        } else {
            ask_where(
                folder,
                name,
                Box::new(move |chosen| finish_destination(id, chosen, true)),
            );
        }
    }

    pub(super) fn finish_destination(id: u64, target: Option<PathBuf>, replacing: bool) {
        let waiting = DESTINATIONS.with(|parked| parked.borrow_mut().remove(&id));
        if let Some(waiting) = waiting {
            (waiting.accept)(target, replacing);
        }
    }

    pub fn answer_waiting_destinations() {
        DESTINATIONS_CLOSED.with(|closed| closed.set(true));
        let parked = DESTINATIONS.with(|parked| std::mem::take(&mut *parked.borrow_mut()));
        for (_, waiting) in parked {
            (waiting.accept)(None, false);
        }
    }

    pub(super) struct TickLatch(AtomicBool);

    impl TickLatch {
        pub(super) const fn new() -> Self {
            Self(AtomicBool::new(false))
        }

        pub(super) fn arm(&self) -> bool {
            !self.0.swap(true, Ordering::AcqRel)
        }

        pub(super) fn release(&self) {
            self.0.store(false, Ordering::Release);
        }
    }

    static TICK_QUEUED: TickLatch = TickLatch::new();

    thread_local! {
        static ITEMS: RefCell<HashMap<String, Item>> = RefCell::new(HashMap::new());
        static DELEGATE: RefCell<Option<Retained<DownloadDelegate>>> = const { RefCell::new(None) };
        static RESUME_HOSTS: RefCell<HashMap<(String, bool), Retained<WKWebView>>> = RefCell::new(HashMap::new());
        static DESTINATIONS: RefCell<HashMap<u64, Destination>> = RefCell::new(HashMap::new());
        static NEXT_DESTINATION: Cell<u64> = const { Cell::new(0) };
        static DESTINATIONS_CLOSED: Cell<bool> = const { Cell::new(false) };
    }

    fn resume_host(profile: &str, private: bool) -> Option<Retained<WKWebView>> {
        let mtm = MainThreadMarker::new()?;
        let key = (profile.to_owned(), private);
        if let Some(host) = RESUME_HOSTS.with(|h| h.borrow().get(&key).cloned()) {
            return Some(host);
        }
        let store = crate::webkit::page::store_for(profile, private)?;
        let host = unsafe {
            let configuration = objc2_web_kit::WKWebViewConfiguration::new(mtm);
            configuration.setWebsiteDataStore(&store);
            WKWebView::initWithFrame_configuration(
                WKWebView::alloc(mtm),
                objc2_foundation::NSRect::ZERO,
                &configuration,
            )
        };
        RESUME_HOSTS.with(|h| h.borrow_mut().insert(key, host.clone()));
        Some(host)
    }

    pub fn release_private_hosts(base: &str) -> usize {
        RESUME_HOSTS.with(|hosts| {
            let mut hosts = hosts.borrow_mut();
            let before = hosts.len();
            hosts.retain(|(profile, private), _| {
                !*private || crate::webkit::page::private_base(profile) != base
            });
            before - hosts.len()
        })
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "ArdiaGpuiWebKitDownloads"]
        pub struct DownloadDelegate;

        unsafe impl NSObjectProtocol for DownloadDelegate {}

        impl DownloadDelegate {
            #[unsafe(method(download:decideDestinationUsingResponse:suggestedFilename:completionHandler:))]
            fn decide(
                &self,
                download: &AnyObject,
                response: &AnyObject,
                suggested: &NSString,
                handler: &block2::DynBlock<dyn Fn(*mut NSURL)>,
            ) {
                let handler = handler.copy();
                decide_destination(download, response, &suggested.to_string(), handler);
            }

            #[unsafe(method(downloadDidFinish:))]
            fn finished(&self, download: &AnyObject) {
                did_finish(download);
            }

            #[unsafe(method(download:didFailWithError:resumeData:))]
            fn failed(&self, download: &AnyObject, error: &AnyObject, resume: Option<&AnyObject>) {
                did_fail(download, error, resume);
            }

            #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
            fn observe(
                &self,
                _key: Option<&NSString>,
                _object: Option<&AnyObject>,
                _change: Option<&AnyObject>,
                _context: *mut c_void,
            ) {
                if !TICK_QUEUED.arm() {
                    return;
                }
                unsafe {
                    let _: () = msg_send![
                        self,
                        performSelectorOnMainThread: sel!(ardiaDownloadTick),
                        withObject: None::<&AnyObject>,
                        waitUntilDone: false
                    ];
                }
            }

            #[unsafe(method(ardiaDownloadTick))]
            fn tick(&self) {
                TICK_QUEUED.release();
                progress_tick();
            }
        }
    );

    fn delegate() -> Option<Retained<DownloadDelegate>> {
        let mtm = MainThreadMarker::new()?;
        Some(DELEGATE.with(|d| {
            d.borrow_mut()
                .get_or_insert_with(|| {
                    let this = DownloadDelegate::alloc(mtm).set_ivars(());
                    unsafe { msg_send![super(this), init] }
                })
                .clone()
        }))
    }

    fn same(a: &AnyObject, b: &AnyObject) -> bool {
        std::ptr::eq(a, b)
    }

    fn key_of(download: &AnyObject) -> Option<String> {
        ITEMS.with(|items| {
            items
                .borrow()
                .iter()
                .find(|(_, item)| item.download.as_deref().is_some_and(|d| same(d, download)))
                .map(|(k, _)| k.clone())
        })
    }

    fn with_item<R>(key: &str, run: impl FnOnce(&mut Item) -> R) -> Option<R> {
        ITEMS.with(|items| items.borrow_mut().get_mut(key).map(run))
    }

    fn report(key: &str) {
        let Some((profile, payload)) = with_item(key, |item| {
            (
                item.profile.clone(),
                report_json(
                    &item.id(),
                    &item.url,
                    &item.filename,
                    &item.path,
                    item.phase,
                    item.received,
                    item.total,
                    item.speed,
                    &item.mime_type,
                    &item.profile,
                    item.private,
                    item.staging.as_ref().and_then(|s| s.to_str()),
                    item.started,
                ),
            )
        }) else {
            return;
        };
        if let Some(services) = current() {
            (services.report)(profile, payload);
        }
    }

    fn url_string(url: Option<Retained<NSURL>>) -> String {
        url.and_then(|u| u.absoluteString())
            .map(|s| s.to_string())
            .unwrap_or_default()
    }

    fn attach(key: &str, download: &AnyObject) {
        let Some(delegate) = delegate() else {
            return;
        };
        unsafe {
            let _: () = msg_send![download, setDelegate: &*delegate];
        }
        let progress: Option<Retained<AnyObject>> = unsafe { msg_send![download, progress] };
        let watch = progress.map(|progress| ProgressWatch::start(progress, delegate));
        with_item(key, |item| {
            item.download = Some(download.retain());
            item.progress = watch;
        });
    }

    fn detach(key: &str) {
        with_item(key, |item| {
            item.progress = None;
            item.download = None;
        });
    }

    pub fn adopt(download: &AnyObject, profile: &str, private: bool, web: &WKWebView) {
        let request: Option<Retained<AnyObject>> = unsafe { msg_send![download, originalRequest] };
        let url = request
            .as_ref()
            .map(|r| {
                let u: Option<Retained<NSURL>> = unsafe { msg_send![&**r, URL] };
                url_string(u)
            })
            .unwrap_or_default();
        let referrer = unsafe { web.backForwardList().currentItem() }
            .and_then(|item| unsafe { item.URL() }.absoluteString())
            .map(|s| s.to_string());
        let uuid = objc2_foundation::NSUUID::new().UUIDString().to_string();
        let key = format!("{ID_PREFIX}{uuid}");
        let item = Item {
            uuid,
            download: None,
            progress: None,
            web: Some(Weak::from_retained(&web.retain())),
            url,
            referrer,
            profile: profile.to_owned(),
            private,
            phase: Phase::Running,
            filename: String::new(),
            path: String::new(),
            final_path: None,
            replaces: None,
            staging: None,
            received: 0,
            total: 0,
            speed: 0.0,
            mime_type: String::new(),
            resume_data: None,
            resume_queued: false,
            sampled_at: Instant::now(),
            sampled_bytes: 0,
            reported_at: None,
            started: super::super::certs::now_seconds() * 1000.0,
        };
        ITEMS.with(|items| items.borrow_mut().insert(key.clone(), item));
        attach(&key, download);
    }

    fn progress_tick() {
        let keys: Vec<String> = ITEMS.with(|items| items.borrow().keys().cloned().collect());
        for key in keys {
            let due = with_item(&key, |item| {
                if item.phase != Phase::Running {
                    return false;
                }
                let Some(ProgressWatch { progress, .. }) = &item.progress else {
                    return false;
                };
                let done: i64 = unsafe { msg_send![&**progress, completedUnitCount] };
                let total: i64 = unsafe { msg_send![&**progress, totalUnitCount] };
                item.received = done;
                item.total = total.max(0);
                let elapsed = item.sampled_at.elapsed().as_secs_f64();
                if elapsed >= 0.5 {
                    item.speed = (item.received - item.sampled_bytes) as f64 / elapsed;
                    item.sampled_at = Instant::now();
                    item.sampled_bytes = item.received;
                }
                let due = item
                    .reported_at
                    .is_none_or(|at| at.elapsed().as_secs_f64() >= 0.25);
                if due {
                    item.reported_at = Some(Instant::now());
                }
                due
            })
            .unwrap_or(false);
            if due {
                report(&key);
            }
        }
    }

    fn make_staging(folder: &Path, uuid: &str) -> Option<PathBuf> {
        let staging = folder.join(format!("{STAGING_PREFIX}{uuid}"));
        let raw = CString::new(staging.as_os_str().as_bytes()).ok()?;
        (unsafe { libc::mkdir(raw.as_ptr(), 0o700) } == 0).then_some(staging)
    }

    fn drop_staging(key: &str) {
        if let Some(Some(staging)) = with_item(key, |item| item.staging.take()) {
            let _ = std::fs::remove_dir_all(staging);
        }
    }

    fn file_url(path: &Path) -> Retained<NSURL> {
        NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()))
    }

    fn background() -> bool {
        std::env::var("ARDIA_BACKGROUND").is_ok_and(|v| !v.is_empty() && v != "0")
    }

    fn decide_destination(
        download: &AnyObject,
        response: &AnyObject,
        suggested: &str,
        handler: RcBlock<dyn Fn(*mut NSURL)>,
    ) {
        let Some(key) = key_of(download).filter(|_| !DESTINATIONS_CLOSED.with(Cell::get)) else {
            handler.call((std::ptr::null_mut(),));
            return;
        };
        if let Some(Some(file)) = with_item(&key, |item| item.staging_file()) {
            let _ = std::fs::remove_file(&file);
            with_item(&key, |item| item.path = file.to_string_lossy().into_owned());
            report(&key);
            handler.call((Retained::as_ptr(&file_url(&file)).cast_mut(),));
            return;
        }
        let response_name: Option<Retained<NSString>> =
            unsafe { msg_send![response, suggestedFilename] };
        let fallback_name = response_name
            .as_ref()
            .map(|n| n.to_string())
            .unwrap_or_else(|| "download".into());
        let name = super::super::page_text::safe_download_name(if suggested.is_empty() {
            &fallback_name
        } else {
            suggested
        });
        let mime: Option<Retained<NSString>> = unsafe { msg_send![response, MIMEType] };
        let expected: i64 = unsafe { msg_send![response, expectedContentLength] };
        let profile = with_item(&key, |item| {
            item.mime_type = mime.map(|m| m.to_string()).unwrap_or_default();
            item.total = expected.max(0);
            item.profile.clone()
        })
        .unwrap_or_default();
        let fallback = downloads_folder();
        let reply =
            crate::webkit::answer::Answer::new(None, move |file: Option<PathBuf>| match file {
                Some(file) => handler.call((Retained::as_ptr(&file_url(&file)).cast_mut(),)),
                None => handler.call((std::ptr::null_mut(),)),
            });
        let accept = move |target: Option<PathBuf>, replacing: bool| {
            let done = with_item(&key, |item| item.phase.is_done()).unwrap_or(true);
            if done {
                reply.give(None);
                return;
            }
            let uuid = with_item(&key, |item| item.uuid.clone()).unwrap_or_default();
            let staging = target
                .as_ref()
                .and_then(|t| t.parent().and_then(|folder| make_staging(folder, &uuid)));
            let (Some(target), Some(staging)) = (target.clone(), staging) else {
                with_item(&key, |item| {
                    item.phase = if target.is_none() {
                        Phase::Cancelled
                    } else {
                        Phase::Failed
                    }
                });
                report(&key);
                reply.give(None);
                return;
            };
            let filename = target
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "download".into());
            let file = staging.join(&filename);
            let replaces = replacing.then(|| identity(&target)).flatten();
            with_item(&key, |item| {
                item.final_path = Some(target.clone());
                item.replaces = replaces;
                item.staging = Some(staging.clone());
                item.filename = filename.clone();
                item.path = file.to_string_lossy().into_owned();
            });
            report(&key);
            reply.give(Some(file));
        };
        let Some(services) = current() else {
            accept(Some(fallback.join(&name)), false);
            return;
        };
        let name_for_panel = name;
        let Some(parked) = park_destination(Destination {
            accept: Box::new(accept),
            fallback,
            name: name_for_panel,
        }) else {
            return;
        };
        (services.resolve)(
            profile,
            Box::new(move |folder, ask| give_destination(parked, folder, ask)),
        );
    }

    fn downloads_folder() -> PathBuf {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default()
            .join("Downloads")
    }

    fn ask_where(folder: PathBuf, name: String, done: Box<dyn FnOnce(Option<PathBuf>)>) {
        unsafe {
            let panel: Retained<AnyObject> = msg_send![objc2::class!(NSSavePanel), savePanel];
            let _: () = msg_send![&*panel, setDirectoryURL: &*file_url(&folder)];
            let _: () = msg_send![&*panel, setNameFieldStringValue: &*NSString::from_str(&name)];
            let keep = panel.clone();
            let done = RefCell::new(Some(done));
            let carried = crate::counted::carried();
            let block = RcBlock::new(move |response: isize| {
                let _counting = carried.enter();
                let chosen = (response == 1)
                    .then(|| {
                        let url: Option<Retained<NSURL>> = msg_send![&*keep, URL];
                        url.and_then(|u| u.path())
                            .map(|p| PathBuf::from(p.to_string()))
                    })
                    .flatten();
                if let Some(done) = done.borrow_mut().take() {
                    done(chosen);
                }
            });
            let _: () = msg_send![&*panel, beginWithCompletionHandler: &*block];
        }
    }

    #[cfg(test)]
    pub fn place(
        file: &Path,
        final_path: &Path,
        replacing: Option<FileIdentity>,
    ) -> Option<PathBuf> {
        place_checked(file, final_path, replacing, || {}, || {})
    }

    pub fn place_checked(
        file: &Path,
        final_path: &Path,
        replacing: Option<FileIdentity>,
        before_swap: impl FnOnce(),
        after_swap: impl FnOnce(),
    ) -> Option<PathBuf> {
        let from = CString::new(file.as_os_str().as_bytes()).ok()?;
        if replacing.is_some() && identity(final_path) == replacing {
            let to = CString::new(final_path.as_os_str().as_bytes()).ok()?;
            before_swap();
            if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_SWAP) } == 0 {
                after_swap();
                if identity(file) == replacing {
                    let _ = std::fs::remove_file(file);
                    return Some(final_path.to_path_buf());
                }
                ardia_telemetry::counts::count("webkit_download_replace_targets_changed");
                if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_SWAP) } != 0 {
                    keep_displaced(file, final_path);
                    return Some(final_path.to_path_buf());
                }
            }
        }
        place_numbered(&from, final_path)
    }

    pub fn settle_staged(
        staging: &Path,
        file: &Path,
        final_path: &Path,
        replacing: Option<FileIdentity>,
        before_swap: impl FnOnce(),
        after_swap: impl FnOnce(),
    ) -> Option<PathBuf> {
        let ours = identity(file);
        let placed = place_checked(file, final_path, replacing, before_swap, after_swap);
        let holds_someone_elses = identity(file).is_some_and(|now| Some(now) != ours);
        if !holds_someone_elses {
            let _ = std::fs::remove_dir_all(staging);
        }
        placed
    }

    fn keep_displaced(displaced: &Path, final_path: &Path) -> bool {
        let Ok(from) = CString::new(displaced.as_os_str().as_bytes()) else {
            return false;
        };
        place_numbered(&from, final_path).is_some()
    }

    fn place_numbered(from: &CString, final_path: &Path) -> Option<PathBuf> {
        for candidate in placed_candidates(final_path) {
            let to = CString::new(candidate.as_os_str().as_bytes()).ok()?;
            if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) } == 0 {
                return Some(candidate);
            }
            if std::io::Error::last_os_error().raw_os_error() != Some(libc::EEXIST) {
                return None;
            }
        }
        None
    }

    pub fn mark_downloaded(file: &Path, source: &str, referrer: Option<&str>, private: bool) {
        let origins: Vec<String> = if private {
            Vec::new()
        } else {
            [Some(source), referrer]
                .into_iter()
                .flatten()
                .filter_map(quarantine_url)
                .collect()
        };
        unsafe {
            let properties: Retained<AnyObject> =
                msg_send![objc2::class!(NSMutableDictionary), dictionary];
            let set = |key: &str, value: &AnyObject| {
                let _: () =
                    msg_send![&*properties, setObject: value, forKey: &*NSString::from_str(key)];
            };
            let bundle: Retained<AnyObject> = msg_send![objc2::class!(NSBundle), mainBundle];
            let name: Option<Retained<NSString>> = msg_send![
                &*bundle,
                objectForInfoDictionaryKey: &*NSString::from_str("CFBundleName")
            ];
            let name = name.unwrap_or_else(|| NSString::from_str("Ardia"));
            set("LSQuarantineAgentName", &name);
            set(
                "LSQuarantineType",
                &NSString::from_str("LSQuarantineTypeWebDownload"),
            );
            let now: Retained<AnyObject> = msg_send![objc2::class!(NSDate), date];
            set("LSQuarantineTimeStamp", &now);
            let identifier: Option<Retained<NSString>> = msg_send![&*bundle, bundleIdentifier];
            if let Some(identifier) = identifier {
                set("LSQuarantineAgentBundleIdentifier", &identifier);
            }
            if let Some(first) = origins
                .first()
                .and_then(|o| NSURL::URLWithString(&NSString::from_str(o)))
            {
                set("LSQuarantineDataURL", &first);
            }
            if let Some(second) = origins
                .get(1)
                .and_then(|o| NSURL::URLWithString(&NSString::from_str(o)))
            {
                set("LSQuarantineOriginURL", &second);
            }
            let url = file_url(file);
            let ok: bool = msg_send![
                &*url,
                setResourceValue: &*properties,
                forKey: &*NSString::from_str("NSURLQuarantinePropertiesKey"),
                error: std::ptr::null_mut::<*mut AnyObject>()
            ];
            if !ok {
                log::info!("[webkit] quarantine not set on a download");
            }
            if origins.is_empty() {
                return;
            }
            let list: Retained<AnyObject> = msg_send![objc2::class!(NSMutableArray), array];
            for origin in &origins {
                let _: () = msg_send![&*list, addObject: &*NSString::from_str(origin)];
            }
            let data: Option<Retained<AnyObject>> = msg_send![
                objc2::class!(NSPropertyListSerialization),
                dataWithPropertyList: &*list,
                format: 200usize,
                options: 0usize,
                error: std::ptr::null_mut::<*mut AnyObject>()
            ];
            let Some(data) = data else {
                return;
            };
            let bytes: *const c_void = msg_send![&*data, bytes];
            let length: usize = msg_send![&*data, length];
            let (Ok(path), Ok(name)) = (
                CString::new(file.as_os_str().as_bytes()),
                CString::new("com.apple.metadata:kMDItemWhereFroms"),
            ) else {
                return;
            };
            libc::setxattr(
                path.as_ptr(),
                name.as_ptr(),
                bytes,
                length,
                0,
                libc::XATTR_NOFOLLOW,
            );
        }
    }

    fn did_finish(download: &AnyObject) {
        let Some(key) = key_of(download) else {
            return;
        };
        detach(&key);
        let snapshot = with_item(&key, |item| {
            (
                item.staging_file(),
                item.staging.clone(),
                item.final_path.clone(),
                item.replaces,
                item.url.clone(),
                item.referrer.clone(),
                item.private,
            )
        });
        if let Some((
            Some(file),
            Some(staging),
            Some(final_path),
            replaces,
            url,
            referrer,
            private,
        )) = snapshot
        {
            mark_downloaded(&file, &url, referrer.as_deref(), private);
            with_item(&key, |item| item.staging = None);
            let placed = settle_staged(&staging, &file, &final_path, replaces, || {}, || {});
            with_item(&key, |item| match &placed {
                Some(placed) => {
                    item.path = placed.to_string_lossy().into_owned();
                    item.filename = placed
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    item.phase = Phase::Finished;
                    if let Ok(meta) = std::fs::metadata(placed) {
                        item.received = meta.len() as i64;
                        item.total = meta.len() as i64;
                    }
                }
                None => item.phase = Phase::Failed,
            });
            if let Some(placed) = &placed {
                mark_downloaded(placed, &url, referrer.as_deref(), private);
            }
        } else {
            with_item(&key, |item| item.phase = Phase::Failed);
        }
        drop_staging(&key);
        report(&key);
    }

    fn did_fail(download: &AnyObject, error: &AnyObject, resume: Option<&AnyObject>) {
        let Some(key) = key_of(download) else {
            return;
        };
        detach(&key);
        let code: isize = unsafe { msg_send![error, code] };
        let (drop, resume_now) = with_item(&key, |item| match item.phase {
            Phase::Pausing | Phase::Paused => {
                if let Some(resume) = resume {
                    item.resume_data = Some(resume.retain());
                }
                item.phase = Phase::Paused;
                (false, std::mem::take(&mut item.resume_queued))
            }
            Phase::Finished | Phase::Failed | Phase::Cancelled => (false, false),
            Phase::Running | Phase::Resuming => {
                item.phase = if code == -999 {
                    Phase::Cancelled
                } else {
                    Phase::Failed
                };
                (true, false)
            }
        })
        .unwrap_or((false, false));
        if drop {
            drop_staging(&key);
        }
        report(&key);
        if resume_now {
            command("resume", &key);
        }
    }

    pub fn command(action: &str, id: &str) {
        let Some(phase) = with_item(id, |item| item.phase) else {
            return;
        };
        match action {
            "cancel" => {
                if phase.is_done() {
                    return;
                }
                let download = with_item(id, |item| {
                    item.phase = Phase::Cancelled;
                    item.resume_data = None;
                    item.download.clone()
                })
                .flatten();
                detach(id);
                report(id);
                match download {
                    Some(download) => {
                        let key = id.to_owned();
                        let block = RcBlock::new(move |_: *mut AnyObject| {
                            let key = key.clone();
                            drop_staging(&key);
                        });
                        unsafe {
                            let _: () = msg_send![&*download, cancel: &*block];
                        }
                    }
                    None => drop_staging(id),
                }
            }
            "pause" => {
                if phase != Phase::Running {
                    return;
                }
                let Some(download) = with_item(id, |item| item.download.clone()).flatten() else {
                    return;
                };
                with_item(id, |item| item.phase = Phase::Pausing);
                report(id);
                let key = id.to_owned();
                let paused_download = download.clone();
                let carried = crate::counted::carried();
                let block = RcBlock::new(move |data: *mut AnyObject| {
                    let _counting = carried.enter();
                    let settled = with_item(&key, |item| {
                        let ours = item
                            .download
                            .as_deref()
                            .is_some_and(|d| same(d, &paused_download));
                        let settled = pause_settled(item.phase, ours, item.resume_queued);
                        if settled.keeps_resume_data
                            && !data.is_null()
                            && (settled.paused || item.resume_data.is_none())
                        {
                            item.resume_data = unsafe { Retained::retain(data) };
                        }
                        if settled.paused {
                            item.phase = Phase::Paused;
                        }
                        if settled.resume {
                            item.resume_queued = false;
                        }
                        settled
                    });
                    let Some(settled) = settled else {
                        return;
                    };
                    if settled.detach {
                        detach(&key);
                    }
                    if settled.paused {
                        report(&key);
                    }
                    if settled.resume {
                        command("resume", &key);
                    }
                });
                unsafe {
                    let _: () = msg_send![&*download, cancel: &*block];
                }
            }
            "resume" => {
                match resume_step(phase) {
                    ResumeStep::Now => {}
                    ResumeStep::AfterPause => {
                        with_item(id, |item| item.resume_queued = true);
                        ardia_telemetry::counts::count("webkit_download_resumes_queued");
                        return;
                    }
                    ResumeStep::Ignore => return,
                }
                let Some((data, web, url, profile, private)) = with_item(id, |item| {
                    (
                        item.resume_data.take(),
                        item.web.as_ref().and_then(Weak::load),
                        item.url.clone(),
                        item.profile.clone(),
                        item.private,
                    )
                }) else {
                    return;
                };
                let source = resume_source(data.is_some(), &url);
                let host = web.or_else(|| resume_host(&profile, private));
                let (Some(source), Some(host)) = (source, host) else {
                    with_item(id, |item| item.phase = Phase::Failed);
                    drop_staging(id);
                    report(id);
                    return;
                };
                with_item(id, |item| item.phase = Phase::Resuming);
                let key = id.to_owned();
                let restarted = matches!(source, ResumeSource::Restart(_));
                let carried = crate::counted::carried();
                let block = RcBlock::new(move |download: *mut AnyObject| {
                    let _counting = carried.enter();
                    let Some(download) = (unsafe { download.as_ref() }) else {
                        return;
                    };
                    let resuming =
                        with_item(&key, |item| item.phase == Phase::Resuming).unwrap_or(false);
                    if !resuming {
                        unsafe {
                            let _: () = msg_send![download, cancel: std::ptr::null::<AnyObject>()];
                        }
                        return;
                    }
                    with_item(&key, |item| {
                        item.phase = Phase::Running;
                        if restarted {
                            item.received = 0;
                        }
                        item.sampled_at = Instant::now();
                        item.sampled_bytes = item.received;
                    });
                    attach(&key, download);
                    report(&key);
                });
                match (source, data) {
                    (ResumeSource::ResumeData, Some(data)) => unsafe {
                        let _: () = msg_send![&*host, resumeDownloadFromResumeData: &*data, completionHandler: &*block];
                    },
                    (ResumeSource::Restart(url), _) => {
                        let Some(target) = NSURL::URLWithString(&NSString::from_str(&url)) else {
                            with_item(id, |item| item.phase = Phase::Failed);
                            drop_staging(id);
                            report(id);
                            return;
                        };
                        let request = objc2_foundation::NSURLRequest::requestWithURL(&target);
                        unsafe {
                            let _: () = msg_send![&*host, startDownloadUsingRequest: &*request, completionHandler: &*block];
                        }
                    }
                    (ResumeSource::ResumeData, None) => {}
                }
            }
            _ => {}
        }
    }

    pub fn count() -> usize {
        ITEMS.with(|items| items.borrow().len())
    }
}

#[cfg(target_os = "macos")]
pub use mac::{
    FileIdentity, adopt, answer_waiting_destinations, command, count, identity, mark_downloaded,
    place_checked, release_private_hosts,
};

#[cfg(not(target_os = "macos"))]
pub fn command(_: &str, _: &str) {}

#[cfg(not(target_os = "macos"))]
pub fn count() -> usize {
    0
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "macos")]
    #[test]
    fn background_progress_changes_coalesce_into_one_tick_and_rearm_after_each_tick() {
        use std::sync::Arc;
        use std::sync::mpsc;
        let latch = Arc::new(super::mac::TickLatch::new());
        let (round, rounds) = mpsc::channel::<()>();
        let (dispatched, dispatches) = mpsc::channel::<usize>();
        let background = Arc::clone(&latch);
        let observer = std::thread::spawn(move || {
            for () in rounds {
                let queued = (0..5).filter(|_| background.arm()).count();
                if dispatched.send(queued).is_err() {
                    return;
                }
            }
        });
        for _ in 0..3 {
            round.send(()).unwrap();
            assert_eq!(dispatches.recv().unwrap(), 1);
            latch.release();
        }
        drop(round);
        observer.join().unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn native_classes_match_their_protocols() {
        use objc2::ClassType as _;
        crate::webkit::native_audit::assert_signatures(
            super::mac::DownloadDelegate::class(),
            &[
                (
                    "download:decideDestinationUsingResponse:suggestedFilename:completionHandler:",
                    "v@:@@@@?",
                ),
                ("downloadDidFinish:", "v@:@"),
                ("download:didFailWithError:resumeData:", "v@:@@@"),
                (
                    "observeValueForKeyPath:ofObject:change:context:",
                    "v@:@@@^v",
                ),
            ],
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_download_destination_is_never_answered_off_the_main_thread_and_is_cancelled_at_quit() {
        use std::cell::RefCell;
        use std::rc::Rc;
        type Answered = Rc<RefCell<Vec<(Option<PathBuf>, bool)>>>;
        let got: Answered = Rc::new(RefCell::new(Vec::new()));
        let waiting = |got: &Answered| {
            let seen = Rc::clone(got);
            super::mac::Destination {
                accept: Box::new(move |target, replacing| {
                    seen.borrow_mut().push((target, replacing))
                }),
                fallback: PathBuf::from("/tmp"),
                name: "f.zip".into(),
            }
        };
        let id = super::mac::park_destination(waiting(&got)).unwrap();
        super::mac::give_destination(id, Some(PathBuf::from("/tmp/x")), true);
        assert!(
            got.borrow().is_empty(),
            "a test thread isn't the main thread, so the answer waits for it"
        );
        super::mac::answer_waiting_destinations();
        assert_eq!(
            *got.borrow(),
            vec![(None, false)],
            "a waiting download is cancelled at quit"
        );
        super::mac::finish_destination(id, Some(PathBuf::from("/tmp/late")), true);
        assert_eq!(
            got.borrow().len(),
            1,
            "a save panel answering after quit does nothing"
        );
        assert_eq!(super::mac::park_destination(waiting(&got)), None);
        assert_eq!(
            got.borrow().last(),
            Some(&(None, false)),
            "a download asking after quit is cancelled at once"
        );
    }

    use super::*;

    #[test]
    fn download_reports_and_names() {
        let value = report_json(
            "wk-download-1",
            "https://a.com/f.zip",
            "f.zip",
            "/tmp/f.zip",
            Phase::Paused,
            5,
            10,
            1.0,
            "application/zip",
            "",
            false,
            None,
            0.0,
        );
        assert_eq!(value["state"], "downloading");
        assert_eq!(value["paused"], true);
        assert_eq!(value["offTheRecord"], false);
        let private = report_json(
            "wk-download-2",
            "https://a.com/g.zip",
            "g.zip",
            "/tmp/g.zip",
            Phase::Paused,
            5,
            10,
            1.0,
            "application/zip",
            "work@private-1",
            true,
            None,
            0.0,
        );
        assert_eq!(
            private["offTheRecord"], true,
            "a private WebKit download says so, so it never lists in a regular window"
        );
        assert!(handles("wk-download-x"));
        let names: Vec<PathBuf> = placed_candidates(std::path::Path::new("/d/a.txt"))
            .take(3)
            .collect();
        assert_eq!(
            names,
            vec![
                PathBuf::from("/d/a.txt"),
                PathBuf::from("/d/a (1).txt"),
                PathBuf::from("/d/a (2).txt")
            ]
        );
        assert_eq!(
            quarantine_url("https://u:p@a.com/x").as_deref(),
            Some("https://a.com/x")
        );
        assert_eq!(quarantine_url("data:text/plain,x"), None);
    }

    #[test]
    fn a_paused_download_without_resume_data_starts_again_from_its_url() {
        assert_eq!(
            resume_source(true, "https://a.com/f.zip"),
            Some(ResumeSource::ResumeData)
        );
        assert_eq!(
            resume_source(false, "https://a.com/f.zip"),
            Some(ResumeSource::Restart("https://a.com/f.zip".into()))
        );
        assert_eq!(resume_source(false, ""), None);
    }

    #[test]
    fn a_late_pause_answer_leaves_a_resumed_download_alone() {
        let resumed = pause_settled(Phase::Running, false, false);
        assert!(!resumed.detach, "the new download stays attached");
        assert!(!resumed.paused && !resumed.resume && !resumed.keeps_resume_data);
        let resuming = pause_settled(Phase::Resuming, false, false);
        assert!(!resuming.detach && !resuming.paused && !resuming.keeps_resume_data);
        let settled_by_failure = pause_settled(Phase::Paused, false, true);
        assert!(
            !settled_by_failure.resume,
            "the failure already ran the queued Resume"
        );
        let normal = pause_settled(Phase::Pausing, true, true);
        assert!(normal.detach && normal.paused && normal.resume && normal.keeps_resume_data);
    }

    #[test]
    fn resume_pressed_while_pausing_waits_for_the_pause() {
        assert_eq!(resume_step(Phase::Paused), ResumeStep::Now);
        assert_eq!(resume_step(Phase::Pausing), ResumeStep::AfterPause);
        assert_eq!(resume_step(Phase::Running), ResumeStep::Ignore);
        assert_eq!(resume_step(Phase::Resuming), ResumeStep::Ignore);
        assert_eq!(resume_step(Phase::Cancelled), ResumeStep::Ignore);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_file_put_in_the_target_after_the_check_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("a.txt");
        std::fs::write(&target, "old").unwrap();
        let chosen = super::mac::identity(&target);
        let staged = dir.path().join("staged");
        std::fs::write(&staged, "download").unwrap();
        let swap_target = target.clone();
        let placed = super::mac::place_checked(
            &staged,
            &target,
            chosen,
            move || {
                std::fs::remove_file(&swap_target).unwrap();
                std::fs::write(&swap_target, "saved meanwhile").unwrap();
            },
            || {},
        );
        assert_eq!(placed, Some(dir.path().join("a (1).txt")));
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "saved meanwhile");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("a (1).txt")).unwrap(),
            "download"
        );
        assert!(!staged.exists());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_file_saved_meanwhile_survives_when_the_replace_cannot_be_undone() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Downloads");
        std::fs::create_dir_all(&folder).unwrap();
        let target = folder.join("a.txt");
        std::fs::write(&target, "old").unwrap();
        let chosen = super::mac::identity(&target);
        let staging = folder.join(".ardia-download-s33");
        std::fs::create_dir_all(&staging).unwrap();
        let staged = staging.join("a.txt");
        std::fs::write(&staged, "download").unwrap();
        let swap_target = target.clone();
        let locked = folder.clone();
        let placed = super::mac::settle_staged(
            &staging,
            &staged,
            &target,
            chosen,
            move || {
                std::fs::remove_file(&swap_target).unwrap();
                std::fs::write(&swap_target, "saved meanwhile").unwrap();
            },
            move || {
                std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o500)).unwrap();
            },
        );
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
        let kept = [staged, folder.join("a (1).txt")]
            .iter()
            .any(|p| std::fs::read_to_string(p).ok().as_deref() == Some("saved meanwhile"));
        assert!(kept, "the file saved meanwhile is still on disk");
        assert_eq!(placed, Some(target.clone()));
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "download");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_confirmed_replace_overwrites_the_chosen_file() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("a.txt");
        std::fs::write(&target, "old").unwrap();
        let chosen = super::mac::identity(&target);
        assert!(chosen.is_some());
        let staged = dir.path().join("staged");
        std::fs::write(&staged, "new").unwrap();
        assert_eq!(
            super::mac::place(&staged, &target, chosen),
            Some(target.clone())
        );
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "new");
        assert!(!dir.path().join("a (1).txt").exists());

        let again = dir.path().join("again");
        std::fs::write(&again, "newer").unwrap();
        std::fs::remove_file(&target).unwrap();
        std::fs::write(&target, "someone else's").unwrap();
        let other = dir.path().join("other");
        std::fs::write(&other, "x").unwrap();
        let swapped = super::mac::identity(&other);
        assert_eq!(
            super::mac::place(&again, &target, swapped),
            Some(dir.path().join("a (1).txt"))
        );
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "someone else's");
        assert_eq!(
            super::mac::place(&other, &target, None),
            Some(dir.path().join("a (2).txt"))
        );
    }
}
