use crate::control_approvals::StoredApproval;

pub const TEST_ENV: &str = "ARDIA_TEST";
pub const DOORBELL_TEST_KEY: &str = "controlDoorbell";
pub const DOORBELL_SHOWN_IN_BACKGROUND: &str = "shown";
pub const HALF_HOUR_SECONDS: f64 = 30.0 * 60.0;
const NAME_LIMIT: usize = 64;
const DEVELOPER_LIMIT: usize = 80;
pub const PATH_LIMIT: usize = 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Signer {
    Team(String),
    Apple,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControlPeer {
    pub pid: i32,
    pub path: Option<String>,
    pub identifier: Option<String>,
    pub signer: Signer,
    pub developer: Option<String>,
    pub cdhash: Option<String>,
    pub hardened: bool,
    pub bundle_name: Option<String>,
}

impl ControlPeer {
    pub fn unknown(pid: i32) -> Self {
        Self {
            pid,
            path: None,
            identifier: None,
            signer: Signer::Other,
            developer: None,
            cdhash: None,
            hardened: false,
            bundle_name: None,
        }
    }

    pub fn approval_key(&self) -> Option<String> {
        let identifier = self.identifier.as_deref().filter(|id| !id.is_empty());
        match &self.signer {
            Signer::Team(team) => identifier.map(|id| format!("team:{team}:{id}")),
            Signer::Apple => identifier.map(|id| format!("apple:{id}")),
            Signer::Other => match (&self.path, &self.cdhash) {
                (Some(path), Some(cdhash)) => Some(format!("code:{cdhash}:{path}")),
                _ => None,
            },
        }
    }

    pub fn name(&self) -> String {
        if let Some(bundle) = self.bundle_name.as_deref().filter(|b| !b.is_empty()) {
            return plain(bundle, NAME_LIMIT);
        }
        if let Some(path) = &self.path {
            let last = path
                .rsplit('/')
                .find(|part| !part.is_empty())
                .unwrap_or(path);
            return plain(last, NAME_LIMIT);
        }
        if let Some(identifier) = &self.identifier {
            return plain(identifier, NAME_LIMIT);
        }
        "An unknown program".to_owned()
    }

    pub fn signed_by(&self) -> String {
        match &self.signer {
            Signer::Team(team) => match self.developer.as_deref().filter(|d| !d.is_empty()) {
                Some(developer) => {
                    format!("Signed by {} ({team})", plain(developer, DEVELOPER_LIMIT))
                }
                None => format!("Signed by developer team {team}"),
            },
            Signer::Apple => "Part of macOS, signed by Apple".to_owned(),
            Signer::Other => "Not signed by an identified developer".to_owned(),
        }
    }

    pub fn same_code_as(&self, other: &ControlPeer) -> bool {
        self.cdhash.is_some() && self.cdhash == other.cdhash && self.path == other.path
    }

    pub fn approval(&self, key: &str, added: f64, until: Option<f64>) -> StoredApproval {
        StoredApproval {
            key: key.to_owned(),
            name: self.name(),
            signed_by: self.signed_by(),
            path: self.path.as_deref().map(|path| plain(path, PATH_LIMIT)),
            added,
            until,
        }
    }
}

fn is_format(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{0600}'..='\u{0605}'
            | '\u{061C}'
            | '\u{06DD}'
            | '\u{070F}'
            | '\u{0890}'..='\u{0891}'
            | '\u{08E2}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206F}'
            | '\u{FEFF}'
            | '\u{FFF9}'..='\u{FFFB}'
            | '\u{110BD}'
            | '\u{110CD}'
            | '\u{13430}'..='\u{1343F}'
            | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0001}'
            | '\u{E0020}'..='\u{E007F}'
    )
}

fn is_noncharacter(c: char) -> bool {
    let code = u32::from(c);
    (0xFDD0..=0xFDEF).contains(&code) || code & 0xFFFE == 0xFFFE
}

pub fn plain(text: &str, limit: usize) -> String {
    let kept: Vec<char> = text
        .chars()
        .filter(|c| !c.is_control() && !is_format(*c) && !is_noncharacter(*c))
        .collect();
    if kept.len() > limit {
        let mut cut: String = kept[..limit.saturating_sub(1)].iter().collect();
        cut.push('…');
        cut
    } else {
        kept.into_iter().collect()
    }
}

pub fn developer_name(summary: &str) -> String {
    let mut name = summary;
    if let Some((_, after)) = name.split_once(": ") {
        name = after;
    }
    if name.ends_with(')')
        && let Some(open) = name.rfind(" (")
    {
        name = &name[..open];
    }
    name.to_owned()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Ardia,
    SameUser,
    Approved(String),
    Ask(Option<String>),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Policy {
    pub own_team: Option<String>,
    pub own_code: Option<ControlPeer>,
    pub own_executable: Option<String>,
    pub same_user_is_enough: bool,
    pub shown_in_background: bool,
}

impl Policy {
    pub fn for_launch(scratch: bool, test: Option<&str>) -> Self {
        let me = resolve_self();
        let test_instance = scratch && !signed_for_distribution();
        let doorbell_test = test
            .filter(|_| test_instance)
            .and_then(|text| test_value(text, DOORBELL_TEST_KEY));
        Self {
            own_team: match &me.signer {
                Signer::Team(team) => Some(team.clone()),
                _ => None,
            },
            own_code: Some(me),
            own_executable: own_executable(),
            same_user_is_enough: test_instance && !doorbell_test.as_deref().is_some_and(truthy),
            shown_in_background: doorbell_test.as_deref() == Some(DOORBELL_SHOWN_IN_BACKGROUND),
        }
    }

    pub fn verdict(
        &self,
        peer: &ControlPeer,
        approvals: &[StoredApproval],
        now_seconds: f64,
    ) -> Verdict {
        if self.same_user_is_enough {
            return Verdict::SameUser;
        }
        if let (Some(own), Signer::Team(team)) = (&self.own_team, &peer.signer)
            && team == own
            && peer.hardened
        {
            return Verdict::Ardia;
        }
        if self
            .own_code
            .as_ref()
            .is_some_and(|me| me.same_code_as(peer))
        {
            return Verdict::Ardia;
        }
        let key = peer.approval_key();
        if let Some(key) = &key
            && approvals
                .iter()
                .any(|a| &a.key == key && a.live(now_seconds))
        {
            return Verdict::Approved(key.clone());
        }
        Verdict::Ask(key)
    }
}

pub fn truthy(value: &str) -> bool {
    !matches!(value, "0" | "off" | "false")
}

pub fn test_value(text: &str, wanted: &str) -> Option<String> {
    text.split(',').find_map(|piece| {
        let (key, value) = match piece.split_once('=') {
            Some((key, value)) => (key.trim(), value.trim()),
            None => (piece.trim(), "1"),
        };
        (key == wanted).then(|| value.to_owned())
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PeerToken(pub [u32; 8]);

impl PeerToken {
    pub fn pid(&self) -> i32 {
        self.0[5] as i32
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn belongs_to_current_user(&self) -> bool {
        self.0[1] == unsafe { libc::geteuid() }
    }

    pub fn process(&self) -> String {
        format!("{}:{}", self.0[5], self.0[7])
    }
}

#[cfg(target_os = "macos")]
pub use mac::{alive, peer_token, resolve, resolve_self, signed_for_distribution};

#[cfg(target_os = "linux")]
pub use linux::{alive, peer_token, resolve, resolve_self};

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn alive(_: &PeerToken) -> bool {
    false
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn resolve(token: &PeerToken) -> ControlPeer {
    ControlPeer::unknown(token.pid())
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn resolve_self() -> ControlPeer {
    ControlPeer::unknown(std::process::id() as i32)
}

pub const BROWSER_EXECUTABLES: &[&str] = &["ardia", "chrome"];

#[cfg(target_os = "linux")]
static OWN_EXECUTABLE: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();

#[cfg(target_os = "linux")]
pub fn remember_own_executable() {
    own_executable();
}

#[cfg(target_os = "linux")]
fn own_executable() -> Option<String> {
    OWN_EXECUTABLE
        .get_or_init(|| {
            std::fs::read_link("/proc/self/exe")
                .ok()?
                .into_os_string()
                .into_string()
                .ok()
        })
        .clone()
}

#[cfg(not(target_os = "linux"))]
fn own_executable() -> Option<String> {
    None
}

#[cfg(target_os = "linux")]
pub fn launched_from_own_install(own_executable: &str, peer: &str) -> bool {
    let own = std::path::Path::new(
        own_executable
            .strip_suffix(" (deleted)")
            .unwrap_or(own_executable),
    );
    let peer = std::path::Path::new(peer);
    if !own.is_absolute() || !peer.is_absolute() {
        return false;
    }
    peer == own
        || (peer.parent() == own.parent()
            && peer
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| BROWSER_EXECUTABLES.contains(&name)))
}

pub fn start_time_in_stat(stat: &str) -> Option<u64> {
    let after_name = &stat[stat.rfind(')')? + 1..];
    after_name.split_whitespace().nth(19)?.parse().ok()
}

pub fn token_for(uid: u32, gid: u32, pid: i32, started: u64) -> Option<PeerToken> {
    (pid > 0).then_some(PeerToken([
        0,
        uid,
        gid,
        0,
        0,
        pid as u32,
        (started >> 32) as u32,
        started as u32,
    ]))
}

pub fn started_of(token: &PeerToken) -> u64 {
    (u64::from(token.0[6]) << 32) | u64::from(token.0[7])
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{ControlPeer, PeerToken, start_time_in_stat, started_of, token_for};

    fn start_time(pid: i32) -> Option<u64> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        start_time_in_stat(&stat)
    }

    pub fn peer_token(fd: std::os::fd::RawFd) -> Option<PeerToken> {
        let mut credentials = libc::ucred {
            pid: 0,
            uid: 0,
            gid: 0,
        };
        let mut length = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        let got = unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&mut credentials as *mut libc::ucred).cast(),
                &mut length,
            )
        };
        if got != 0 || length as usize != std::mem::size_of::<libc::ucred>() {
            ardia_telemetry::counts::count("cli_socket_peer_lookup_failures");
            return None;
        }
        let started = start_time(credentials.pid)?;
        token_for(credentials.uid, credentials.gid, credentials.pid, started)
    }

    pub fn alive(token: &PeerToken) -> bool {
        start_time(token.pid()).is_some_and(|started| started == started_of(token))
    }

    fn described(pid: i32, at: &str) -> ControlPeer {
        let path = std::fs::read_link(format!("/proc/{at}/exe"))
            .ok()
            .and_then(|path| path.to_str().map(str::to_owned))
            .filter(|path| path.starts_with('/') && !path.ends_with(" (deleted)"));
        ControlPeer {
            path,
            ..ControlPeer::unknown(pid)
        }
    }

    pub fn resolve(token: &PeerToken) -> ControlPeer {
        let pid = token.pid();
        let peer = described(pid, &pid.to_string());
        if alive(token) {
            peer
        } else {
            ControlPeer::unknown(pid)
        }
    }

    pub fn resolve_self() -> ControlPeer {
        described(std::process::id() as i32, "self")
    }
}

#[cfg(not(target_os = "macos"))]
pub fn signed_for_distribution() -> bool {
    false
}

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::c_void;

    use objc2::msg_send;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2_foundation::{NSData, NSNumber, NSString, NSURL};

    use super::{ControlPeer, PeerToken, Signer, developer_name};

    type OSStatus = i32;
    type CFTypeRef = *const c_void;

    const SOL_LOCAL: libc::c_int = 0;
    const LOCAL_PEERTOKEN: libc::c_int = 6;
    const SIGNING_INFORMATION: u32 = 1 << 1;
    const DYNAMIC_INFORMATION: u32 = 1 << 3;
    const CODE_SIGNING_RUNTIME: u32 = 0x10000;
    const DISTRIBUTION: &str = "anchor apple generic and (certificate leaf[field.1.2.840.113635.100.6.1.9] exists or certificate 1[field.1.2.840.113635.100.6.2.6] exists and certificate leaf[field.1.2.840.113635.100.6.1.13] exists)";

    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        static kSecGuestAttributeAudit: CFTypeRef;
        static kSecCodeInfoMainExecutable: CFTypeRef;
        static kSecCodeInfoIdentifier: CFTypeRef;
        static kSecCodeInfoUnique: CFTypeRef;
        static kSecCodeInfoFlags: CFTypeRef;
        static kSecCodeInfoTeamIdentifier: CFTypeRef;
        static kSecCodeInfoPList: CFTypeRef;
        static kSecCodeInfoCertificates: CFTypeRef;
        fn SecCodeCopyGuestWithAttributes(
            host: CFTypeRef,
            attributes: CFTypeRef,
            flags: u32,
            guest: *mut CFTypeRef,
        ) -> OSStatus;
        fn SecCodeCopySelf(flags: u32, code: *mut CFTypeRef) -> OSStatus;
        fn SecCodeCopyStaticCode(code: CFTypeRef, flags: u32, out: *mut CFTypeRef) -> OSStatus;
        fn SecCodeCopySigningInformation(
            code: CFTypeRef,
            flags: u32,
            information: *mut CFTypeRef,
        ) -> OSStatus;
        fn SecCodeCopyPath(code: CFTypeRef, flags: u32, path: *mut CFTypeRef) -> OSStatus;
        fn SecRequirementCreateWithString(
            text: CFTypeRef,
            flags: u32,
            requirement: *mut CFTypeRef,
        ) -> OSStatus;
        fn SecCodeCheckValidity(code: CFTypeRef, flags: u32, requirement: CFTypeRef) -> OSStatus;
        fn SecCertificateCopySubjectSummary(certificate: CFTypeRef) -> CFTypeRef;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(object: CFTypeRef);
    }

    struct Owned(CFTypeRef);

    impl Owned {
        fn take(status: OSStatus, object: CFTypeRef) -> Option<Self> {
            if status == 0 && !object.is_null() {
                return Some(Self(object));
            }
            ardia_telemetry::counts::count("cli_socket_peer_lookup_failures");
            None
        }
    }

    #[cfg(test)]
    static NULL_RELEASES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    impl Drop for Owned {
        fn drop(&mut self) {
            if self.0.is_null() {
                #[cfg(test)]
                NULL_RELEASES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                return;
            }
            unsafe { CFRelease(self.0) };
        }
    }

    #[cfg(test)]
    #[test]
    fn a_failed_lookup_with_a_null_pointer_is_an_unknown_peer_and_releases_nothing() {
        use std::sync::atomic::Ordering;
        let before = NULL_RELEASES.load(Ordering::Relaxed);
        assert!(Owned::take(-67_068, std::ptr::null()).is_none());
        assert!(Owned::take(0, std::ptr::null()).is_none());
        assert_eq!(
            NULL_RELEASES.load(Ordering::Relaxed),
            before,
            "no wrapper is ever made for a null pointer"
        );
        let unknown = super::ControlPeer::unknown(42);
        assert_eq!(unknown.name(), "An unknown program");
    }

    pub fn peer_token(fd: std::os::fd::RawFd) -> Option<PeerToken> {
        let mut token = [0u32; 8];
        let mut length = std::mem::size_of_val(&token) as libc::socklen_t;
        let got = unsafe {
            libc::getsockopt(
                fd,
                SOL_LOCAL,
                LOCAL_PEERTOKEN,
                token.as_mut_ptr().cast(),
                &mut length,
            )
        };
        (got == 0 && length as usize == std::mem::size_of_val(&token)).then_some(PeerToken(token))
    }

    fn guest(token: &PeerToken) -> Option<Owned> {
        let bytes: Vec<u8> = token.0.iter().flat_map(|v| v.to_ne_bytes()).collect();
        let data = NSData::with_bytes(&bytes);
        let attributes: Retained<AnyObject> = unsafe {
            let key = kSecGuestAttributeAudit as *const AnyObject;
            msg_send![objc2::class!(NSDictionary), dictionaryWithObject: &*data, forKey: key]
        };
        let mut code: CFTypeRef = std::ptr::null();
        let status = unsafe {
            SecCodeCopyGuestWithAttributes(
                std::ptr::null(),
                Retained::as_ptr(&attributes).cast(),
                0,
                &mut code,
            )
        };
        Owned::take(status, code)
    }

    pub fn alive(token: &PeerToken) -> bool {
        guest(token).is_some()
    }

    pub fn resolve(token: &PeerToken) -> ControlPeer {
        match guest(token) {
            Some(code) => resolve_code(&code, token.pid()),
            None => ControlPeer::unknown(token.pid()),
        }
    }

    pub fn resolve_self() -> ControlPeer {
        let mut code: CFTypeRef = std::ptr::null();
        let status = unsafe { SecCodeCopySelf(0, &mut code) };
        match Owned::take(status, code) {
            Some(code) => resolve_code(&code, std::process::id() as i32),
            None => ControlPeer::unknown(0),
        }
    }

    pub fn signed_for_distribution() -> bool {
        let mut code: CFTypeRef = std::ptr::null();
        let status = unsafe { SecCodeCopySelf(0, &mut code) };
        let Some(code) = Owned::take(status, code) else {
            return true;
        };
        let Some(requirement) = requirement(DISTRIBUTION) else {
            return true;
        };
        unsafe { SecCodeCheckValidity(code.0, 0, requirement.0) == 0 }
    }

    fn requirement(text: &str) -> Option<Owned> {
        let text = NSString::from_str(text);
        let mut requirement: CFTypeRef = std::ptr::null();
        let status = unsafe {
            SecRequirementCreateWithString(Retained::as_ptr(&text).cast(), 0, &mut requirement)
        };
        Owned::take(status, requirement)
    }

    fn satisfies(code: &Owned, text: &str) -> bool {
        requirement(text).is_some_and(|req| unsafe { SecCodeCheckValidity(code.0, 0, req.0) == 0 })
    }

    fn value(dict: &AnyObject, key: CFTypeRef) -> Option<&AnyObject> {
        unsafe {
            let found: *mut AnyObject = msg_send![dict, objectForKey: key as *const AnyObject];
            found.as_ref()
        }
    }

    fn text_value(dict: &AnyObject, key: CFTypeRef) -> Option<String> {
        value(dict, key)?
            .downcast_ref::<NSString>()
            .map(|s| s.to_string())
    }

    fn named(dict: &AnyObject, key: &str) -> Option<String> {
        let key = NSString::from_str(key);
        text_value(dict, Retained::as_ptr(&key).cast())
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    fn static_path(code: &Owned) -> Option<String> {
        let mut url: CFTypeRef = std::ptr::null();
        let status = unsafe { SecCodeCopyPath(code.0, 0, &mut url) };
        let url = Owned::take(status, url)?;
        let url = unsafe { &*(url.0 as *const NSURL) };
        url.path().map(|p| p.to_string())
    }

    fn resolve_code(code: &Owned, pid: i32) -> ControlPeer {
        let mut fixed: CFTypeRef = std::ptr::null();
        let status = unsafe { SecCodeCopyStaticCode(code.0, 0, &mut fixed) };
        let Some(fixed) = Owned::take(status, fixed) else {
            return ControlPeer::unknown(pid);
        };
        let mut info: CFTypeRef = std::ptr::null();
        let status = unsafe {
            SecCodeCopySigningInformation(
                fixed.0,
                SIGNING_INFORMATION | DYNAMIC_INFORMATION,
                &mut info,
            )
        };
        let info = Owned::take(status, info);
        let dict = info
            .as_ref()
            .and_then(|info| unsafe { (info.0 as *const AnyObject).as_ref() });
        let path = dict
            .and_then(|d| value(d, unsafe { kSecCodeInfoMainExecutable }))
            .and_then(|v| v.downcast_ref::<NSURL>())
            .and_then(|url| url.path())
            .map(|p| p.to_string())
            .or_else(|| static_path(&fixed));
        let identifier = dict.and_then(|d| text_value(d, unsafe { kSecCodeInfoIdentifier }));
        let declared_hash = dict
            .and_then(|d| value(d, unsafe { kSecCodeInfoUnique }))
            .and_then(|v| v.downcast_ref::<NSData>())
            .map(|data| hex(&data.to_vec()));
        let flags = dict
            .and_then(|d| value(d, unsafe { kSecCodeInfoFlags }))
            .and_then(|v| v.downcast_ref::<NSNumber>())
            .map_or(0, |n| n.as_u32());
        let team = dict.and_then(|d| text_value(d, unsafe { kSecCodeInfoTeamIdentifier }));
        let plist = dict.and_then(|d| value(d, unsafe { kSecCodeInfoPList }));
        let bundle_name = path
            .as_deref()
            .filter(|p| p.contains(".app/Contents/MacOS/"))
            .and(plist)
            .and_then(|plist| {
                named(plist, "CFBundleDisplayName").or_else(|| named(plist, "CFBundleName"))
            });
        let signer = match team.as_deref().filter(|t| !t.is_empty()) {
            Some(team)
                if satisfies(
                    code,
                    &format!("anchor apple generic and certificate leaf[subject.OU] = \"{team}\""),
                ) =>
            {
                Signer::Team(team.to_owned())
            }
            _ if satisfies(code, "anchor apple") => Signer::Apple,
            _ => Signer::Other,
        };
        let cdhash = declared_hash.filter(|hash| satisfies(code, &format!("cdhash H\"{hash}\"")));
        let developer = match signer {
            Signer::Team(_) => dict
                .and_then(|d| value(d, unsafe { kSecCodeInfoCertificates }))
                .and_then(|list| unsafe {
                    let first: *mut AnyObject = msg_send![list, firstObject];
                    first.as_ref()
                })
                .and_then(|leaf| unsafe {
                    let summary =
                        SecCertificateCopySubjectSummary((leaf as *const AnyObject).cast());
                    Retained::from_raw(summary as *mut NSString)
                })
                .map(|summary| developer_name(&summary.to_string())),
            _ => None,
        };
        ControlPeer {
            pid,
            path,
            identifier,
            signer,
            developer,
            cdhash,
            hardened: flags & CODE_SIGNING_RUNTIME != 0,
            bundle_name,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(target_os = "linux")]
    fn the_install_folder_is_the_one_the_app_started_from_not_where_an_update_moved_it() {
        remember_own_executable();
        let started = own_executable().expect("own executable");
        assert_eq!(
            Policy::for_launch(false, None).own_executable.as_deref(),
            Some(started.as_str())
        );
        assert!(!launched_from_own_install(
            "/usr/lib/ardia.old-4242/ardia (deleted)",
            "/usr/lib/ardia/ardia"
        ));
        assert!(launched_from_own_install(
            "/usr/lib/ardia/ardia",
            "/usr/lib/ardia/ardia"
        ));
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_launch_from_the_browsers_own_install_folder_is_its_own_code_across_an_update() {
        let ours = [
            ("/usr/lib/ardia/chrome (deleted)", "/usr/lib/ardia/ardia"),
            ("/usr/lib/ardia/chrome (deleted)", "/usr/lib/ardia/chrome"),
            ("/usr/lib/ardia/chrome", "/usr/lib/ardia/ardia"),
            ("/usr/lib/ardia/ardia (deleted)", "/usr/lib/ardia/ardia"),
            ("/opt/ardia/lib/ardia/ardia", "/opt/ardia/lib/ardia/chrome"),
            (
                "/home/a/build/ardia_app-1f2e",
                "/home/a/build/ardia_app-1f2e",
            ),
        ];
        for (own, peer) in ours {
            assert!(launched_from_own_install(own, peer), "{own} {peer}");
        }
        let strangers = [
            ("/usr/lib/ardia/ardia", "/usr/lib/ardia/chrome-sandbox"),
            (
                "/usr/lib/ardia/ardia",
                "/usr/lib/ardia/chrome_crashpad_handler",
            ),
            ("/usr/lib/ardia/ardia", "/usr/lib/chromium/chrome"),
            ("/usr/lib/ardia/ardia", "/tmp/ardia"),
            ("/usr/lib/ardia/ardia", "/usr/lib/ardia/sub/ardia"),
            ("/usr/lib/ardia/ardia", "ardia"),
            ("ardia (deleted)", "ardia"),
            (
                "/home/a/build/ardia_app-1f2e",
                "/home/a/build/ardia_app-9c8d",
            ),
        ];
        for (own, peer) in strangers {
            assert!(!launched_from_own_install(own, peer), "{own} {peer}");
        }
    }

    #[test]
    fn a_linux_peer_token_carries_its_start_time_so_a_reused_pid_isnt_the_same_peer() {
        let stat =
            "1234 (odd ) name (x)) S 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 987654321 99";
        assert_eq!(start_time_in_stat(stat), Some(987_654_321));
        assert_eq!(start_time_in_stat("1234 no parens"), None);
        assert_eq!(start_time_in_stat("1 (a) S 1"), None);
        let token = token_for(1000, 1000, 1234, 0x1_0000_0002).unwrap();
        assert_eq!(token.pid(), 1234);
        assert_eq!(started_of(&token), 0x1_0000_0002);
        assert_ne!(token, token_for(1000, 1000, 1234, 3).unwrap());
        assert_eq!(token_for(1000, 1000, 0, 1), None);
        assert_eq!(token_for(1000, 1000, -1, 1), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_names_this_process_by_its_executable_for_one_time_approval() {
        let me = resolve_self();
        assert_eq!(me.pid, std::process::id() as i32);
        assert_eq!(
            me.path.as_deref(),
            std::env::current_exe()
                .ok()
                .as_deref()
                .and_then(|p| p.to_str())
        );
        assert_eq!(me.approval_key(), None);
        let (one, two) = std::os::unix::net::UnixStream::pair().unwrap();
        use std::os::fd::AsRawFd;
        let token = peer_token(one.as_raw_fd()).expect("SO_PEERCRED answers");
        assert_eq!(token.pid(), std::process::id() as i32);
        assert!(alive(&token));
        let connected = resolve(&token);
        assert_eq!(connected.path, me.path);
        assert_eq!(connected.approval_key(), None);
        let policy = Policy {
            own_code: Some(me),
            ..Policy::default()
        };
        assert_eq!(policy.verdict(&connected, &[], 0.0), Verdict::Ask(None));
        drop(two);
    }

    fn peer(signer: Signer) -> ControlPeer {
        ControlPeer {
            pid: 42,
            path: Some("/usr/local/bin/agent".into()),
            identifier: Some("com.example.agent".into()),
            signer,
            developer: Some("Example Corp".into()),
            cdhash: Some("abc123".into()),
            hardened: true,
            bundle_name: None,
        }
    }

    fn stored(key: &str, until: Option<f64>) -> StoredApproval {
        StoredApproval {
            key: key.into(),
            name: "agent".into(),
            signed_by: "x".into(),
            path: None,
            added: 0.0,
            until,
        }
    }

    #[test]
    fn keys_names_and_signers_match_the_old_peer() {
        let team = peer(Signer::Team("TEAM1".into()));
        assert_eq!(
            team.approval_key().as_deref(),
            Some("team:TEAM1:com.example.agent")
        );
        assert_eq!(team.signed_by(), "Signed by Example Corp (TEAM1)");
        assert_eq!(team.name(), "agent");
        let apple = peer(Signer::Apple);
        assert_eq!(
            apple.approval_key().as_deref(),
            Some("apple:com.example.agent")
        );
        assert_eq!(apple.signed_by(), "Part of macOS, signed by Apple");
        let other = peer(Signer::Other);
        assert_eq!(
            other.approval_key().as_deref(),
            Some("code:abc123:/usr/local/bin/agent")
        );
        assert_eq!(other.signed_by(), "Not signed by an identified developer");
        let unhashed = ControlPeer {
            cdhash: None,
            ..other
        };
        assert_eq!(unhashed.approval_key(), None);
        let nameless = ControlPeer {
            developer: None,
            ..peer(Signer::Team("T".into()))
        };
        assert_eq!(nameless.signed_by(), "Signed by developer team T");
        let bundled = ControlPeer {
            bundle_name: Some("Claude".into()),
            ..peer(Signer::Other)
        };
        assert_eq!(bundled.name(), "Claude");
        assert_eq!(ControlPeer::unknown(1).name(), "An unknown program");
    }

    #[test]
    fn plain_text_drops_controls_and_cuts_with_an_ellipsis() {
        assert_eq!(plain("a\u{0007}b\u{200B}c\u{202E}d", 10), "abcd");
        assert_eq!(plain("abcdef", 4), "abc…");
        assert_eq!(plain("abcd", 4), "abcd");
        assert_eq!(
            developer_name("Developer ID Application: Example Corp (TEAM1)"),
            "Example Corp"
        );
        assert_eq!(developer_name("Plain"), "Plain");
    }

    #[test]
    fn verdicts_follow_the_old_policy() {
        let now = 1_000.0;
        let other = peer(Signer::Other);
        let key = other.approval_key().expect("key");
        let policy = Policy::default();
        assert_eq!(
            policy.verdict(&other, &[], now),
            Verdict::Ask(Some(key.clone()))
        );
        assert_eq!(
            policy.verdict(&other, &[stored(&key, None)], now),
            Verdict::Approved(key.clone())
        );
        assert_eq!(
            policy.verdict(&other, &[stored(&key, Some(now + 1.0))], now),
            Verdict::Approved(key.clone())
        );
        assert_eq!(
            policy.verdict(&other, &[stored(&key, Some(now))], now),
            Verdict::Ask(Some(key.clone()))
        );
        assert_eq!(
            policy.verdict(&other, &[stored("code:other:/x", None)], now),
            Verdict::Ask(Some(key))
        );
        let bypass = Policy {
            same_user_is_enough: true,
            ..Policy::default()
        };
        assert_eq!(bypass.verdict(&other, &[], now), Verdict::SameUser);
        let ours = Policy {
            own_team: Some("TEAM1".into()),
            ..Policy::default()
        };
        let sibling = peer(Signer::Team("TEAM1".into()));
        assert_eq!(ours.verdict(&sibling, &[], now), Verdict::Ardia);
        let soft = ControlPeer {
            hardened: false,
            ..sibling
        };
        assert!(matches!(
            ours.verdict(&soft, &[], now),
            Verdict::Ask(Some(_))
        ));
        let same_binary = Policy {
            own_code: Some(other.clone()),
            ..Policy::default()
        };
        assert_eq!(same_binary.verdict(&other, &[], now), Verdict::Ardia);
        let unkeyed = ControlPeer::unknown(9);
        assert_eq!(policy.verdict(&unkeyed, &[], now), Verdict::Ask(None));
    }

    #[test]
    fn the_test_variable_reads_like_launch_config() {
        assert_eq!(
            test_value("onboarding,controlDoorbell", DOORBELL_TEST_KEY).as_deref(),
            Some("1")
        );
        assert_eq!(
            test_value("controlDoorbell = shown", DOORBELL_TEST_KEY).as_deref(),
            Some("shown")
        );
        assert_eq!(test_value("onboarding=1", DOORBELL_TEST_KEY), None);
        assert!(truthy("1") && truthy("shown"));
        assert!(!truthy("0") && !truthy("off") && !truthy("false"));
        let token = PeerToken([0, 0, 0, 0, 0, 77, 0, 3]);
        assert_eq!(token.pid(), 77);
        assert_eq!(token.process(), "77:3");
    }

    #[test]
    fn half_hour_approvals_carry_the_old_expiry() {
        let approval = peer(Signer::Other).approval("k", 100.0, Some(100.0 + HALF_HOUR_SECONDS));
        assert_eq!(approval.until, Some(1_900.0));
        assert_eq!(approval.name, "agent");
        assert_eq!(approval.path.as_deref(), Some("/usr/local/bin/agent"));
    }
}
