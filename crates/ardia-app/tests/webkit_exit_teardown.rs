#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    std::process::exit(macos::run());
}

#[cfg(target_os = "macos")]
mod macos {
    use std::cell::RefCell;
    use std::ffi::c_void;
    use std::io::{Read as _, Write as _};
    use std::net::{TcpListener, TcpStream};
    use std::path::{Path, PathBuf};
    use std::process::{Command, ExitStatus, Stdio};
    use std::rc::Rc;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicPtr, Ordering};
    use std::time::{Duration, Instant};

    use ardia_app::webkit::WebKitEvent;
    use ardia_app::webkit::downloads;
    use ardia_app::webkit::page::{self, PageSpec};
    use ardia_engine::NativeViewHandle;
    use ardia_state::TabId;
    use block2::RcBlock;
    use objc2::rc::{Retained, Weak};
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use objc2_foundation::{NSString, NSURL, NSURLRequest};
    use objc2_web_kit::WKWebView;

    const CHILD_SCRATCH: &str = "ARDIA_WEBKIT_EXIT_TEARDOWN_SCRATCH";
    const CHILD_SCENARIO: &str = "ARDIA_WEBKIT_EXIT_TEARDOWN_SCENARIO";
    const PROFILE: &str = "exit-teardown";
    const PAGE_KEY_PATH: &str = "estimatedProgress";
    const DOWNLOAD_KEY_PATH: &str = "completedUnitCount";
    const DECLARED_DOWNLOAD_BYTES: usize = 1 << 30;
    const FIRST_DOWNLOAD_CHUNK: usize = 64 * 1024;
    const STILL_OBSERVED_AFTER_EXIT: i32 = 41;
    const NOTHING_WAS_OBSERVED: i32 = 42;
    const NO_PAGE_VIEW: i32 = 43;
    const DOWNLOAD_NEVER_STREAMED: i32 = 44;
    const CHILD_DEADLINE: Duration = Duration::from_secs(120);

    struct Survivor {
        object: Weak<AnyObject>,
        key_path: &'static str,
    }

    impl Survivor {
        fn still_observed(&self) -> bool {
            self.object
                .load()
                .is_some_and(|object| observed(&object, self.key_path))
        }
    }

    static SURVIVORS: AtomicPtr<Vec<Survivor>> = AtomicPtr::new(std::ptr::null_mut());

    #[derive(Clone, Copy)]
    enum Scenario {
        Pages,
        InFlightDownload,
    }

    impl Scenario {
        const ALL: [Scenario; 2] = [Scenario::Pages, Scenario::InFlightDownload];

        fn name(self) -> &'static str {
            match self {
                Scenario::Pages => "pages",
                Scenario::InFlightDownload => "in-flight-download",
            }
        }

        fn parse(name: &str) -> Option<Self> {
            Self::ALL
                .into_iter()
                .find(|scenario| scenario.name() == name)
        }

        fn passed(self) -> &'static str {
            match self {
                Scenario::Pages => {
                    "exit with open and retiring WebKit pages tears them down without live KVO observers"
                }
                Scenario::InFlightDownload => {
                    "exit with a WebKit download in flight drops its NSProgress KVO observer"
                }
            }
        }

        fn crashed(self) -> &'static str {
            match self {
                Scenario::Pages => {
                    "exit with WebKit pages still open crashed (NSKVODeallocate during TLS teardown)"
                }
                Scenario::InFlightDownload => {
                    "exit with a WebKit download in flight crashed (NSKVODeallocate during TLS teardown)"
                }
            }
        }
    }

    unsafe extern "C" {
        fn atexit(callback: extern "C" fn()) -> i32;
        fn _exit(status: i32) -> !;
    }

    fn observed(object: &AnyObject, key_path: &str) -> bool {
        let info: *mut c_void = unsafe { msg_send![object, observationInfo] };
        let Some(info) = (unsafe { info.cast::<AnyObject>().as_ref() }) else {
            return false;
        };
        let described: Option<Retained<NSString>> = unsafe { msg_send![info, description] };
        described.is_some_and(|text| text.to_string().contains(key_path))
    }

    extern "C" fn check_after_thread_locals_are_gone() {
        let survivors = SURVIVORS.swap(std::ptr::null_mut(), Ordering::AcqRel);
        let still_observed = if survivors.is_null() {
            0
        } else {
            let survivors = unsafe { Box::from_raw(survivors) };
            survivors
                .iter()
                .filter(|survivor| survivor.still_observed())
                .count()
        };
        let status = if still_observed == 0 {
            0
        } else {
            STILL_OBSERVED_AFTER_EXIT
        };
        unsafe { _exit(status) }
    }

    fn pump(slice: Duration) {
        unsafe {
            let run_loop: *mut AnyObject = msg_send![class!(NSRunLoop), currentRunLoop];
            let until: *mut AnyObject =
                msg_send![class!(NSDate), dateWithTimeIntervalSinceNow: slice.as_secs_f64()];
            let _: () = msg_send![run_loop, runUntilDate: until];
        }
    }

    fn spec(tab: &TabId) -> PageSpec {
        PageSpec {
            tab: tab.clone(),
            profile: PROFILE.into(),
            private: true,
            url: "about:blank".into(),
            zoom: 1.0,
            muted: true,
            inspectable: false,
            hidden_until_painted: false,
            backdrop: None,
            generation: page::next_generation(),
            sink: Arc::new(|_: TabId, _: WebKitEvent| {}),
        }
    }

    fn weak_web(handle: NativeViewHandle) -> Option<Weak<AnyObject>> {
        let web = unsafe { Retained::retain(handle.0.cast::<AnyObject>()) }?;
        Some(Weak::from_retained(&web))
    }

    fn page_survivors() -> Result<Vec<Survivor>, i32> {
        let open_tab = TabId::new("exit-teardown-open");
        let retiring_tab = TabId::new("exit-teardown-retiring");
        let open = page::open(spec(&open_tab)).and_then(weak_web);
        let retiring = page::open(spec(&retiring_tab))
            .and_then(|_| page::hold_retiring(&retiring_tab))
            .and_then(weak_web);
        let (Some(open), Some(retiring)) = (open, retiring) else {
            return Err(NO_PAGE_VIEW);
        };
        pump(Duration::from_millis(300));
        Ok([open, retiring]
            .into_iter()
            .map(|object| Survivor {
                object,
                key_path: PAGE_KEY_PATH,
            })
            .collect())
    }

    fn trickle(mut stream: TcpStream) {
        let mut request = [0u8; 4096];
        let _ = stream.read(&mut request);
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {DECLARED_DOWNLOAD_BYTES}\r\nContent-Disposition: attachment; filename=\"in-flight.bin\"\r\nConnection: close\r\n\r\n"
        );
        if stream.write_all(head.as_bytes()).is_err()
            || stream.write_all(&vec![0u8; FIRST_DOWNLOAD_CHUNK]).is_err()
        {
            return;
        }
        while stream.write_all(&[0u8]).is_ok() {
            std::thread::sleep(Duration::from_millis(250));
        }
    }

    fn serve_unfinished_download() -> Option<String> {
        let listener = TcpListener::bind("127.0.0.1:0").ok()?;
        let port = listener.local_addr().ok()?.port();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                std::thread::spawn(move || trickle(stream));
            }
        });
        Some(format!("http://127.0.0.1:{port}/in-flight.bin"))
    }

    fn completed_units(progress: &AnyObject) -> i64 {
        unsafe { msg_send![progress, completedUnitCount] }
    }

    fn download_survivors(scratch: &Path) -> Result<Vec<Survivor>, i32> {
        let folder = scratch.join("Downloads");
        let _ = std::fs::create_dir_all(&folder);
        downloads::install(
            Arc::new(|_: String, _: serde_json::Value| {}),
            Arc::new(move |_: String, answer: downloads::Answer| {
                answer(Some(folder.clone()), false)
            }),
        );
        let tab = TabId::new("exit-teardown-download");
        let web = page::open(spec(&tab))
            .and_then(|handle| unsafe { Retained::retain(handle.0.cast::<WKWebView>()) })
            .ok_or(NO_PAGE_VIEW)?;
        pump(Duration::from_millis(300));
        let url = serve_unfinished_download().ok_or(DOWNLOAD_NEVER_STREAMED)?;
        let target =
            NSURL::URLWithString(&NSString::from_str(&url)).ok_or(DOWNLOAD_NEVER_STREAMED)?;
        let request = NSURLRequest::requestWithURL(&target);
        let started: Rc<RefCell<Option<Weak<AnyObject>>>> = Rc::new(RefCell::new(None));
        let slot = started.clone();
        let host = web.clone();
        let block = RcBlock::new(move |download: *mut AnyObject| {
            let Some(download) = (unsafe { download.as_ref() }) else {
                return;
            };
            downloads::adopt(download, PROFILE, true, &host);
            let progress: Option<Retained<AnyObject>> = unsafe { msg_send![download, progress] };
            *slot.borrow_mut() = progress.map(|progress| Weak::from_retained(&progress));
        });
        unsafe {
            let _: () =
                msg_send![&*web, startDownloadUsingRequest: &*request, completionHandler: &*block];
        }
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let streaming = started
                .borrow()
                .as_ref()
                .and_then(Weak::load)
                .is_some_and(|progress| completed_units(&progress) > 0);
            if streaming && downloads::count() == 1 {
                break;
            }
            if Instant::now() >= deadline {
                return Err(DOWNLOAD_NEVER_STREAMED);
            }
            pump(Duration::from_millis(100));
        }
        let object = started.borrow_mut().take().ok_or(DOWNLOAD_NEVER_STREAMED)?;
        Ok(vec![Survivor {
            object,
            key_path: DOWNLOAD_KEY_PATH,
        }])
    }

    fn child(scenario: Scenario, scratch: PathBuf) -> i32 {
        unsafe {
            let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
            let _: bool = msg_send![app, setActivationPolicy: 2isize];
        }
        page::set_history_dir(Some(scratch.join("Chromium")));
        let survivors = match scenario {
            Scenario::Pages => page_survivors(),
            Scenario::InFlightDownload => download_survivors(&scratch),
        };
        let survivors = match survivors {
            Ok(survivors) => survivors,
            Err(status) => return status,
        };
        if !survivors.iter().all(Survivor::still_observed) {
            return NOTHING_WAS_OBSERVED;
        }
        SURVIVORS.store(Box::into_raw(Box::new(survivors)), Ordering::Release);
        unsafe { atexit(check_after_thread_locals_are_gone) };
        0
    }

    fn run_child(
        scenario: Scenario,
        scratch: &Path,
    ) -> std::io::Result<(Option<ExitStatus>, String)> {
        let mut child = Command::new(std::env::current_exe()?)
            .env(CHILD_SCRATCH, scratch)
            .env(CHILD_SCENARIO, scenario.name())
            .env("ARDIA_BACKGROUND", "1")
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()?;
        let pipe = child.stderr.take();
        let reader = std::thread::spawn(move || {
            let mut text = String::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_string(&mut text);
            }
            text
        });
        let deadline = Instant::now() + CHILD_DEADLINE;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(50))
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
            }
        };
        Ok((status, reader.join().unwrap_or_default()))
    }

    fn verify(scenario: Scenario) -> bool {
        let scratch = std::env::temp_dir().join(format!(
            "ardia-webkit-exit-teardown-{}-{}",
            scenario.name(),
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&scratch);
        let _ = std::fs::create_dir_all(&scratch);
        let output = run_child(scenario, &scratch);
        let _ = std::fs::remove_dir_all(&scratch);
        let (status, stderr) = match output {
            Ok(output) => output,
            Err(error) => {
                eprintln!(
                    "FAIL {}: could not start the exiting child: {error}",
                    scenario.name()
                );
                return false;
            }
        };
        let kvo_threw = stderr.contains("key value observers were still registered");
        let Some(status) = status else {
            eprintln!(
                "FAIL {}: the exiting child did not finish within {CHILD_DEADLINE:?}, so it was killed",
                scenario.name()
            );
            eprintln!("{stderr}");
            return false;
        };
        let verdict = match status.code() {
            Some(0) if !kvo_threw => None,
            Some(STILL_OBSERVED_AFTER_EXIT) => Some(
                "an observed object still had KVO observers after thread-local teardown at exit",
            ),
            Some(NOTHING_WAS_OBSERVED) => {
                Some("the objects were never observed, so exit teardown proved nothing")
            }
            Some(NO_PAGE_VIEW) => Some("page::open or page::hold_retiring gave no page view"),
            Some(DOWNLOAD_NEVER_STREAMED) => {
                Some("the WebKit download never started streaming from the local server")
            }
            _ => Some(scenario.crashed()),
        };
        match verdict {
            None => {
                eprintln!("ok   {}", scenario.passed());
                true
            }
            Some(reason) => {
                eprintln!("FAIL {}: {reason} (status {status:?})", scenario.name());
                eprintln!("{stderr}");
                false
            }
        }
    }

    pub fn run() -> i32 {
        if let Some(scratch) = std::env::var_os(CHILD_SCRATCH) {
            let scenario = std::env::var(CHILD_SCENARIO)
                .ok()
                .and_then(|name| Scenario::parse(&name))
                .unwrap_or(Scenario::Pages);
            return child(scenario, PathBuf::from(scratch));
        }
        let failures = Scenario::ALL
            .into_iter()
            .filter(|scenario| !verify(*scenario))
            .count();
        i32::from(failures > 0)
    }
}
