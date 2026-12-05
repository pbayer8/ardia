use crate::entry;
use crate::governor::TERMINATE;
use crate::platform::{IoStep, WaitReady};
use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::ptr::{null, null_mut};
use std::sync::atomic::Ordering;
use std::sync::Mutex;
use std::time::Duration;
use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Wdk::Storage::FileSystem as nt;
use windows_sys::Win32::Foundation as win;
use windows_sys::Win32::Security::Cryptography::{
    BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG,
};
use windows_sys::Win32::Storage::FileSystem as fs;
use windows_sys::Win32::System::Console::{
    SetConsoleCtrlHandler, CTRL_BREAK_EVENT, CTRL_CLOSE_EVENT, CTRL_C_EVENT, CTRL_SHUTDOWN_EVENT,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, GetCurrentThread, GetThreadTimes, ResetEvent, SetEvent,
    TerminateProcess, WaitForMultipleObjects, WaitForSingleObject, INFINITE,
};
use windows_sys::Win32::System::IO::{
    CancelIoEx, GetOverlappedResult, IO_STATUS_BLOCK, OVERLAPPED,
};

pub type RawHandle = isize;

const IO_BUFFER_SIZE: usize = 64 << 10;
static WAKE_LOCK: Mutex<isize> = Mutex::new(0);

unsafe extern "C" {
    fn _msize(block: *mut c_void) -> usize;
}

pub fn hard_exit(code: i32) -> ! {
    unsafe {
        TerminateProcess(GetCurrentProcess(), code as u32);
    }
    std::process::exit(code)
}

pub fn thread_cpu_ns() -> u64 {
    let mut creation = win::FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let mut exit = creation;
    let mut kernel = creation;
    let mut user = creation;
    let ok = unsafe {
        GetThreadTimes(
            GetCurrentThread(),
            &mut creation,
            &mut exit,
            &mut kernel,
            &mut user,
        )
    };
    if ok == 0 {
        return 0;
    }
    let to_u64 = |ft: win::FILETIME| ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64);
    to_u64(kernel)
        .saturating_add(to_u64(user))
        .saturating_mul(100)
}

pub(crate) unsafe fn usable_size(block: *mut c_void) -> usize {
    if block.is_null() {
        return 0;
    }
    let size = unsafe { _msize(block) };
    if size == usize::MAX {
        0
    } else {
        size
    }
}

pub fn random_fill(bytes: &mut [u8]) -> Result<(), &'static str> {
    for chunk in bytes.chunks_mut(u32::MAX as usize) {
        let status = unsafe {
            BCryptGenRandom(
                null_mut(),
                chunk.as_mut_ptr(),
                chunk.len() as u32,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        };
        if status < 0 {
            return Err("BCryptGenRandom failed, so the plugin host can't make random values");
        }
    }
    Ok(())
}

unsafe extern "system" fn ctrl_handler(kind: u32) -> i32 {
    if matches!(
        kind,
        CTRL_C_EVENT | CTRL_BREAK_EVENT | CTRL_CLOSE_EVENT | CTRL_SHUTDOWN_EVENT
    ) {
        TERMINATE.store(true, Ordering::Relaxed);
        let guard = WAKE_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if *guard != 0 {
            SetEvent(*guard as win::HANDLE);
        }
        1
    } else {
        0
    }
}

pub struct Wake {
    event: win::HANDLE,
    kept_until_exit: bool,
}

impl Wake {
    pub fn install() -> Result<Self, String> {
        let event = unsafe { CreateEventW(null(), 1, 0, null()) };
        if event.is_null() {
            return Err("the plugin host couldn't make its wake event".into());
        }
        {
            let mut guard = WAKE_LOCK
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *guard = event as isize;
        }
        if unsafe { SetConsoleCtrlHandler(Some(ctrl_handler), 1) } == 0 {
            let mut guard = WAKE_LOCK
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if *guard == event as isize {
                *guard = 0;
            }
            drop(guard);
            unsafe { win::CloseHandle(event) };
            return Err("the plugin host couldn't handle console control events".into());
        }
        Ok(Wake {
            event,
            kept_until_exit: false,
        })
    }

    pub fn keep_until_exit(&mut self) {
        self.kept_until_exit = true;
    }

    pub fn kept_handles(&self) -> [RawHandle; 1] {
        [self.event as RawHandle]
    }
}

impl Drop for Wake {
    fn drop(&mut self) {
        if self.kept_until_exit {
            return;
        }
        unsafe {
            SetConsoleCtrlHandler(Some(ctrl_handler), 0);
        }
        {
            let mut guard = WAKE_LOCK
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if *guard == self.event as isize {
                *guard = 0;
            }
        }
        if !self.event.is_null() {
            unsafe { win::CloseHandle(self.event) };
        }
    }
}

pub fn channel_handle() -> Result<RawHandle, String> {
    let (variable, text) = ["ARDIA_PLUGIN_HANDLE", "ARDIA_PLUGIN_FD"]
        .into_iter()
        .find_map(|variable| std::env::var(variable).ok().map(|text| (variable, text)))
        .ok_or_else(|| "ARDIA_PLUGIN_HANDLE isn't set".to_owned())?;
    let raw = text
        .parse::<usize>()
        .map_err(|_| format!("{variable} isn't a valid handle"))?;
    let handle = raw as win::HANDLE;
    if handle.is_null() || handle == win::INVALID_HANDLE_VALUE {
        return Err(format!("{variable} isn't open"));
    }
    let kind = unsafe { fs::GetFileType(handle) };
    if kind == fs::FILE_TYPE_UNKNOWN && unsafe { win::GetLastError() } != win::NO_ERROR {
        return Err(format!("{variable} {raw} isn't open"));
    }
    Ok(handle as RawHandle)
}

struct PendingIo {
    ov: Box<OVERLAPPED>,
    event: win::HANDLE,
    buf: Box<[u8]>,
    active: bool,
    pos: usize,
    len: usize,
}

impl PendingIo {
    fn new() -> io::Result<Self> {
        let event = unsafe { CreateEventW(null(), 1, 0, null()) };
        if event.is_null() {
            return Err(io::Error::last_os_error());
        }
        let mut ov: Box<OVERLAPPED> = Box::new(unsafe { std::mem::zeroed() });
        ov.hEvent = event;
        Ok(PendingIo {
            ov,
            event,
            buf: vec![0u8; IO_BUFFER_SIZE].into_boxed_slice(),
            active: false,
            pos: 0,
            len: 0,
        })
    }

    fn reset(&mut self) {
        unsafe {
            ResetEvent(self.event);
            *self.ov = std::mem::zeroed();
            self.ov.hEvent = self.event;
        }
    }
}

pub struct Transport {
    handle: win::HANDLE,
    reader: Option<PendingIo>,
    writer: Option<PendingIo>,
    eof: bool,
}

impl Transport {
    pub fn new(handle: RawHandle) -> Self {
        Transport {
            handle: handle as win::HANDLE,
            reader: None,
            writer: None,
            eof: false,
        }
    }

    pub fn raw_handle(&self) -> RawHandle {
        self.handle as RawHandle
    }

    pub fn open(&mut self) -> io::Result<()> {
        if self.reader.is_none() {
            self.reader = Some(PendingIo::new()?);
        }
        if self.writer.is_none() {
            self.writer = Some(PendingIo::new()?);
        }
        Ok(())
    }

    fn arm_read(&mut self, max_bytes: usize) -> IoStep {
        let Some(reader) = self.reader.as_mut() else {
            return IoStep::Closed;
        };
        if reader.pos < reader.len {
            return IoStep::Bytes(reader.len - reader.pos);
        }
        if self.eof {
            return IoStep::Closed;
        }
        if reader.active {
            let mut transferred = 0u32;
            let ok = unsafe { GetOverlappedResult(self.handle, &*reader.ov, &mut transferred, 0) };
            if ok != 0 {
                reader.active = false;
                if transferred == 0 {
                    self.eof = true;
                    return IoStep::Closed;
                }
                reader.pos = 0;
                reader.len = transferred as usize;
                return IoStep::Bytes(reader.len);
            }
            let err = unsafe { win::GetLastError() };
            if err == win::ERROR_IO_INCOMPLETE {
                return IoStep::WouldBlock;
            }
            reader.active = false;
            self.eof = true;
            return IoStep::Closed;
        }
        reader.reset();
        let want = max_bytes.clamp(1, reader.buf.len()) as u32;
        let ok = unsafe {
            fs::ReadFile(
                self.handle,
                reader.buf.as_mut_ptr(),
                want,
                null_mut(),
                &mut *reader.ov,
            )
        };
        if ok != 0 {
            let mut transferred = 0u32;
            if unsafe { GetOverlappedResult(self.handle, &*reader.ov, &mut transferred, 0) } == 0
                || transferred == 0
            {
                self.eof = true;
                return IoStep::Closed;
            }
            reader.pos = 0;
            reader.len = transferred as usize;
            return IoStep::Bytes(reader.len);
        }
        let err = unsafe { win::GetLastError() };
        if err == win::ERROR_IO_PENDING {
            reader.active = true;
            return IoStep::WouldBlock;
        }
        self.eof = true;
        IoStep::Closed
    }

    pub fn try_read(&mut self, buf: &mut [u8]) -> IoStep {
        if buf.is_empty() {
            return IoStep::Bytes(0);
        }
        match self.arm_read(buf.len()) {
            IoStep::Bytes(_) => {
                let reader = self.reader.as_mut().unwrap();
                let take = (reader.len - reader.pos).min(buf.len());
                buf[..take].copy_from_slice(&reader.buf[reader.pos..reader.pos + take]);
                reader.pos += take;
                if reader.pos == reader.len {
                    reader.pos = 0;
                    reader.len = 0;
                }
                IoStep::Bytes(take)
            }
            other => other,
        }
    }

    pub fn try_write(&mut self, buf: &[u8]) -> IoStep {
        let Some(writer) = self.writer.as_mut() else {
            return IoStep::Closed;
        };
        if writer.active {
            let mut transferred = 0u32;
            let ok = unsafe { GetOverlappedResult(self.handle, &*writer.ov, &mut transferred, 0) };
            if ok != 0 {
                writer.active = false;
                return IoStep::Bytes(transferred as usize);
            }
            let err = unsafe { win::GetLastError() };
            if err == win::ERROR_IO_INCOMPLETE {
                return IoStep::WouldBlock;
            }
            writer.active = false;
            return IoStep::Closed;
        }
        if buf.is_empty() {
            return IoStep::Bytes(0);
        }
        let chunk = buf.len().min(writer.buf.len());
        writer.buf[..chunk].copy_from_slice(&buf[..chunk]);
        writer.reset();
        let ok = unsafe {
            fs::WriteFile(
                self.handle,
                writer.buf.as_ptr(),
                chunk as u32,
                null_mut(),
                &mut *writer.ov,
            )
        };
        if ok != 0 {
            let mut transferred = 0u32;
            if unsafe { GetOverlappedResult(self.handle, &*writer.ov, &mut transferred, 0) } == 0 {
                return IoStep::Closed;
            }
            return IoStep::Bytes(transferred as usize);
        }
        let err = unsafe { win::GetLastError() };
        if err == win::ERROR_IO_PENDING {
            writer.active = true;
            return IoStep::WouldBlock;
        }
        IoStep::Closed
    }

    fn writer_ready(&self) -> bool {
        self.writer.as_ref().is_some_and(|w| {
            !w.active || unsafe { WaitForSingleObject(w.event, 0) } == win::WAIT_OBJECT_0
        })
    }

    pub fn wait(&mut self, wake: &Wake, want_write: bool, timeout: Option<Duration>) -> WaitReady {
        match self.arm_read(IO_BUFFER_SIZE) {
            IoStep::Bytes(_) | IoStep::Closed => {
                return WaitReady {
                    readable: true,
                    writable: want_write && self.writer_ready(),
                    woken: TERMINATE.load(Ordering::Relaxed),
                    error: false,
                };
            }
            IoStep::WouldBlock => {}
        }
        if want_write && self.writer_ready() {
            return WaitReady {
                readable: false,
                writable: true,
                woken: TERMINATE.load(Ordering::Relaxed),
                error: false,
            };
        }
        let Some(reader) = self.reader.as_ref() else {
            return WaitReady {
                error: true,
                ..WaitReady::default()
            };
        };
        let mut handles = [reader.event, wake.event, null_mut()];
        let mut count = 2u32;
        let waiting_write = want_write && self.writer.as_ref().is_some_and(|w| w.active);
        if waiting_write {
            handles[2] = self.writer.as_ref().unwrap().event;
            count = 3;
        }
        let wait_ms = match timeout {
            None => INFINITE,
            Some(wait) => wait.as_micros().div_ceil(1000).min(u32::MAX as u128 - 1) as u32,
        };
        let result = unsafe { WaitForMultipleObjects(count, handles.as_ptr(), 0, wait_ms) };
        if result == win::WAIT_FAILED {
            return WaitReady {
                error: true,
                ..WaitReady::default()
            };
        }
        let signaled =
            |event: win::HANDLE| unsafe { WaitForSingleObject(event, 0) } == win::WAIT_OBJECT_0;
        WaitReady {
            readable: signaled(handles[0]),
            woken: signaled(handles[1]),
            writable: waiting_write && signaled(handles[2]),
            error: false,
        }
    }
}

impl Drop for Transport {
    fn drop(&mut self) {
        let cancel_needed = self.reader.as_ref().is_some_and(|r| r.active)
            || self.writer.as_ref().is_some_and(|w| w.active);
        if cancel_needed && !self.handle.is_null() && self.handle != win::INVALID_HANDLE_VALUE {
            unsafe { CancelIoEx(self.handle, null()) };
        }
        if let Some(mut reader) = self.reader.take() {
            if reader.active {
                let mut transferred = 0u32;
                unsafe { GetOverlappedResult(self.handle, &*reader.ov, &mut transferred, 1) };
                reader.active = false;
            }
            if !reader.event.is_null() {
                unsafe { win::CloseHandle(reader.event) };
            }
        }
        if let Some(mut writer) = self.writer.take() {
            if writer.active {
                let mut transferred = 0u32;
                unsafe { GetOverlappedResult(self.handle, &*writer.ov, &mut transferred, 1) };
                writer.active = false;
            }
            if !writer.event.is_null() {
                unsafe { win::CloseHandle(writer.event) };
            }
        }
    }
}

pub fn close_handle(handle: RawHandle) {
    let h = handle as win::HANDLE;
    if !h.is_null() && h != win::INVALID_HANDLE_VALUE {
        unsafe { win::CloseHandle(h) };
    }
}

fn plain_component_utf16(part: &str) -> Option<Vec<u16>> {
    if part.is_empty()
        || part == "."
        || part == ".."
        || part.ends_with(['.', ' '])
        || part
            .chars()
            .any(|c| c.is_ascii_control() || r#"/\:<>"|?*"#.contains(c))
    {
        return None;
    }
    Some(part.encode_utf16().collect())
}

fn open_relative(parent: &File, part: &str, access: u32, kind: u32) -> io::Result<File> {
    let mut name = plain_component_utf16(part)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "bad name"))?;
    let byte_len = u16::try_from(name.len() * 2)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "name too long"))?;
    let unicode = win::UNICODE_STRING {
        Length: byte_len,
        MaximumLength: byte_len,
        Buffer: name.as_mut_ptr(),
    };
    let attributes = OBJECT_ATTRIBUTES {
        Length: std::mem::size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: parent.as_raw_handle(),
        ObjectName: &unicode,
        Attributes: win::OBJ_CASE_INSENSITIVE | win::OBJ_DONT_REPARSE,
        ..Default::default()
    };
    let mut handle = null_mut();
    let mut status_block = IO_STATUS_BLOCK::default();
    let status = unsafe {
        nt::NtCreateFile(
            &mut handle,
            access | fs::SYNCHRONIZE | fs::FILE_READ_ATTRIBUTES,
            &attributes,
            &mut status_block,
            null(),
            fs::FILE_ATTRIBUTE_NORMAL,
            fs::FILE_SHARE_READ | fs::FILE_SHARE_WRITE | fs::FILE_SHARE_DELETE,
            nt::FILE_OPEN,
            nt::FILE_SYNCHRONOUS_IO_NONALERT | nt::FILE_OPEN_REPARSE_POINT | kind,
            null(),
            0,
        )
    };
    if status < 0 {
        if status == win::STATUS_FILE_IS_A_DIRECTORY {
            return Err(io::Error::new(
                io::ErrorKind::IsADirectory,
                "is a directory",
            ));
        }
        return Err(io::Error::from_raw_os_error(
            unsafe { win::RtlNtStatusToDosError(status) } as i32,
        ));
    }
    let file = unsafe { File::from_raw_handle(handle) };
    if unsafe { fs::GetFileType(file.as_raw_handle()) } != fs::FILE_TYPE_DISK
        || file.metadata()?.file_attributes() & fs::FILE_ATTRIBUTE_REPARSE_POINT != 0
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "not a disk entry",
        ));
    }
    Ok(file)
}

pub fn read_entry_from_dir(root: &std::path::Path, relative: &str) -> Result<String, String> {
    let Some(parts) = entry::parts(relative) else {
        return Err(format!(
            "--entry {relative} isn't a plain path inside the plugin's folder"
        ));
    };
    let read_dir = fs::FILE_LIST_DIRECTORY | fs::FILE_TRAVERSE | fs::FILE_READ_ATTRIBUTES;
    let mut directory = OpenOptions::new()
        .access_mode(read_dir)
        .share_mode(fs::FILE_SHARE_READ | fs::FILE_SHARE_WRITE | fs::FILE_SHARE_DELETE)
        .custom_flags(fs::FILE_FLAG_BACKUP_SEMANTICS)
        .open(root)
        .map_err(|_| "the plugin's folder can't be opened".to_owned())?;
    for part in &parts[..parts.len() - 1] {
        directory = open_relative(&directory, part, read_dir, nt::FILE_DIRECTORY_FILE)
            .map_err(|_| format!("{relative} isn't inside the plugin's folder"))?;
    }
    let mut file = open_relative(
        &directory,
        parts[parts.len() - 1],
        fs::FILE_GENERIC_READ,
        nt::FILE_NON_DIRECTORY_FILE,
    )
    .map_err(|err| {
        if err.kind() == io::ErrorKind::IsADirectory
            || err.raw_os_error() == Some(win::ERROR_DIRECTORY as i32)
        {
            format!("{relative} isn't a file")
        } else {
            format!("{relative} wasn't found, or is a link")
        }
    })?;
    drop(directory);
    let meta = file
        .metadata()
        .map_err(|_| format!("{relative} isn't a file"))?;
    if !meta.is_file() {
        return Err(format!("{relative} isn't a file"));
    }
    if meta.len() > entry::LIMIT as u64 {
        return Err(format!("{relative} is over 16 MB"));
    }
    let mut data = Vec::with_capacity(meta.len() as usize);
    (&mut file)
        .take(entry::LIMIT as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|_| format!("{relative} couldn't be read"))?;
    if data.len() > entry::LIMIT {
        return Err(format!("{relative} is over 16 MB"));
    }
    String::from_utf8(data).map_err(|_| format!("{relative} isn't UTF-8 text"))
}

pub fn read_entry(relative: &str) -> Result<String, String> {
    let cwd =
        std::env::current_dir().map_err(|_| "the plugin's folder can't be opened".to_owned())?;
    read_entry_from_dir(&cwd, relative)
}

pub mod stderr_io {
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::OnceLock;
    use windows_sys::Win32::Foundation::{
        CloseHandle, DuplicateHandle, DUPLICATE_SAME_ACCESS, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{GetFileType, WriteFile, FILE_TYPE_PIPE};
    use windows_sys::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE};
    use windows_sys::Win32::System::Pipes::{
        SetNamedPipeHandleState, PIPE_NOWAIT, PIPE_READMODE_BYTE,
    };
    use windows_sys::Win32::System::Threading::{
        CreateThread, GetCurrentProcess, WaitForSingleObject, STACK_SIZE_PARAM_IS_A_RESERVATION,
    };

    pub fn make_nonblocking() -> bool {
        false
    }

    pub fn write_all(mut bytes: &[u8], _wait: bool) {
        let handle = unsafe { GetStdHandle(STD_ERROR_HANDLE) };
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return;
        }
        while !bytes.is_empty() {
            let mut written = 0u32;
            let chunk = bytes.len().min(u32::MAX as usize) as u32;
            if unsafe { WriteFile(handle, bytes.as_ptr(), chunk, &mut written, null_mut()) } == 0
                || written == 0
            {
                return;
            }
            bytes = &bytes[written as usize..];
        }
    }

    struct LastWords {
        handle: usize,
        message: &'static str,
    }

    static LAST_WORDS: OnceLock<LastWords> = OnceLock::new();
    static LAST_WORDS_CLAIMED: AtomicBool = AtomicBool::new(false);
    const LAST_WORDS_WAIT_MS: u32 = 200;

    pub fn last_words(message: &'static str) {
        let handle = unsafe { GetStdHandle(STD_ERROR_HANDLE) };
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return;
        }
        last_words_on(handle, message);
    }

    pub(crate) fn last_words_on(handle: HANDLE, message: &'static str) {
        if LAST_WORDS_CLAIMED.swap(true, Ordering::AcqRel) {
            return;
        }
        let process = unsafe { GetCurrentProcess() };
        let mut owned: HANDLE = null_mut();
        if unsafe {
            DuplicateHandle(
                process,
                handle,
                process,
                &mut owned,
                0,
                0,
                DUPLICATE_SAME_ACCESS,
            )
        } == 0
        {
            return;
        }
        let words = LastWords {
            handle: owned as usize,
            message,
        };
        if LAST_WORDS.set(words).is_err() {
            unsafe { CloseHandle(owned) };
            return;
        }
        let speaker = unsafe {
            CreateThread(
                null(),
                64 << 10,
                Some(speak),
                null(),
                STACK_SIZE_PARAM_IS_A_RESERVATION,
                null_mut(),
            )
        };
        if speaker.is_null() {
            unsafe { CloseHandle(owned) };
            return;
        }
        unsafe {
            WaitForSingleObject(speaker, LAST_WORDS_WAIT_MS);
            CloseHandle(speaker);
        }
    }

    unsafe extern "system" fn speak(_: *mut c_void) -> u32 {
        let Some(words) = LAST_WORDS.get() else {
            return 0;
        };
        let handle = words.handle as HANDLE;
        speak_to(handle, words.message.as_bytes());
        unsafe { CloseHandle(handle) };
        0
    }

    fn speak_to(handle: HANDLE, message: &[u8]) {
        if unsafe { GetFileType(handle) } == FILE_TYPE_PIPE {
            let mode = PIPE_READMODE_BYTE | PIPE_NOWAIT;
            if unsafe { SetNamedPipeHandleState(handle, &mode, null(), null()) } == 0 {
                return;
            }
        }
        for part in [crate::stderr::LAST_WORDS_PREFIX, message, b"\n"] {
            let mut written = 0u32;
            let length = part.len().min(u32::MAX as usize) as u32;
            if unsafe { WriteFile(handle, part.as_ptr(), length, &mut written, null_mut()) } == 0 {
                return;
            }
        }
    }
}

#[cfg(test)]
pub fn test_pair() -> (RawHandle, RawHandle) {
    use std::sync::atomic::AtomicU64;
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE, PIPE_WAIT,
    };
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let name: Vec<u16> = format!("\\\\.\\pipe\\ardia-host-test-{}-{id}\0", std::process::id())
        .encode_utf16()
        .collect();
    let server = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            fs::PIPE_ACCESS_DUPLEX | fs::FILE_FLAG_OVERLAPPED | fs::FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
            1,
            64 << 10,
            64 << 10,
            0,
            null(),
        )
    };
    assert_ne!(server, win::INVALID_HANDLE_VALUE);
    let event = unsafe { CreateEventW(null(), 1, 0, null()) };
    assert!(!event.is_null());
    let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
    ov.hEvent = event;
    let connected = unsafe { ConnectNamedPipe(server, &mut ov) };
    let pending = connected == 0 && unsafe { win::GetLastError() } == win::ERROR_IO_PENDING;
    let client = unsafe {
        fs::CreateFileW(
            name.as_ptr(),
            fs::FILE_GENERIC_READ | fs::FILE_GENERIC_WRITE,
            0,
            null(),
            fs::OPEN_EXISTING,
            fs::FILE_FLAG_OVERLAPPED,
            null_mut(),
        )
    };
    assert_ne!(client, win::INVALID_HANDLE_VALUE);
    if pending {
        let mut ignored = 0u32;
        assert_ne!(
            unsafe { GetOverlappedResult(server, &ov, &mut ignored, 1) },
            0
        );
    }
    unsafe { win::CloseHandle(event) };
    (server as RawHandle, client as RawHandle)
}

#[cfg(test)]
pub fn test_write_all(handle: RawHandle, mut bytes: &[u8]) {
    let event = unsafe { CreateEventW(null(), 1, 0, null()) };
    assert!(!event.is_null());
    let h = handle as win::HANDLE;
    while !bytes.is_empty() {
        let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
        ov.hEvent = event;
        unsafe { ResetEvent(event) };
        let chunk = bytes.len().min(64 << 10) as u32;
        let ok = unsafe { fs::WriteFile(h, bytes.as_ptr(), chunk, null_mut(), &mut ov) };
        let mut written = 0u32;
        if ok != 0 {
            assert_ne!(unsafe { GetOverlappedResult(h, &ov, &mut written, 0) }, 0);
        } else {
            assert_eq!(unsafe { win::GetLastError() }, win::ERROR_IO_PENDING);
            assert_ne!(unsafe { GetOverlappedResult(h, &ov, &mut written, 1) }, 0);
        }
        assert!(written > 0);
        bytes = &bytes[written as usize..];
    }
    unsafe { win::CloseHandle(event) };
}

#[cfg(test)]
mod tests {
    use super::*;

    static WAKE_TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn last_words_return_while_another_thread_is_stuck_writing_the_log() {
        use std::io::Write;
        use std::os::windows::io::AsRawHandle;
        let (reader, mut writer) = std::io::pipe().unwrap();
        let speaker = writer.try_clone().unwrap();
        let (writing, stuck) = std::sync::mpsc::channel();
        let flooding = std::thread::spawn(move || {
            let _ = writing.send(());
            let _ = writer.write_all(&vec![b'x'; 4 << 20]);
        });
        stuck.recv().unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let (spoke, returned) = std::sync::mpsc::channel();
        let speaking = std::thread::spawn(move || {
            let started = std::time::Instant::now();
            stderr_io::last_words_on(speaker.as_raw_handle() as win::HANDLE, "over its limit");
            drop(speaker);
            let _ = spoke.send(started.elapsed());
        });
        let took = returned.recv_timeout(Duration::from_secs(2));
        drop(reader);
        flooding.join().unwrap();
        speaking.join().unwrap();
        assert!(
            took.is_ok(),
            "the last words were still waiting behind a stuck log write after 2 s"
        );
    }

    #[test]
    fn usable_size_handles_null() {
        assert_eq!(unsafe { usable_size(null_mut()) }, 0);
    }

    #[test]
    fn wake_install_and_drop_unregisters_handler() {
        let _guard = WAKE_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let wake = Wake::install().unwrap();
        assert_ne!(
            *WAKE_LOCK
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
            0
        );
        drop(wake);
        assert_eq!(
            *WAKE_LOCK
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
            0
        );
    }

    #[test]
    fn wait_reports_writable_for_completed_overlapped_write_with_queued_input() {
        let _guard = WAKE_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let (left, right) = test_pair();
        let mut transport = Transport::new(left);
        transport.open().unwrap();
        let wake = Wake::install().unwrap();
        let writer = transport.writer.as_mut().unwrap();
        writer.active = true;
        unsafe { SetEvent(writer.event) };
        test_write_all(right, b"hi\n");
        let ready = transport.wait(&wake, true, Some(Duration::from_millis(50)));
        assert!(ready.readable);
        assert!(ready.writable);
        transport.writer.as_mut().unwrap().active = false;
        drop(transport);
        close_handle(left);
        close_handle(right);
    }
}
