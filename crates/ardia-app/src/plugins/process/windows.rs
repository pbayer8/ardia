use std::ffi::OsStr;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use sha2::{Digest, Sha256};
use windows_sys::Win32::Foundation as win;
use windows_sys::Win32::Security as sec;
use windows_sys::Win32::Security::Authorization as authz;
use windows_sys::Win32::Storage::FileSystem as fs;
use windows_sys::Win32::System::IO as winio;
use windows_sys::Win32::System::JobObjects as job;
use windows_sys::Win32::System::Pipes as pipes;
use windows_sys::Win32::System::Threading as proc;

use super::{Kind, Launch, MAX_INCOMING_LINE, bounded_log};

pub(super) const HOST_BINARY_CANDIDATES: [&str; 3] = [
    "ardia-plugin-host.exe",
    "../Helpers/ardia-plugin-host.exe",
    "../Helpers/ArdiaPluginHost.exe",
];

const HRESULT_ALREADY_EXISTS: i32 = -2147024713;
const SE_GROUP_ENABLED: u32 = 4;
const ALL_APPLICATION_PACKAGES: &str = "S-1-15-2-1";
const CAPABILITY_INTERNET_CLIENT: &str = "S-1-15-3-1";
const CAPABILITY_PRIVATE_NETWORK: &str = "S-1-15-3-3";
const ACE_TYPE_ACCESS_ALLOWED: u8 = 0;
const ACE_TYPE_ACCESS_DENIED: u8 = 1;

static INHERIT_LOCK: Mutex<()> = Mutex::new(());
static ACL_GRANT_LOCK: Mutex<()> = Mutex::new(());

#[link(name = "userenv")]
unsafe extern "system" {
    fn CreateAppContainerProfile(
        psz_app_container_name: *const u16,
        psz_display_name: *const u16,
        psz_description: *const u16,
        p_capabilities: *const sec::SID_AND_ATTRIBUTES,
        dw_capability_count: u32,
        pp_sid_app_container_sid: *mut sec::PSID,
    ) -> i32;
    fn DeriveAppContainerSidFromAppContainerName(
        psz_app_container_name: *const u16,
        ppsid_app_container_sid: *mut sec::PSID,
    ) -> i32;
}

fn wide_nul(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn wide_os_nul(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain(std::iter::once(0)).collect()
}

struct EventHandle(OwnedHandle);

impl EventHandle {
    fn new_manual() -> io::Result<Self> {
        let handle = unsafe { proc::CreateEventW(null(), 1, 0, null()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(unsafe { OwnedHandle::from_raw_handle(handle) }))
    }

    fn raw(&self) -> win::HANDLE {
        self.0.as_raw_handle()
    }

    fn reset(&self) {
        unsafe { proc::ResetEvent(self.raw()) };
    }

    fn set(&self) {
        unsafe { proc::SetEvent(self.raw()) };
    }
}

struct PipeCore {
    handle: OwnedHandle,
    close_event: EventHandle,
    closed: AtomicBool,
}

impl PipeCore {
    fn close(&self) {
        if !self.closed.swap(true, Ordering::AcqRel) {
            self.close_event.set();
            unsafe {
                winio::CancelIoEx(self.handle.as_raw_handle(), null());
                pipes::DisconnectNamedPipe(self.handle.as_raw_handle());
            }
        }
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }
}

pub(super) struct Transport {
    pipe: Arc<PipeCore>,
}

impl Transport {
    pub(super) fn close(&self) {
        self.pipe.close();
    }
}

pub(super) struct Writer {
    pipe: Arc<PipeCore>,
}

impl Writer {
    pub(super) fn write_within(&self, line: &[u8], deadline: Duration) -> bool {
        let Ok(event) = EventHandle::new_manual() else {
            return false;
        };
        let started = Instant::now();
        let mut rest = line;
        while !rest.is_empty() {
            if self.pipe.is_closed() {
                return false;
            }
            let left = deadline.saturating_sub(started.elapsed());
            if left.is_zero() {
                return false;
            }
            let chunk = rest.len().min(64 << 10) as u32;
            let mut ov: winio::OVERLAPPED = unsafe { std::mem::zeroed() };
            ov.hEvent = event.raw();
            event.reset();
            let ok = unsafe {
                fs::WriteFile(
                    self.pipe.handle.as_raw_handle(),
                    rest.as_ptr(),
                    chunk,
                    null_mut(),
                    &mut ov,
                )
            };
            let mut written = 0u32;
            if ok != 0 {
                if unsafe {
                    winio::GetOverlappedResult(
                        self.pipe.handle.as_raw_handle(),
                        &ov,
                        &mut written,
                        0,
                    )
                } == 0
                {
                    return false;
                }
            } else {
                if unsafe { win::GetLastError() } != win::ERROR_IO_PENDING {
                    return false;
                }
                let wait_ms = left.as_millis().clamp(1, u32::MAX as u128 - 1) as u32;
                let handles = [event.raw(), self.pipe.close_event.raw()];
                let waited =
                    unsafe { proc::WaitForMultipleObjects(2, handles.as_ptr(), 0, wait_ms) };
                if waited != win::WAIT_OBJECT_0 {
                    unsafe { winio::CancelIoEx(self.pipe.handle.as_raw_handle(), &ov) };
                    let mut ignored = 0u32;
                    unsafe {
                        winio::GetOverlappedResult(
                            self.pipe.handle.as_raw_handle(),
                            &ov,
                            &mut ignored,
                            1,
                        )
                    };
                    return false;
                }
                if unsafe {
                    winio::GetOverlappedResult(
                        self.pipe.handle.as_raw_handle(),
                        &ov,
                        &mut written,
                        0,
                    )
                } == 0
                {
                    return false;
                }
            }
            if written == 0 {
                return false;
            }
            rest = &rest[written as usize..];
        }
        true
    }
}

pub(super) struct Reader {
    pipe: Arc<PipeCore>,
}

impl Reader {
    pub(super) fn read_lines(self, mut on_line: impl FnMut(String)) -> super::ReadEnd {
        let Ok(event) = EventHandle::new_manual() else {
            return super::ReadEnd::Closed;
        };
        let mut chunk = vec![0u8; 64 << 10];
        let mut pending = Vec::new();
        let mut start = 0usize;
        let mut scanned = 0usize;
        loop {
            while let Some(offset) = pending[scanned..].iter().position(|&b| b == b'\n') {
                let end = scanned + offset;
                if end - start > MAX_INCOMING_LINE {
                    return super::ReadEnd::Oversized;
                }
                let raw = &pending[start..end];
                let text = String::from_utf8_lossy(raw);
                let text = text.trim_end_matches('\r');
                if !text.is_empty() {
                    on_line(text.to_owned());
                }
                start = end + 1;
                scanned = start;
            }
            scanned = pending.len();
            if pending.len() - start > MAX_INCOMING_LINE {
                return super::ReadEnd::Oversized;
            }
            if start > 0 && start * 2 >= pending.len() {
                pending.drain(..start);
                scanned -= start;
                start = 0;
            }
            if self.pipe.is_closed() {
                break;
            }
            let mut ov: winio::OVERLAPPED = unsafe { std::mem::zeroed() };
            ov.hEvent = event.raw();
            event.reset();
            let ok = unsafe {
                fs::ReadFile(
                    self.pipe.handle.as_raw_handle(),
                    chunk.as_mut_ptr(),
                    chunk.len() as u32,
                    null_mut(),
                    &mut ov,
                )
            };
            let mut read = 0u32;
            if ok != 0 {
                if unsafe {
                    winio::GetOverlappedResult(self.pipe.handle.as_raw_handle(), &ov, &mut read, 0)
                } == 0
                {
                    break;
                }
            } else {
                if unsafe { win::GetLastError() } != win::ERROR_IO_PENDING {
                    break;
                }
                let handles = [event.raw(), self.pipe.close_event.raw()];
                let waited =
                    unsafe { proc::WaitForMultipleObjects(2, handles.as_ptr(), 0, proc::INFINITE) };
                if waited != win::WAIT_OBJECT_0 {
                    unsafe { winio::CancelIoEx(self.pipe.handle.as_raw_handle(), &ov) };
                    let mut ignored = 0u32;
                    unsafe {
                        winio::GetOverlappedResult(
                            self.pipe.handle.as_raw_handle(),
                            &ov,
                            &mut ignored,
                            1,
                        )
                    };
                    break;
                }
                if unsafe {
                    winio::GetOverlappedResult(self.pipe.handle.as_raw_handle(), &ov, &mut read, 0)
                } == 0
                {
                    break;
                }
            }
            if read == 0 {
                break;
            }
            pending.extend_from_slice(&chunk[..read as usize]);
        }
        if start < pending.len() && pending.len() - start <= MAX_INCOMING_LINE {
            let text = String::from_utf8_lossy(&pending[start..]);
            let text = text.trim_end_matches('\r');
            if !text.is_empty() {
                on_line(text.to_owned());
            }
        }
        super::ReadEnd::Closed
    }
}

fn open_pipe_pair() -> io::Result<(Arc<PipeCore>, OwnedHandle)> {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let name = wide_nul(&format!(
        "\\\\.\\pipe\\LOCAL\\ardia-plugin-{}-{id}-{}",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    let server = unsafe {
        pipes::CreateNamedPipeW(
            name.as_ptr(),
            fs::PIPE_ACCESS_DUPLEX | fs::FILE_FLAG_OVERLAPPED | fs::FILE_FLAG_FIRST_PIPE_INSTANCE,
            pipes::PIPE_TYPE_BYTE | pipes::PIPE_READMODE_BYTE | pipes::PIPE_WAIT,
            1,
            64 << 10,
            64 << 10,
            0,
            null(),
        )
    };
    if server == win::INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let server = unsafe { OwnedHandle::from_raw_handle(server) };
    let connect_event = EventHandle::new_manual()?;
    let mut ov: winio::OVERLAPPED = unsafe { std::mem::zeroed() };
    ov.hEvent = connect_event.raw();
    let connected = unsafe { pipes::ConnectNamedPipe(server.as_raw_handle(), &mut ov) };
    let pending = connected == 0 && unsafe { win::GetLastError() } == win::ERROR_IO_PENDING;
    let sa = sec::SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<sec::SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: null_mut(),
        bInheritHandle: 0,
    };
    let client = unsafe {
        fs::CreateFileW(
            name.as_ptr(),
            fs::FILE_GENERIC_READ | fs::FILE_GENERIC_WRITE,
            0,
            &sa,
            fs::OPEN_EXISTING,
            fs::FILE_FLAG_OVERLAPPED,
            null_mut(),
        )
    };
    if client == win::INVALID_HANDLE_VALUE {
        let error = io::Error::last_os_error();
        if pending {
            unsafe { winio::CancelIoEx(server.as_raw_handle(), &ov) };
            let mut ignored = 0u32;
            unsafe { winio::GetOverlappedResult(server.as_raw_handle(), &ov, &mut ignored, 1) };
        }
        return Err(error);
    }
    let client = unsafe { OwnedHandle::from_raw_handle(client) };
    if pending {
        let mut ignored = 0u32;
        if unsafe { winio::GetOverlappedResult(server.as_raw_handle(), &ov, &mut ignored, 1) } == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    let close_event = EventHandle::new_manual()?;
    Ok((
        Arc::new(PipeCore {
            handle: server,
            close_event,
            closed: AtomicBool::new(false),
        }),
        client,
    ))
}

struct FreeSidGuard(sec::PSID);

impl Drop for FreeSidGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { sec::FreeSid(self.0) };
        }
    }
}

struct LocalSidGuard(sec::PSID);

impl Drop for LocalSidGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { win::LocalFree(self.0.cast()) };
        }
    }
}

fn app_container_name(plugin_name: &str, app_data: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(plugin_name.as_bytes());
    hasher.update([0u8]);
    hasher.update(super::normalize_path(app_data).to_lowercase().as_bytes());
    let digest = hasher.finalize();
    let mut suffix = String::with_capacity(16);
    for byte in &digest[..8] {
        use std::fmt::Write;
        let _ = write!(&mut suffix, "{byte:02x}");
    }
    let cleaned: String = plugin_name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .take(32)
        .collect();
    format!("Ardia.Plugin.{cleaned}.{suffix}")
}

fn ensure_app_container_sid(plugin_name: &str, app_data: &str) -> Result<FreeSidGuard, String> {
    let name = wide_nul(&app_container_name(plugin_name, app_data));
    let display = wide_nul(&format!("Ardia Plugin ({plugin_name})"));
    let desc = wide_nul("Ardia sandboxed plugin container");
    let mut sid: sec::PSID = null_mut();
    let hr = unsafe {
        CreateAppContainerProfile(
            name.as_ptr(),
            display.as_ptr(),
            desc.as_ptr(),
            null(),
            0,
            &mut sid,
        )
    };
    if hr >= 0 && !sid.is_null() {
        return Ok(FreeSidGuard(sid));
    }
    if hr == HRESULT_ALREADY_EXISTS {
        let derived = unsafe { DeriveAppContainerSidFromAppContainerName(name.as_ptr(), &mut sid) };
        if derived >= 0 && !sid.is_null() {
            return Ok(FreeSidGuard(sid));
        }
        return Err(format!(
            "couldn't derive AppContainer SID (0x{:08x})",
            derived as u32
        ));
    }
    Err(format!(
        "couldn't create AppContainer profile (0x{:08x})",
        hr as u32
    ))
}

fn parse_sid(text: &str) -> Result<LocalSidGuard, String> {
    let wide = wide_nul(text);
    let mut sid: sec::PSID = null_mut();
    if unsafe { authz::ConvertStringSidToSidW(wide.as_ptr(), &mut sid) } == 0 || sid.is_null() {
        return Err(format!(
            "couldn't parse capability SID {text} ({})",
            io::Error::last_os_error()
        ));
    }
    Ok(LocalSidGuard(sid))
}

fn map_file_rights(mask: u32) -> u32 {
    let mut rights = mask;
    if rights & win::GENERIC_ALL != 0 {
        rights |= fs::FILE_ALL_ACCESS;
    }
    if rights & win::GENERIC_READ != 0 {
        rights |= fs::FILE_GENERIC_READ;
    }
    if rights & win::GENERIC_WRITE != 0 {
        rights |= fs::FILE_GENERIC_WRITE;
    }
    if rights & win::GENERIC_EXECUTE != 0 {
        rights |= fs::FILE_GENERIC_EXECUTE;
    }
    rights
}

fn dacl_grants_to_any(dacl: *const sec::ACL, sids: &[sec::PSID], needed: u32) -> bool {
    if dacl.is_null() {
        return true;
    }
    let mut size_info: sec::ACL_SIZE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe {
        sec::GetAclInformation(
            dacl,
            (&raw mut size_info).cast(),
            std::mem::size_of_val(&size_info) as u32,
            sec::AclSizeInformation,
        )
    } == 0
    {
        return false;
    }
    let mut allowed = 0u32;
    let mut denied = 0u32;
    for index in 0..size_info.AceCount {
        let mut ace_ptr: *mut std::ffi::c_void = null_mut();
        if unsafe { sec::GetAce(dacl, index, &mut ace_ptr) } == 0 || ace_ptr.is_null() {
            return false;
        }
        let header = unsafe { *(ace_ptr as *const sec::ACE_HEADER) };
        if header.AceFlags & (sec::INHERIT_ONLY_ACE as u8) != 0 {
            continue;
        }
        match header.AceType {
            ACE_TYPE_ACCESS_DENIED => {
                let ace = ace_ptr as *const sec::ACCESS_DENIED_ACE;
                let mask = map_file_rights(unsafe { (*ace).Mask });
                let ace_sid = unsafe { (&raw const (*ace).SidStart) as sec::PSID };
                if sids
                    .iter()
                    .any(|&s| unsafe { sec::EqualSid(ace_sid, s) } != 0)
                {
                    denied |= mask & !allowed;
                }
            }
            ACE_TYPE_ACCESS_ALLOWED => {
                let ace = ace_ptr as *const sec::ACCESS_ALLOWED_ACE;
                let mask = map_file_rights(unsafe { (*ace).Mask });
                let ace_sid = unsafe { (&raw const (*ace).SidStart) as sec::PSID };
                if sids
                    .iter()
                    .any(|&s| unsafe { sec::EqualSid(ace_sid, s) } != 0)
                {
                    allowed |= mask & !denied;
                }
            }
            _ => {}
        }
    }
    (allowed & needed) == needed
}

fn path_already_grants(path: &Path, sids: &[sec::PSID], needed: u32) -> bool {
    let wide = wide_os_nul(path.as_os_str());
    let mut dacl: *mut sec::ACL = null_mut();
    let mut sd: sec::PSECURITY_DESCRIPTOR = null_mut();
    let read = unsafe {
        authz::GetNamedSecurityInfoW(
            wide.as_ptr(),
            authz::SE_FILE_OBJECT,
            sec::DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            &mut dacl,
            null_mut(),
            &mut sd,
        )
    };
    if read != 0 {
        return false;
    }
    let granted = dacl_grants_to_any(dacl, sids, needed);
    if !sd.is_null() {
        unsafe { win::LocalFree(sd) };
    }
    granted
}

const LOW_INTEGRITY_INHERITED: &str = "S:(ML;OICI;NW;;;LW)";

fn label_low_integrity(path: &Path) -> Result<(), String> {
    let wide = wide_os_nul(path.as_os_str());
    let sddl = wide_nul(LOW_INTEGRITY_INHERITED);
    let mut sd: sec::PSECURITY_DESCRIPTOR = null_mut();
    let converted = unsafe {
        authz::ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            authz::SDDL_REVISION_1,
            &mut sd,
            null_mut(),
        )
    };
    if converted == 0 || sd.is_null() {
        return Err(format!(
            "couldn't build the low integrity label ({})",
            io::Error::last_os_error()
        ));
    }
    let mut present = 0;
    let mut defaulted = 0;
    let mut sacl: *mut sec::ACL = null_mut();
    let found =
        unsafe { sec::GetSecurityDescriptorSacl(sd, &mut present, &mut sacl, &mut defaulted) };
    let applied = if found != 0 && present != 0 && !sacl.is_null() {
        unsafe {
            authz::SetNamedSecurityInfoW(
                wide.as_ptr(),
                authz::SE_FILE_OBJECT,
                sec::LABEL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                null(),
                sacl,
            )
        }
    } else {
        win::ERROR_INVALID_SECURITY_DESCR
    };
    unsafe { win::LocalFree(sd) };
    if applied != 0 {
        return Err(format!(
            "couldn't label {} for the sandbox (error {applied})",
            path.display()
        ));
    }
    Ok(())
}

fn grant_sid_access(path: &Path, sid: sec::PSID, rights: u32, inherit: bool) -> Result<(), String> {
    let _grants = ACL_GRANT_LOCK.lock();
    let wide = wide_os_nul(path.as_os_str());
    let mut old_dacl: *mut sec::ACL = null_mut();
    let mut sd: sec::PSECURITY_DESCRIPTOR = null_mut();
    let read = unsafe {
        authz::GetNamedSecurityInfoW(
            wide.as_ptr(),
            authz::SE_FILE_OBJECT,
            sec::DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            &mut old_dacl,
            null_mut(),
            &mut sd,
        )
    };
    if read != 0 {
        return Err(format!(
            "couldn't read ACL on {} (error {read})",
            path.display()
        ));
    }
    if old_dacl.is_null() {
        if !sd.is_null() {
            unsafe { win::LocalFree(sd) };
        }
        return Ok(());
    }
    let ea = authz::EXPLICIT_ACCESS_W {
        grfAccessPermissions: rights,
        grfAccessMode: authz::GRANT_ACCESS,
        grfInheritance: if inherit {
            sec::SUB_CONTAINERS_AND_OBJECTS_INHERIT
        } else {
            sec::NO_INHERITANCE
        },
        Trustee: authz::TRUSTEE_W {
            pMultipleTrustee: null_mut(),
            MultipleTrusteeOperation: authz::NO_MULTIPLE_TRUSTEE,
            TrusteeForm: authz::TRUSTEE_IS_SID,
            TrusteeType: authz::TRUSTEE_IS_UNKNOWN,
            ptstrName: sid.cast(),
        },
    };
    let mut new_dacl: *mut sec::ACL = null_mut();
    let merged = unsafe { authz::SetEntriesInAclW(1, &ea, old_dacl, &mut new_dacl) };
    if !sd.is_null() {
        unsafe { win::LocalFree(sd) };
    }
    if merged != 0 {
        return Err(format!(
            "couldn't update ACL for {} (error {merged})",
            path.display()
        ));
    }
    let applied = unsafe {
        authz::SetNamedSecurityInfoW(
            wide.as_ptr(),
            authz::SE_FILE_OBJECT,
            sec::DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            new_dacl,
            null_mut(),
        )
    };
    if !new_dacl.is_null() {
        unsafe { win::LocalFree(new_dacl.cast()) };
    }
    if applied != 0 {
        return Err(format!(
            "couldn't apply ACL on {} (error {applied})",
            path.display()
        ));
    }
    Ok(())
}

fn create_job(kind: Kind) -> Result<OwnedHandle, String> {
    let handle = unsafe { job::CreateJobObjectW(null(), null()) };
    if handle.is_null() {
        return Err(format!(
            "couldn't create job object ({})",
            io::Error::last_os_error()
        ));
    }
    let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut extended: job::JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    extended.BasicLimitInformation.LimitFlags =
        job::JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | job::JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
    if kind == Kind::Script {
        extended.BasicLimitInformation.LimitFlags |= job::JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
        extended.BasicLimitInformation.ActiveProcessLimit = 1;
    }
    if unsafe {
        job::SetInformationJobObject(
            handle.as_raw_handle(),
            job::JobObjectExtendedLimitInformation,
            (&raw const extended).cast(),
            std::mem::size_of_val(&extended) as u32,
        )
    } == 0
    {
        return Err(format!(
            "couldn't configure job limits ({})",
            io::Error::last_os_error()
        ));
    }
    let ui = job::JOBOBJECT_BASIC_UI_RESTRICTIONS {
        UIRestrictionsClass: job::JOB_OBJECT_UILIMIT_DESKTOP
            | job::JOB_OBJECT_UILIMIT_DISPLAYSETTINGS
            | job::JOB_OBJECT_UILIMIT_EXITWINDOWS
            | job::JOB_OBJECT_UILIMIT_GLOBALATOMS
            | job::JOB_OBJECT_UILIMIT_HANDLES
            | job::JOB_OBJECT_UILIMIT_READCLIPBOARD
            | job::JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS
            | job::JOB_OBJECT_UILIMIT_WRITECLIPBOARD,
    };
    if unsafe {
        job::SetInformationJobObject(
            handle.as_raw_handle(),
            job::JobObjectBasicUIRestrictions,
            (&raw const ui).cast(),
            std::mem::size_of_val(&ui) as u32,
        )
    } == 0
    {
        return Err(format!(
            "couldn't configure job UI limits ({})",
            io::Error::last_os_error()
        ));
    }
    Ok(handle)
}

fn quote_arg(arg: &str, out: &mut String) {
    let needs_quotes = arg.is_empty() || arg.chars().any(|c| c == ' ' || c == '\t' || c == '"');
    if !needs_quotes {
        out.push_str(arg);
        return;
    }
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        if ch == '\\' {
            backslashes += 1;
        } else if ch == '"' {
            for _ in 0..(backslashes * 2 + 1) {
                out.push('\\');
            }
            out.push('"');
            backslashes = 0;
        } else {
            for _ in 0..backslashes {
                out.push('\\');
            }
            backslashes = 0;
            out.push(ch);
        }
    }
    for _ in 0..(backslashes * 2) {
        out.push('\\');
    }
    out.push('"');
}

const COMMAND_LINE_LIMIT: usize = 32_767;

fn build_command_line(program: &str, arguments: &[String]) -> Result<Vec<u16>, String> {
    let mut line = String::new();
    quote_arg(program, &mut line);
    for arg in arguments {
        line.push(' ');
        quote_arg(arg, &mut line);
    }
    let wide = wide_nul(&line);
    if wide.len() > COMMAND_LINE_LIMIT {
        return Err(format!(
            "its command line is {} characters long, over Windows' limit of {}",
            wide.len(),
            COMMAND_LINE_LIMIT
        ));
    }
    Ok(wide)
}

fn build_environment_block(env: &[(String, String)], handle: win::HANDLE) -> Vec<u16> {
    let mut entries: Vec<(String, String)> = env
        .iter()
        .filter(|(k, _)| !k.eq_ignore_ascii_case("ARDIA_PLUGIN_HANDLE"))
        .cloned()
        .collect();
    entries.push(("ARDIA_PLUGIN_HANDLE".into(), (handle as usize).to_string()));
    entries.sort_by_key(|a| a.0.to_ascii_uppercase());
    let mut block: Vec<u16> = Vec::new();
    for (k, v) in entries {
        block.extend(k.encode_utf16());
        block.push(b'=' as u16);
        block.extend(v.encode_utf16());
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    block
}

fn open_nul() -> io::Result<OwnedHandle> {
    let name = wide_nul("NUL");
    let sa = sec::SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<sec::SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: null_mut(),
        bInheritHandle: 0,
    };
    let handle = unsafe {
        fs::CreateFileW(
            name.as_ptr(),
            fs::FILE_GENERIC_READ,
            fs::FILE_SHARE_READ | fs::FILE_SHARE_WRITE,
            &sa,
            fs::OPEN_EXISTING,
            0,
            null_mut(),
        )
    };
    if handle == win::INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

struct InheritGuard {
    handles: Vec<win::HANDLE>,
}

impl InheritGuard {
    fn enable(handles: &[win::HANDLE]) -> io::Result<Self> {
        let mut guard = Self {
            handles: Vec::with_capacity(handles.len()),
        };
        for &handle in handles {
            if unsafe {
                win::SetHandleInformation(
                    handle,
                    win::HANDLE_FLAG_INHERIT,
                    win::HANDLE_FLAG_INHERIT,
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }
            guard.handles.push(handle);
        }
        Ok(guard)
    }
}

impl Drop for InheritGuard {
    fn drop(&mut self) {
        for &handle in &self.handles {
            unsafe { win::SetHandleInformation(handle, win::HANDLE_FLAG_INHERIT, 0) };
        }
    }
}

#[derive(Clone)]
pub(super) struct Control {
    job: Arc<OwnedHandle>,
    terminated: Arc<AtomicBool>,
}

impl Control {
    fn kill_now(&self) {
        if !self.terminated.swap(true, Ordering::AcqRel) {
            unsafe { job::TerminateJobObject(self.job.as_raw_handle(), 1) };
        }
    }

    pub(super) fn terminate(&self, grace: Duration) {
        if grace.is_zero() {
            self.kill_now();
            return;
        }
        let control = self.clone();
        crate::counted::schedule_under("plugin-terminate", grace, move || {
            control.kill_now();
        });
    }
}

pub(super) struct Waiter {
    process: OwnedHandle,
    control: Control,
}

impl Waiter {
    pub(super) fn wait(self) -> (Option<i32>, Option<i32>) {
        unsafe { proc::WaitForSingleObject(self.process.as_raw_handle(), proc::INFINITE) };
        let mut code = 0u32;
        let exit_code =
            if unsafe { proc::GetExitCodeProcess(self.process.as_raw_handle(), &mut code) } != 0 {
                Some(code as i32)
            } else {
                None
            };
        self.control.kill_now();
        (exit_code, None)
    }
}

pub(super) struct Spawned {
    pub(super) pid: u32,
    pub(super) transport: Transport,
    pub(super) writer: Writer,
    pub(super) reader: Reader,
    pub(super) control: Control,
    pub(super) waiter: Waiter,
}

fn under_system_root(path: &Path) -> bool {
    let Some(root) = std::env::var_os("SYSTEMROOT") else {
        return false;
    };
    let root = super::normalize_path(&root.to_string_lossy());
    let target = super::normalize_path(&path.to_string_lossy());
    super::is_inside(&target, &root)
}

fn install_roots() -> Vec<String> {
    let mut roots: Vec<String> = ["PROGRAMFILES", "PROGRAMFILES(X86)", "PROGRAMW6432"]
        .iter()
        .filter_map(|name| std::env::var(name).ok())
        .map(|value| super::normalize_path(&value))
        .collect();
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        roots.push(format!("{}/programs", super::normalize_path(&local)));
    }
    roots
}

fn windows_install_folder_in(
    spec: &super::SandboxSpec,
    launched: &Path,
    roots: &[String],
) -> Option<PathBuf> {
    if spec.kind == Kind::Script {
        return None;
    }
    let parent = launched.parent()?;
    let norm = super::normalize_path(&parent.to_string_lossy());
    let parts_count = norm.split('/').filter(|part| !part.is_empty()).count();
    let below_volume_root = if norm.starts_with("//") { 3 } else { 2 };
    if parts_count < below_volume_root {
        return None;
    }
    if !roots
        .iter()
        .any(|root| norm != *root && super::is_inside(&norm, root))
    {
        return None;
    }
    let home = super::normalize_path(&spec.home);
    let app_data = super::normalize_path(&spec.app_data);
    let config = super::normalize_path(&spec.config);
    let plugin = super::normalize_path(&spec.plugin);
    if super::is_inside(&home, &norm) {
        return None;
    }
    if (super::is_inside(&app_data, &norm)
        || super::is_inside(&norm, &app_data)
        || super::is_inside(&config, &norm)
        || super::is_inside(&norm, &config))
        && !super::is_inside(&norm, &plugin)
    {
        return None;
    }
    for var in [
        "USERPROFILE",
        "LOCALAPPDATA",
        "APPDATA",
        "PROGRAMFILES",
        "PROGRAMFILES(X86)",
        "PROGRAMDATA",
        "SYSTEMROOT",
        "TEMP",
        "TMP",
    ] {
        if let Ok(value) = std::env::var(var) {
            let shared = super::normalize_path(&value);
            if norm == shared || super::is_inside(&shared, &norm) {
                return None;
            }
            if var == "LOCALAPPDATA" && norm == format!("{shared}/programs") {
                return None;
            }
        }
    }
    Some(parent.to_path_buf())
}

fn ensure_program_access(
    spec: &super::SandboxSpec,
    launched: &Path,
    sid: sec::PSID,
    all_packages: sec::PSID,
    rx: u32,
) -> Result<(), String> {
    ensure_program_access_in(spec, launched, sid, all_packages, rx, &install_roots())
}

fn ensure_program_access_in(
    spec: &super::SandboxSpec,
    launched: &Path,
    sid: sec::PSID,
    all_packages: sec::PSID,
    rx: u32,
    roots: &[String],
) -> Result<(), String> {
    let launched_str = launched.to_string_lossy();
    if under_system_root(launched) {
        return Ok(());
    }
    let check_sids = [sid, all_packages];
    if super::is_inside(&launched_str, &spec.plugin) {
        if path_already_grants(launched, &check_sids, rx) {
            return Ok(());
        }
        return grant_sid_access(launched, sid, rx, false);
    }
    if let Some(install_dir) = windows_install_folder_in(spec, launched, roots) {
        if path_already_grants(&install_dir, &check_sids, rx)
            && path_already_grants(launched, &check_sids, rx)
        {
            return Ok(());
        }
        if grant_sid_access(&install_dir, sid, rx, true).is_ok()
            && path_already_grants(launched, &check_sids, rx)
        {
            return Ok(());
        }
    }
    if path_already_grants(launched, &check_sids, rx) {
        return Ok(());
    }
    grant_sid_access(launched, sid, rx, false)
}

pub(super) fn launch(launch: &Launch) -> Result<Spawned, String> {
    let spec = &launch.sandbox;
    let plugin_path = PathBuf::from(super::strip_win32_verbatim(&spec.plugin));
    let data_path = PathBuf::from(super::strip_win32_verbatim(&spec.data));
    let launched_str = super::strip_win32_verbatim(&launch.launched);
    let launched_path = Path::new(&launched_str);
    let cwd_path = super::strip_verbatim_path(launch.cwd.clone());
    let mut cmd_line = build_command_line(&launched_str, &launch.arguments)?;
    let sid = ensure_app_container_sid(&launch.name, &spec.app_data)?;
    let all_packages = parse_sid(ALL_APPLICATION_PACKAGES)?;
    let rx = fs::FILE_GENERIC_READ | fs::FILE_GENERIC_EXECUTE;
    let rw = fs::FILE_GENERIC_READ | fs::FILE_GENERIC_WRITE | fs::DELETE | fs::FILE_DELETE_CHILD;
    grant_sid_access(&plugin_path, sid.0, rx, true)?;
    ensure_program_access(spec, launched_path, sid.0, all_packages.0, rx)?;
    if spec.kind == Kind::Program {
        grant_sid_access(&data_path, sid.0, rw, true)?;
        label_low_integrity(&data_path)?;
    }
    let mut cap_guards: Vec<LocalSidGuard> = Vec::new();
    if spec.kind == Kind::Program && spec.network {
        cap_guards.push(parse_sid(CAPABILITY_INTERNET_CLIENT)?);
        cap_guards.push(parse_sid(CAPABILITY_PRIVATE_NETWORK)?);
    }
    let mut cap_attrs: Vec<sec::SID_AND_ATTRIBUTES> = cap_guards
        .iter()
        .map(|guard| sec::SID_AND_ATTRIBUTES {
            Sid: guard.0,
            Attributes: SE_GROUP_ENABLED,
        })
        .collect();
    let mut sec_caps = sec::SECURITY_CAPABILITIES {
        AppContainerSid: sid.0,
        Capabilities: if cap_attrs.is_empty() {
            null_mut()
        } else {
            cap_attrs.as_mut_ptr()
        },
        CapabilityCount: cap_attrs.len() as u32,
        Reserved: 0,
    };
    let (pipe, client_pipe) = open_pipe_pair().map_err(|e| format!("no channel ({e})"))?;
    let log = bounded_log(&launch.log).map_err(|e| format!("its log couldn't be opened ({e})"))?;
    let log_handle = log.as_raw_handle() as win::HANDLE;
    let nul = open_nul().map_err(|e| format!("couldn't open NUL ({e})"))?;
    let mut inherited = [client_pipe.as_raw_handle(), log_handle, nul.as_raw_handle()];
    let mut attr_size = 0usize;
    unsafe {
        proc::InitializeProcThreadAttributeList(null_mut(), 2, 0, &mut attr_size);
    }
    if attr_size == 0 {
        return Err(format!(
            "couldn't size process attribute list ({})",
            io::Error::last_os_error()
        ));
    }
    let mut attr_buf = vec![0u64; attr_size.div_ceil(std::mem::size_of::<u64>())];
    let attr_list = attr_buf.as_mut_ptr() as proc::LPPROC_THREAD_ATTRIBUTE_LIST;
    if unsafe { proc::InitializeProcThreadAttributeList(attr_list, 2, 0, &mut attr_size) } == 0 {
        return Err(format!(
            "couldn't initialize process attribute list ({})",
            io::Error::last_os_error()
        ));
    }
    struct AttrGuard(proc::LPPROC_THREAD_ATTRIBUTE_LIST);
    impl Drop for AttrGuard {
        fn drop(&mut self) {
            unsafe { proc::DeleteProcThreadAttributeList(self.0) };
        }
    }
    let _attr_guard = AttrGuard(attr_list);
    if unsafe {
        proc::UpdateProcThreadAttribute(
            attr_list,
            0,
            proc::PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
            inherited.as_mut_ptr().cast(),
            std::mem::size_of_val(&inherited),
            null_mut(),
            null(),
        )
    } == 0
    {
        return Err(format!(
            "couldn't set inherited handle list ({})",
            io::Error::last_os_error()
        ));
    }
    if unsafe {
        proc::UpdateProcThreadAttribute(
            attr_list,
            0,
            proc::PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES as usize,
            (&raw mut sec_caps).cast(),
            std::mem::size_of_val(&sec_caps),
            null_mut(),
            null(),
        )
    } == 0
    {
        return Err(format!(
            "couldn't set AppContainer security capabilities ({})",
            io::Error::last_os_error()
        ));
    }
    let job_handle = Arc::new(create_job(spec.kind)?);
    let mut startup: proc::STARTUPINFOEXW = unsafe { std::mem::zeroed() };
    startup.StartupInfo.cb = std::mem::size_of::<proc::STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = proc::STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = nul.as_raw_handle();
    startup.StartupInfo.hStdOutput = log_handle;
    startup.StartupInfo.hStdError = log_handle;
    startup.lpAttributeList = attr_list;
    let app_name = wide_nul(&launched_str);
    let cwd = wide_os_nul(cwd_path.as_os_str());
    let env_block = build_environment_block(&launch.env, client_pipe.as_raw_handle());
    let mut info: proc::PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    let created = {
        let _inherit_lock = INHERIT_LOCK.lock();
        let _inherit_guard = InheritGuard::enable(&inherited)
            .map_err(|e| format!("couldn't share plugin handles ({e})"))?;
        let ok = unsafe {
            proc::CreateProcessW(
                app_name.as_ptr(),
                cmd_line.as_mut_ptr(),
                null(),
                null(),
                1,
                proc::CREATE_SUSPENDED
                    | proc::CREATE_NO_WINDOW
                    | proc::EXTENDED_STARTUPINFO_PRESENT
                    | proc::CREATE_UNICODE_ENVIRONMENT,
                env_block.as_ptr().cast(),
                cwd.as_ptr(),
                &startup.StartupInfo,
                &mut info,
            )
        };
        let error = (ok == 0).then(io::Error::last_os_error);
        drop(_inherit_guard);
        drop(client_pipe);
        drop(nul);
        drop(log);
        error
    };
    if let Some(error) = created {
        return Err(format!("it couldn't start ({error})"));
    }
    let process = unsafe { OwnedHandle::from_raw_handle(info.hProcess) };
    let thread = unsafe { OwnedHandle::from_raw_handle(info.hThread) };
    if unsafe { job::AssignProcessToJobObject(job_handle.as_raw_handle(), process.as_raw_handle()) }
        == 0
    {
        let error = io::Error::last_os_error();
        unsafe { proc::TerminateProcess(process.as_raw_handle(), 1) };
        return Err(format!("couldn't assign plugin to job object ({error})"));
    }
    if unsafe { proc::ResumeThread(thread.as_raw_handle()) } == u32::MAX {
        let error = io::Error::last_os_error();
        unsafe { job::TerminateJobObject(job_handle.as_raw_handle(), 1) };
        return Err(format!("couldn't resume plugin process ({error})"));
    }
    drop(thread);
    let control = Control {
        job: job_handle,
        terminated: Arc::new(AtomicBool::new(false)),
    };
    Ok(Spawned {
        pid: info.dwProcessId,
        transport: Transport {
            pipe: Arc::clone(&pipe),
        },
        writer: Writer {
            pipe: Arc::clone(&pipe),
        },
        reader: Reader { pipe },
        control: control.clone(),
        waiter: Waiter { process, control },
    })
}

#[cfg(test)]
mod tests {
    use super::super::{SandboxSpec, helper_environment, resolved, spawn};
    use super::*;
    use std::sync::mpsc;

    fn program_spec(base: &Path) -> super::super::SandboxSpec {
        let text = |path: PathBuf| path.to_string_lossy().into_owned();
        super::super::SandboxSpec {
            home: text(base.join("home")),
            app_data: text(
                base.join("home")
                    .join("AppData")
                    .join("Local")
                    .join("Ardia"),
            ),
            config: text(base.join("home").join(".config").join("ardia")),
            plugin: text(
                base.join("home")
                    .join(".config")
                    .join("ardia")
                    .join("plugins")
                    .join("p"),
            ),
            data: text(
                base.join("home")
                    .join("AppData")
                    .join("Local")
                    .join("Ardia")
                    .join("PluginData")
                    .join("p"),
            ),
            program: String::new(),
            network: false,
            kind: Kind::Program,
        }
    }

    #[test]
    fn only_folders_below_an_install_root_get_a_folder_wide_grant() {
        let spec = program_spec(Path::new(r"D:\ardia-spec"));
        let roots = vec![super::super::normalize_path(r"D:\Programs")];
        let folder = |program: &str| windows_install_folder_in(&spec, Path::new(program), &roots);
        assert_eq!(
            folder(r"D:\Programs\Vendor\helper.exe"),
            Some(PathBuf::from(r"D:\Programs\Vendor"))
        );
        assert_eq!(folder(r"D:\Programs\helper.exe"), None);
        assert_eq!(folder(r"\\server\share\helper.exe"), None);
        assert_eq!(folder(r"\\?\UNC\server\share\helper.exe"), None);
        assert_eq!(folder(r"\\server\share\tools\helper.exe"), None);
        assert_eq!(folder(r"C:\Users\me\Downloads\helper.exe"), None);
        assert_eq!(folder(r"D:\helper.exe"), None);
        let share_roots = vec![super::super::normalize_path(r"\\server\share")];
        assert_eq!(
            windows_install_folder_in(&spec, Path::new(r"\\server\share\helper.exe"), &share_roots),
            None
        );
    }

    #[test]
    fn a_program_whose_own_acl_blocks_inheritance_still_gets_its_grant() {
        let dir = tempfile::tempdir().unwrap();
        let tools = dir.path().join("tools");
        std::fs::create_dir_all(&tools).unwrap();
        let program = tools.join("helper.exe");
        std::fs::write(&program, b"MZ").unwrap();
        let blocked = std::process::Command::new("icacls")
            .arg(&program)
            .args(["/inheritance:r", "/grant:r", "*S-1-1-0:(F)"])
            .status()
            .unwrap();
        assert!(blocked.success());
        let sid = parse_sid("S-1-15-2-1-2-3-4-5-6-7").unwrap();
        let all_packages = parse_sid(ALL_APPLICATION_PACKAGES).unwrap();
        let rx = fs::FILE_GENERIC_READ | fs::FILE_GENERIC_EXECUTE;
        let spec = program_spec(dir.path());
        let roots = vec![super::super::normalize_path(&dir.path().to_string_lossy())];
        assert_eq!(
            windows_install_folder_in(&spec, &program, &roots),
            Some(tools)
        );
        ensure_program_access_in(&spec, &program, sid.0, all_packages.0, rx, &roots).unwrap();
        assert!(path_already_grants(&program, &[sid.0], rx));
    }

    const MANDATORY_LABEL_ACE_TYPE: u32 = 17;
    const NO_WRITE_UP: u32 = 1;

    fn low_integrity_label(path: &Path) -> Option<(u32, u32)> {
        let wide = wide_os_nul(path.as_os_str());
        let mut sacl: *mut sec::ACL = null_mut();
        let mut sd: sec::PSECURITY_DESCRIPTOR = null_mut();
        let read = unsafe {
            authz::GetNamedSecurityInfoW(
                wide.as_ptr(),
                authz::SE_FILE_OBJECT,
                sec::LABEL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                null_mut(),
                &mut sacl,
                &mut sd,
            )
        };
        if read != 0 {
            return None;
        }
        let low = parse_sid("S-1-16-4096").ok()?;
        let mut found = None;
        if !sacl.is_null() {
            for index in 0..u32::from(unsafe { (*sacl).AceCount }) {
                let mut ace: *mut std::ffi::c_void = null_mut();
                if unsafe { sec::GetAce(sacl, index, &mut ace) } == 0 {
                    continue;
                }
                let label = ace.cast::<sec::SYSTEM_MANDATORY_LABEL_ACE>();
                let header = unsafe { (*label).Header };
                if u32::from(header.AceType) != MANDATORY_LABEL_ACE_TYPE {
                    continue;
                }
                let sid = unsafe { std::ptr::addr_of_mut!((*label).SidStart) }.cast();
                if unsafe { sec::EqualSid(sid, low.0) } != 0 {
                    found = Some((u32::from(header.AceFlags), unsafe { (*label).Mask }));
                }
            }
        }
        if !sd.is_null() {
            unsafe { win::LocalFree(sd) };
        }
        found
    }

    #[test]
    fn concurrent_grants_on_one_folder_keep_every_sid() {
        let dir = tempfile::tempdir().unwrap();
        let shared = dir.path().join("Vendor");
        std::fs::create_dir_all(&shared).unwrap();
        let rx = fs::FILE_GENERIC_READ | fs::FILE_GENERIC_EXECUTE;
        let names: Vec<String> = (1..=8)
            .map(|n| format!("S-1-15-2-1-2-3-4-5-6-{n}"))
            .collect();
        std::thread::scope(|scope| {
            for name in &names {
                let shared = shared.clone();
                scope.spawn(move || {
                    let sid = parse_sid(name).unwrap();
                    grant_sid_access(&shared, sid.0, rx, true).unwrap();
                });
            }
        });
        for name in &names {
            let sid = parse_sid(name).unwrap();
            assert!(
                path_already_grants(&shared, &[sid.0], rx),
                "{name} lost its grant"
            );
        }
    }

    #[test]
    fn a_sidecar_data_folder_is_labelled_low_integrity_for_everything_inside_it() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("PluginData").join("helper");
        std::fs::create_dir_all(&data).unwrap();
        label_low_integrity(&data).unwrap();
        let inherit = sec::OBJECT_INHERIT_ACE | sec::CONTAINER_INHERIT_ACE;
        let (flags, mask) = low_integrity_label(&data).expect("the folder carries the low label");
        assert_eq!(flags & inherit, inherit, "{flags:#x}");
        assert_eq!(mask & NO_WRITE_UP, NO_WRITE_UP, "{mask:#x}");
        std::fs::create_dir(data.join("settings")).unwrap();
        std::fs::write(data.join("settings").join("state.json"), b"{}").unwrap();
        for inside in [
            data.join("settings"),
            data.join("settings").join("state.json"),
        ] {
            let (flags, _) = low_integrity_label(&inside).expect("children inherit the low label");
            assert_ne!(
                flags & sec::INHERITED_ACE,
                0,
                "{}: {flags:#x}",
                inside.display()
            );
        }
    }

    #[test]
    fn an_appcontainer_helper_gets_the_local_app_data_windows_redirects() {
        let Ok(local) = std::env::var("LOCALAPPDATA") else {
            return;
        };
        let env = helper_environment("notes", Path::new(r"C:\data\notes"));
        assert!(
            env.iter()
                .any(|(key, value)| key == "LOCALAPPDATA" && *value == local),
            "{env:?}"
        );
    }

    #[test]
    fn windows_command_line_quotes_spaces_and_quotes() {
        let mut out = String::new();
        quote_arg(r#"C:\Program Files\Ardia\host.exe"#, &mut out);
        assert_eq!(out, r#""C:\Program Files\Ardia\host.exe""#);
        out.clear();
        quote_arg(r#"a"b\"#, &mut out);
        assert_eq!(out, r#""a\"b\\""#);
    }

    #[test]
    fn a_command_line_over_the_windows_limit_is_refused_before_any_grant() {
        let short = vec!["--flag".to_owned(), "with space".to_owned()];
        assert_eq!(
            build_command_line(r"C:\tools\helper.exe", &short).unwrap(),
            wide_nul(r#"C:\tools\helper.exe --flag "with space""#)
        );
        let quoted = vec!["\"".repeat(600); 31];
        let refused = build_command_line(r"C:\tools\helper.exe", &quoted).unwrap_err();
        assert!(refused.contains("32767"), "{refused}");
        let at_limit_text = "a".repeat(COMMAND_LINE_LIMIT - 1 - "helper.exe ".len());
        assert_eq!(
            build_command_line("helper.exe", &[at_limit_text])
                .unwrap()
                .len(),
            COMMAND_LINE_LIMIT
        );
        let over_text = "a".repeat(COMMAND_LINE_LIMIT - "helper.exe ".len());
        assert!(build_command_line("helper.exe", &[over_text]).is_err());
    }

    #[test]
    fn a_launch_with_an_oversized_command_line_leaves_the_plugin_folder_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path();
        let plugin = base.join("config").join("plugins").join("long");
        let data = base.join("app").join("PluginData").join("long");
        std::fs::create_dir_all(&plugin).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        let real = |p: &Path| resolved(p).unwrap();
        let program = std::env::var("SYSTEMROOT")
            .map(|root| format!(r"{root}\System32\whoami.exe"))
            .unwrap();
        let launch = Launch {
            name: "long".into(),
            sandbox: SandboxSpec {
                home: real(base),
                config: real(&base.join("config")),
                app_data: real(&base.join("app")),
                plugin: real(&plugin),
                data: real(&data),
                program: program.clone(),
                network: false,
                kind: Kind::Program,
            },
            launched: program,
            cwd: plugin.clone(),
            arguments: vec!["\"".repeat(600); 31],
            env: helper_environment("long", &data),
            log: data.join("plugin.log"),
            plugin_identity: None,
            plugin_folder: None,
            sidecar_in_plugin: None,
        };
        let sid = ensure_app_container_sid("long", &launch.sandbox.app_data).unwrap();
        let rx = fs::FILE_GENERIC_READ | fs::FILE_GENERIC_EXECUTE;
        let refused = super::launch(&launch).err().unwrap();
        assert!(refused.contains("command line"), "{refused}");
        assert!(!path_already_grants(&plugin, &[sid.0], rx));
        assert!(!data.join("plugin.log").exists());
    }

    #[test]
    fn a_folder_with_a_null_dacl_keeps_it_when_a_sandbox_grant_is_added() {
        let dir = tempfile::tempdir().unwrap();
        let open = dir.path().join("open");
        std::fs::create_dir_all(&open).unwrap();
        let wide = wide_os_nul(open.as_os_str());
        let set = unsafe {
            authz::SetNamedSecurityInfoW(
                wide.as_ptr(),
                authz::SE_FILE_OBJECT,
                sec::DACL_SECURITY_INFORMATION | sec::UNPROTECTED_DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };
        assert_eq!(set, 0);
        let sid = parse_sid("S-1-15-2-1-2-3-4-5-6-9").unwrap();
        let rx = fs::FILE_GENERIC_READ | fs::FILE_GENERIC_EXECUTE;
        grant_sid_access(&open, sid.0, rx, true).unwrap();
        let mut dacl: *mut sec::ACL = null_mut();
        let mut sd: sec::PSECURITY_DESCRIPTOR = null_mut();
        let read = unsafe {
            authz::GetNamedSecurityInfoW(
                wide.as_ptr(),
                authz::SE_FILE_OBJECT,
                sec::DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                &mut dacl,
                null_mut(),
                &mut sd,
            )
        };
        assert_eq!(read, 0);
        let still_null = dacl.is_null();
        unsafe { win::LocalFree(sd) };
        assert!(still_null, "the null DACL was replaced");
        let empty = dir.path().join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        let blocked = std::process::Command::new("icacls")
            .arg(&empty)
            .args(["/inheritance:r"])
            .status()
            .unwrap();
        assert!(blocked.success());
        grant_sid_access(&empty, sid.0, rx, true).unwrap();
        assert!(path_already_grants(&empty, &[sid.0], rx));
    }

    #[test]
    fn a_plugin_local_program_that_blocks_inheritance_still_gets_its_grant() {
        let dir = tempfile::tempdir().unwrap();
        let spec = program_spec(dir.path());
        let plugin = PathBuf::from(&spec.plugin);
        std::fs::create_dir_all(plugin.join("bin")).unwrap();
        let program = plugin.join("bin").join("helper.exe");
        std::fs::write(&program, b"MZ").unwrap();
        let sid = parse_sid("S-1-15-2-1-2-3-4-5-6-8").unwrap();
        let all_packages = parse_sid(ALL_APPLICATION_PACKAGES).unwrap();
        let rx = fs::FILE_GENERIC_READ | fs::FILE_GENERIC_EXECUTE;
        grant_sid_access(&plugin, sid.0, rx, true).unwrap();
        assert!(path_already_grants(&program, &[sid.0], rx));
        let blocked = std::process::Command::new("icacls")
            .arg(&program)
            .args(["/inheritance:r", "/grant:r", "*S-1-1-0:(F)"])
            .status()
            .unwrap();
        assert!(blocked.success());
        assert!(!path_already_grants(&program, &[sid.0], rx));
        ensure_program_access_in(&spec, &program, sid.0, all_packages.0, rx, &[]).unwrap();
        assert!(path_already_grants(&program, &[sid.0], rx));
    }

    #[test]
    fn app_container_names_differ_between_data_folders_but_not_spellings_of_one() {
        let normal = app_container_name("notes", r"C:\Users\me\AppData\Local\Ardia");
        let scratch = app_container_name("notes", r"C:\Users\me\ardia-scratch\data");
        assert_ne!(normal.to_ascii_lowercase(), scratch.to_ascii_lowercase());
        assert_eq!(
            normal,
            app_container_name("notes", r"\\?\c:\users\ME\AppData\Local\Ardia\")
        );
        assert!(scratch.len() <= 64);
    }

    #[test]
    fn app_container_names_do_not_collide_on_punctuation_case_or_long_prefix() {
        let data = r"C:\Users\me\AppData\Local\Ardia";
        let app_container_name = |name: &str| app_container_name(name, data);
        let hyphen = app_container_name("my-plugin");
        let underscore = app_container_name("my_plugin");
        assert_ne!(hyphen.to_ascii_lowercase(), underscore.to_ascii_lowercase());
        assert!(hyphen.len() <= 64);
        assert!(underscore.len() <= 64);

        let upper = app_container_name("MyPlugin");
        let lower = app_container_name("myplugin");
        assert_ne!(upper.to_ascii_lowercase(), lower.to_ascii_lowercase());

        let long_a = app_container_name(&format!("{}a", "x".repeat(50)));
        let long_b = app_container_name(&format!("{}b", "x".repeat(50)));
        assert_ne!(long_a.to_ascii_lowercase(), long_b.to_ascii_lowercase());
        assert!(long_a.len() <= 64);
        assert!(long_b.len() <= 64);
    }

    #[test]
    fn under_system_root_matches_verbatim_paths() {
        let Some(root) = std::env::var_os("SYSTEMROOT") else {
            return;
        };
        let verbatim = format!(r"\\?\{}\System32\cmd.exe", root.to_string_lossy());
        assert!(under_system_root(Path::new(&verbatim)));
    }

    #[test]
    fn reader_flushes_unterminated_trailing_line_and_pipe_close_disconnects_client() {
        let (pipe, client) = open_pipe_pair().unwrap();
        let reader = Reader {
            pipe: Arc::clone(&pipe),
        };
        let (tx, rx) = mpsc::channel();
        let read_thread = std::thread::spawn(move || {
            reader.read_lines(move |line| {
                let _ = tx.send(line);
            });
        });
        let event = EventHandle::new_manual().unwrap();
        let mut ov: winio::OVERLAPPED = unsafe { std::mem::zeroed() };
        ov.hEvent = event.raw();
        let payload = b"first\nsecond_without_newline";
        let ok = unsafe {
            fs::WriteFile(
                client.as_raw_handle(),
                payload.as_ptr(),
                payload.len() as u32,
                null_mut(),
                &mut ov,
            )
        };
        if ok == 0 {
            assert_eq!(unsafe { win::GetLastError() }, win::ERROR_IO_PENDING);
            let mut written = 0u32;
            assert_ne!(
                unsafe { winio::GetOverlappedResult(client.as_raw_handle(), &ov, &mut written, 1) },
                0
            );
        }
        drop(client);
        read_thread.join().unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), "first");
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            "second_without_newline"
        );

        let (pipe2, client2) = open_pipe_pair().unwrap();
        pipe2.close();
        let mut buf = [0u8; 16];
        let mut ov2: winio::OVERLAPPED = unsafe { std::mem::zeroed() };
        let event2 = EventHandle::new_manual().unwrap();
        ov2.hEvent = event2.raw();
        let ok2 = unsafe {
            fs::ReadFile(
                client2.as_raw_handle(),
                buf.as_mut_ptr(),
                buf.len() as u32,
                null_mut(),
                &mut ov2,
            )
        };
        assert_eq!(ok2, 0);
        let err = unsafe { win::GetLastError() };
        assert!(
            err == win::ERROR_BROKEN_PIPE || err == win::ERROR_PIPE_NOT_CONNECTED,
            "unexpected error {err}"
        );
    }

    #[test]
    fn windows_plugin_host_runs_inside_appcontainer_over_named_pipe() {
        let Some(exe) = super::super::host_binary() else {
            assert!(std::env::var_os("ARDIA_REQUIRE_PLUGIN_HOST").is_none());
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path();
        let config = base.join("config");
        let plugin = config.join("plugins").join("notes");
        let app = base.join("app");
        let data = app.join("PluginData").join("notes");
        std::fs::create_dir_all(&plugin).unwrap();
        std::fs::create_dir_all(data.join("home")).unwrap();
        std::fs::create_dir_all(data.join("tmp")).unwrap();
        std::fs::write(
            plugin.join("main.js"),
            br#"__ardiaBridge.onLine(line => __ardiaBridge.send(line));
__ardiaBridge.send(JSON.stringify({ id: 1, method: "hello" }));"#,
        )
        .unwrap();
        let real = |p: &Path| resolved(p).unwrap();
        let canonical_cwd = std::fs::canonicalize(&plugin).unwrap();
        let canonical_exe = std::fs::canonicalize(&exe).unwrap();
        let launch = Launch {
            name: "notes".into(),
            sandbox: SandboxSpec {
                home: real(base),
                config: real(&config),
                app_data: real(&app),
                plugin: real(&plugin),
                data: real(&data),
                program: real(&exe),
                network: false,
                kind: Kind::Script,
            },
            launched: canonical_exe.to_string_lossy().into_owned(),
            cwd: canonical_cwd,
            arguments: vec!["host".into(), "--entry".into(), "main.js".into()],
            env: helper_environment("notes", &data),
            log: data.join("plugin.log"),
            plugin_identity: None,
            plugin_folder: None,
            sidecar_in_plugin: None,
        };
        let (lines, input) = mpsc::channel();
        let (exit, exited) = mpsc::channel();
        let running = spawn(
            &launch,
            |_| true,
            move |line| {
                let _ = lines.send(line);
            },
            move |code, signal| {
                let _ = exit.send((code, signal));
            },
        )
        .unwrap();
        let first = input.recv_timeout(Duration::from_secs(10));
        let response = r#"{"id":1,"result":"acknowledged"}"#;
        assert!(running.send(response));
        let echo = input.recv_timeout(Duration::from_secs(10));
        running.close();
        let details = || std::fs::read_to_string(&launch.log).unwrap_or_default();
        let first: serde_json::Value =
            serde_json::from_str(&first.unwrap_or_else(|error| panic!("{error}: {}", details())))
                .unwrap();
        assert_eq!(first["method"], "hello");
        assert_eq!(
            echo.unwrap_or_else(|error| panic!("{error}: {}", details())),
            response
        );
        assert!(exited.recv_timeout(Duration::from_secs(10)).is_ok());
    }
}
