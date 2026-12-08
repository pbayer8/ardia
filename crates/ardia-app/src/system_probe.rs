use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginItem {
    Enabled,
    RequiresApproval,
    NotFound,
    NotRegistered,
}

impl LoginItem {
    pub fn from_status(status: isize) -> Self {
        match status {
            1 => LoginItem::Enabled,
            2 => LoginItem::RequiresApproval,
            3 => LoginItem::NotFound,
            _ => LoginItem::NotRegistered,
        }
    }

    pub fn shown_on(self) -> bool {
        matches!(self, LoginItem::Enabled | LoginItem::RequiresApproval)
    }
}

type Waiter = (bool, Box<dyn FnOnce() + Send>);

pub struct ProbeCache<T> {
    known: parking_lot::Mutex<Option<(T, Instant)>>,
    refreshing: AtomicBool,
    generation: AtomicU64,
    waiting: parking_lot::Mutex<Vec<Waiter>>,
    fresh_for: Duration,
}

impl<T: Copy + PartialEq + Send + 'static> ProbeCache<T> {
    pub const fn new(fresh_for: Duration) -> Self {
        Self {
            known: parking_lot::const_mutex(None),
            refreshing: AtomicBool::new(false),
            generation: AtomicU64::new(0),
            waiting: parking_lot::const_mutex(Vec::new()),
            fresh_for,
        }
    }

    pub fn get(&'static self, probe: fn() -> T, on_change: impl FnOnce() + Send + 'static) -> T {
        let known = *self.known.lock();
        match known {
            Some((value, at)) => {
                if at.elapsed() >= self.fresh_for {
                    self.refresh_in_background(probe, on_change, false);
                }
                value
            }
            None => {
                let value = probe();
                self.store(value);
                value
            }
        }
    }

    pub fn peek(
        &'static self,
        probe: fn() -> T,
        on_change: impl FnOnce() + Send + 'static,
    ) -> Option<T> {
        let known = *self.known.lock();
        match known {
            Some((value, at)) => {
                if at.elapsed() >= self.fresh_for {
                    self.refresh_in_background(probe, on_change, false);
                }
                Some(value)
            }
            None => {
                self.refresh_in_background(probe, on_change, true);
                None
            }
        }
    }

    pub fn prewarm(&'static self, probe: fn() -> T) {
        if self.known.lock().is_none() {
            self.refresh_in_background(probe, || {}, false);
        }
    }

    pub fn prewarm_with(
        &'static self,
        probe: fn() -> T,
        on_ready: impl FnOnce(T) + Send + 'static,
    ) {
        if let Some((value, _)) = *self.known.lock() {
            on_ready(value);
            return;
        }
        self.refresh_in_background(
            probe,
            move || {
                if let Some((value, _)) = *self.known.lock() {
                    on_ready(value);
                }
            },
            true,
        );
    }

    pub fn forget(&self) {
        let mut known = self.known.lock();
        self.generation.fetch_add(1, Ordering::AcqRel);
        *known = None;
    }

    pub fn reprobe(&self, probe: fn() -> T) -> T {
        self.forget();
        let value = probe();
        self.store(value);
        value
    }

    fn store(&self, value: T) -> bool {
        let mut known = self.known.lock();
        Self::replace(&mut known, value)
    }

    fn store_if_current(&self, value: T, generation: u64) -> bool {
        let mut known = self.known.lock();
        if self.generation.load(Ordering::Acquire) != generation {
            return false;
        }
        Self::replace(&mut known, value)
    }

    fn replace(known: &mut Option<(T, Instant)>, value: T) -> bool {
        let changed = known.is_none_or(|(old, _)| old != value);
        *known = Some((value, Instant::now()));
        changed
    }

    fn refresh_in_background(
        &'static self,
        probe: fn() -> T,
        on_change: impl FnOnce() + Send + 'static,
        seen_cold: bool,
    ) {
        {
            let cold = seen_cold || self.known.lock().is_none();
            let mut waiting = self.waiting.lock();
            waiting.push((cold, Box::new(on_change)));
            if self.refreshing.swap(true, Ordering::AcqRel) {
                return;
            }
        }
        let generation = self.generation.load(Ordering::Acquire);
        let carried = crate::counted::carried();
        let spawned = std::thread::Builder::new()
            .name("ardia-system-probe".into())
            .spawn(move || {
                let _counting = carried.enter();
                let changed = self.store_if_current(probe(), generation);
                let stale = self.generation.load(Ordering::Acquire) != generation;
                let waiters = {
                    let mut waiting = self.waiting.lock();
                    self.refreshing.store(false, Ordering::Release);
                    std::mem::take(&mut *waiting)
                };
                for (cold, waiter) in waiters {
                    if changed || stale || cold {
                        waiter();
                    }
                }
            });
        if spawned.is_err() {
            let mut waiting = self.waiting.lock();
            self.refreshing.store(false, Ordering::Release);
            waiting.clear();
        }
    }
}

const LOGIN_ITEM_FRESH_FOR: Duration = Duration::from_secs(2);

static LOGIN_ITEM: ProbeCache<LoginItem> = ProbeCache::new(LOGIN_ITEM_FRESH_FOR);

pub const SETTINGS_CAN_CHANGE_SYSTEM: bool = cfg!(target_os = "macos");

pub fn cached_login_item(on_change: impl FnOnce() + Send + 'static) -> Option<LoginItem> {
    if !SETTINGS_CAN_CHANGE_SYSTEM {
        return None;
    }
    LOGIN_ITEM.peek(login_item, on_change)
}

pub fn prewarm_login_item() {
    LOGIN_ITEM.prewarm(login_item);
}

const DEFAULT_BROWSER_FRESH_FOR: Duration = Duration::from_secs(2);

static DEFAULT_BROWSER: ProbeCache<bool> = ProbeCache::new(DEFAULT_BROWSER_FRESH_FOR);

pub fn cached_default_browser(on_change: impl FnOnce() + Send + 'static) -> Option<bool> {
    if !SETTINGS_CAN_CHANGE_SYSTEM {
        return None;
    }
    DEFAULT_BROWSER.peek(is_default_browser, on_change)
}

pub fn prewarm_default_browser() {
    DEFAULT_BROWSER.prewarm(is_default_browser);
}

pub fn prewarm_default_browser_then(on_ready: impl FnOnce(bool) + Send + 'static) {
    DEFAULT_BROWSER.prewarm_with(is_default_browser, on_ready);
}

pub fn reprobe_default_browser() -> bool {
    DEFAULT_BROWSER.reprobe(is_default_browser)
}

pub fn forget_login_item() {
    LOGIN_ITEM.forget();
}

#[cfg(target_os = "macos")]
mod mac {
    use super::LoginItem;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2::{class, msg_send};
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::{NSString, NSURL};

    #[link(name = "ServiceManagement", kind = "framework")]
    unsafe extern "C" {}

    fn main_app_service() -> Option<Retained<AnyObject>> {
        let class: &AnyClass = AnyClass::get(c"SMAppService")?;
        unsafe { msg_send![class, mainAppService] }
    }

    fn bundle_url() -> Option<Retained<NSURL>> {
        let bundle: Option<Retained<AnyObject>> =
            unsafe { msg_send![class!(NSBundle), mainBundle] };
        let bundle = bundle?;
        unsafe { msg_send![&*bundle, bundleURL] }
    }

    fn standardized_path(url: &NSURL) -> Option<String> {
        let standard: Option<Retained<NSURL>> = unsafe { msg_send![url, standardizedURL] };
        let path: Option<Retained<NSString>> = unsafe { msg_send![&*standard?, path] };
        path.map(|path| path.to_string())
    }

    pub fn is_default_browser() -> bool {
        let Some(app) = bundle_url() else {
            return false;
        };
        let Some(probe) = NSURL::URLWithString(&NSString::from_str("https://example.com")) else {
            return false;
        };
        let workspace = NSWorkspace::sharedWorkspace();
        let handler: Option<Retained<NSURL>> =
            unsafe { msg_send![&*workspace, URLForApplicationToOpenURL: &*probe] };
        match (handler, standardized_path(&app)) {
            (Some(handler), Some(app)) => standardized_path(&handler).as_deref() == Some(&app),
            _ => false,
        }
    }

    pub fn make_default_browser(done: impl FnOnce() + Send + 'static) {
        let Some(app) = bundle_url() else {
            return done();
        };
        let done = std::sync::Arc::new(parking_lot::Mutex::new(Some(
            Box::new(done) as Box<dyn FnOnce() + Send>
        )));
        let finish = move || {
            if let Some(done) = done.lock().take() {
                done();
            }
        };
        let secure_app = app.clone();
        let carried = crate::counted::carried();
        let then_https: block2::RcBlock<dyn Fn(*mut AnyObject)> = block2::RcBlock::new(
            move |error: *mut AnyObject| {
                let _counting = carried.enter();
                if !error.is_null() {
                    return finish();
                }
                let finish = finish.clone();
                let carried = crate::counted::carried();
                let finished: block2::RcBlock<dyn Fn(*mut AnyObject)> =
                    block2::RcBlock::new(move |_: *mut AnyObject| {
                        let _counting = carried.enter();
                        finish()
                    });
                let workspace = NSWorkspace::sharedWorkspace();
                let scheme = NSString::from_str("https");
                let _: () = unsafe {
                    msg_send![&*workspace, setDefaultApplicationAtURL: &*secure_app, toOpenURLsWithScheme: &*scheme, completionHandler: &*finished]
                };
            },
        );
        let workspace = NSWorkspace::sharedWorkspace();
        let scheme = NSString::from_str("http");
        let _: () = unsafe {
            msg_send![&*workspace, setDefaultApplicationAtURL: &*app, toOpenURLsWithScheme: &*scheme, completionHandler: &*then_https]
        };
    }

    pub fn app_version() -> Option<String> {
        let bundle: Option<Retained<AnyObject>> =
            unsafe { msg_send![class!(NSBundle), mainBundle] };
        let bundle = bundle?;
        let key = NSString::from_str("CFBundleShortVersionString");
        let value: Option<Retained<AnyObject>> =
            unsafe { msg_send![&*bundle, objectForInfoDictionaryKey: &*key] };
        let value = value?;
        let is_string: bool = unsafe { msg_send![&*value, isKindOfClass: class!(NSString)] };
        if !is_string {
            return None;
        }
        let text: Retained<NSString> = unsafe { Retained::cast_unchecked(value) };
        Some(text.to_string()).filter(|text| !text.is_empty())
    }

    pub fn login_item() -> LoginItem {
        let Some(service) = main_app_service() else {
            return LoginItem::NotRegistered;
        };
        let status: isize = unsafe { msg_send![&*service, status] };
        LoginItem::from_status(status)
    }

    pub fn set_open_at_login(on: bool) -> bool {
        let Some(service) = main_app_service() else {
            return false;
        };
        let mut error: *mut AnyObject = std::ptr::null_mut();
        let done: bool = if on {
            unsafe { msg_send![&*service, registerAndReturnError: &mut error] }
        } else {
            unsafe { msg_send![&*service, unregisterAndReturnError: &mut error] }
        };
        done
    }
}

#[cfg(target_os = "macos")]
pub use mac::{
    app_version, is_default_browser, login_item, make_default_browser, set_open_at_login,
};

#[cfg(not(target_os = "macos"))]
pub fn app_version() -> Option<String> {
    None
}

#[cfg(not(target_os = "macos"))]
pub fn is_default_browser() -> bool {
    false
}

#[cfg(not(target_os = "macos"))]
pub fn make_default_browser(done: impl FnOnce() + Send + 'static) {
    done();
}

#[cfg(not(target_os = "macos"))]
pub fn login_item() -> LoginItem {
    LoginItem::NotRegistered
}

#[cfg(not(target_os = "macos"))]
pub fn set_open_at_login(_on: bool) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn settings_is_offered_no_default_browser_or_login_item_it_cannot_change() {
        DEFAULT_BROWSER.reprobe(is_default_browser);
        LOGIN_ITEM.reprobe(login_item);
        assert!(DEFAULT_BROWSER.known.lock().is_some());
        assert!(LOGIN_ITEM.known.lock().is_some());
        assert_eq!(cached_default_browser(|| {}), None);
        assert_eq!(cached_login_item(|| {}), None);
    }

    #[test]
    fn login_status_maps_like_the_old_module() {
        assert_eq!(LoginItem::from_status(1), LoginItem::Enabled);
        assert_eq!(LoginItem::from_status(2), LoginItem::RequiresApproval);
        assert_eq!(LoginItem::from_status(3), LoginItem::NotFound);
        assert_eq!(LoginItem::from_status(0), LoginItem::NotRegistered);
        assert!(LoginItem::RequiresApproval.shown_on());
        assert!(!LoginItem::NotFound.shown_on());
    }

    fn wait_until(done: impl Fn() -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if done() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        done()
    }

    static FIRST_PROBES: AtomicUsize = AtomicUsize::new(0);
    static FIRST_CACHE: ProbeCache<u8> = ProbeCache::new(Duration::from_secs(60));

    fn first_probe() -> u8 {
        FIRST_PROBES.fetch_add(1, Ordering::SeqCst);
        7
    }

    #[test]
    fn a_fresh_value_is_served_without_probing_again() {
        assert_eq!(FIRST_CACHE.get(first_probe, || {}), 7);
        assert_eq!(FIRST_CACHE.get(first_probe, || {}), 7);
        assert_eq!(FIRST_CACHE.get(first_probe, || {}), 7);
        assert_eq!(FIRST_PROBES.load(Ordering::SeqCst), 1);
    }

    static STALE_VALUE: AtomicUsize = AtomicUsize::new(1);
    static STALE_CACHE: ProbeCache<usize> = ProbeCache::new(Duration::ZERO);

    fn stale_probe() -> usize {
        STALE_VALUE.load(Ordering::SeqCst)
    }

    #[test]
    fn a_stale_value_answers_at_once_and_refreshes_off_the_caller() {
        assert_eq!(STALE_CACHE.get(stale_probe, || {}), 1);
        STALE_VALUE.store(2, Ordering::SeqCst);
        let changed = std::sync::Arc::new(AtomicBool::new(false));
        let noted = std::sync::Arc::clone(&changed);
        assert_eq!(
            STALE_CACHE.get(stale_probe, move || noted.store(true, Ordering::SeqCst)),
            1
        );
        assert!(wait_until(|| changed.load(Ordering::SeqCst)));
        assert!(wait_until(|| !STALE_CACHE
            .refreshing
            .load(Ordering::SeqCst)));
        STALE_VALUE.store(2, Ordering::SeqCst);
        assert_eq!(STALE_CACHE.get(stale_probe, || {}), 2);
    }

    static WARM_PROBES: AtomicUsize = AtomicUsize::new(0);
    static WARM_CACHE: ProbeCache<u8> = ProbeCache::new(Duration::from_secs(60));

    fn warm_probe() -> u8 {
        WARM_PROBES.fetch_add(1, Ordering::SeqCst);
        3
    }

    static RACE_VALUE: AtomicUsize = AtomicUsize::new(1);
    static RACE_GATE: parking_lot::Mutex<()> = parking_lot::const_mutex(());
    static RACE_CACHE: ProbeCache<usize> = ProbeCache::new(Duration::ZERO);

    static RACE_PROBING: AtomicBool = AtomicBool::new(false);

    fn slow_probe() -> usize {
        let seen = RACE_VALUE.load(Ordering::SeqCst);
        RACE_PROBING.store(true, Ordering::SeqCst);
        drop(RACE_GATE.lock());
        seen
    }

    #[test]
    fn a_refresh_that_started_before_forget_never_overwrites_the_newer_value() {
        assert_eq!(RACE_CACHE.get(slow_probe, || {}), 1);
        RACE_PROBING.store(false, Ordering::SeqCst);
        let gate = RACE_GATE.lock();
        assert_eq!(RACE_CACHE.get(slow_probe, || {}), 1);
        assert!(wait_until(|| RACE_PROBING.load(Ordering::SeqCst)));
        RACE_CACHE.forget();
        RACE_VALUE.store(2, Ordering::SeqCst);
        RACE_CACHE.store(2);
        drop(gate);
        assert!(wait_until(|| !RACE_CACHE.refreshing.load(Ordering::SeqCst)));
        assert_eq!(RACE_CACHE.known.lock().map(|(value, _)| value), Some(2));
    }

    static COLD_PROBES: AtomicUsize = AtomicUsize::new(0);
    static COLD_CACHE: ProbeCache<u8> = ProbeCache::new(Duration::from_secs(60));

    fn cold_probe() -> u8 {
        COLD_PROBES.fetch_add(1, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(50));
        5
    }

    #[test]
    fn a_cold_peek_answers_pending_and_signals_when_the_probe_lands() {
        let landed = std::sync::Arc::new(AtomicBool::new(false));
        let noted = std::sync::Arc::clone(&landed);
        assert_eq!(
            COLD_CACHE.peek(cold_probe, move || noted.store(true, Ordering::SeqCst)),
            None
        );
        assert!(wait_until(|| landed.load(Ordering::SeqCst)));
        assert_eq!(COLD_CACHE.peek(cold_probe, || {}), Some(5));
        assert_eq!(COLD_PROBES.load(Ordering::SeqCst), 1);
    }

    static PREWARM_GATE: parking_lot::Mutex<()> = parking_lot::const_mutex(());
    static PREWARM_PROBING: AtomicBool = AtomicBool::new(false);
    static PREWARM_CACHE: ProbeCache<u8> = ProbeCache::new(Duration::from_secs(60));

    fn gated_probe() -> u8 {
        PREWARM_PROBING.store(true, Ordering::SeqCst);
        drop(PREWARM_GATE.lock());
        9
    }

    #[test]
    fn a_cold_peek_during_the_prewarm_still_hears_when_the_probe_lands() {
        let gate = PREWARM_GATE.lock();
        PREWARM_CACHE.prewarm(gated_probe);
        assert!(wait_until(|| PREWARM_PROBING.load(Ordering::SeqCst)));
        let landed = std::sync::Arc::new(AtomicBool::new(false));
        let noted = std::sync::Arc::clone(&landed);
        assert_eq!(
            PREWARM_CACHE.peek(gated_probe, move || noted.store(true, Ordering::SeqCst)),
            None
        );
        drop(gate);
        assert!(wait_until(|| landed.load(Ordering::SeqCst)));
        assert_eq!(PREWARM_CACHE.peek(gated_probe, || {}), Some(9));
    }

    static LANDED_CACHE: ProbeCache<u8> = ProbeCache::new(Duration::from_secs(60));

    fn landed_probe() -> u8 {
        4
    }

    #[test]
    fn a_cold_peek_whose_prewarm_lands_before_it_registers_still_hears() {
        LANDED_CACHE.store(landed_probe());
        let landed = std::sync::Arc::new(AtomicBool::new(false));
        let noted = std::sync::Arc::clone(&landed);
        LANDED_CACHE.refresh_in_background(
            landed_probe,
            move || noted.store(true, Ordering::SeqCst),
            true,
        );
        assert!(
            wait_until(|| landed.load(Ordering::SeqCst)),
            "the peek that answered pending is told the value is there"
        );
    }

    static REPROBE_VALUE: AtomicUsize = AtomicUsize::new(1);
    static REPROBE_CACHE: ProbeCache<usize> = ProbeCache::new(Duration::from_secs(60));

    fn reprobe_probe() -> usize {
        REPROBE_VALUE.load(Ordering::SeqCst)
    }

    #[test]
    fn a_reprobe_after_a_change_replaces_a_fresh_answer_at_once() {
        assert_eq!(REPROBE_CACHE.get(reprobe_probe, || {}), 1);
        REPROBE_VALUE.store(2, Ordering::SeqCst);
        assert_eq!(REPROBE_CACHE.get(reprobe_probe, || {}), 1);
        assert_eq!(REPROBE_CACHE.reprobe(reprobe_probe), 2);
        assert_eq!(REPROBE_CACHE.get(reprobe_probe, || {}), 2);
    }

    #[test]
    fn a_prewarmed_value_needs_no_probe_on_first_use_and_forget_probes_again() {
        WARM_CACHE.prewarm(warm_probe);
        assert!(wait_until(|| WARM_CACHE.known.lock().is_some()));
        assert_eq!(WARM_CACHE.get(warm_probe, || {}), 3);
        assert_eq!(WARM_PROBES.load(Ordering::SeqCst), 1);
        WARM_CACHE.forget();
        assert_eq!(WARM_CACHE.get(warm_probe, || {}), 3);
        assert_eq!(WARM_PROBES.load(Ordering::SeqCst), 2);
    }
}
