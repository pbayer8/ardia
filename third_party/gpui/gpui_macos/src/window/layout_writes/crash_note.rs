use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};

const NOTE_CAPACITY: usize = 128;

#[repr(C)]
struct CrashReporterAnnotations {
    version: u64,
    message: AtomicU64,
    signature_string: u64,
    backtrace: u64,
    message2: u64,
    thread: u64,
    dialog_mode: u64,
    abort_cause: u64,
}

#[used]
#[unsafe(link_section = "__DATA,__crash_info")]
static CRASH_INFO: CrashReporterAnnotations = CrashReporterAnnotations {
    version: 5,
    message: AtomicU64::new(0),
    signature_string: 0,
    backtrace: 0,
    message2: 0,
    thread: 0,
    dialog_mode: 0,
    abort_cause: 0,
};

static NOTE: [AtomicU8; NOTE_CAPACITY] = [const { AtomicU8::new(0) }; NOTE_CAPACITY];

pub(super) fn publish(line: &str) {
    CRASH_INFO.message.store(0, Ordering::Release);
    let bytes = line.as_bytes();
    let length = bytes.len().min(NOTE_CAPACITY - 1);
    for (slot, byte) in NOTE.iter().zip(&bytes[..length]) {
        slot.store(*byte, Ordering::Relaxed);
    }
    NOTE[length].store(0, Ordering::Relaxed);
    CRASH_INFO
        .message
        .store(NOTE.as_ptr() as usize as u64, Ordering::Release);
}

pub(super) fn clear() {
    CRASH_INFO.message.store(0, Ordering::Release);
}

#[cfg(test)]
pub(super) fn published() -> Option<String> {
    let address = CRASH_INFO.message.load(Ordering::Acquire);
    if address == 0 {
        return None;
    }
    let text = unsafe { std::ffi::CStr::from_ptr(address as usize as *const std::ffi::c_char) };
    Some(text.to_string_lossy().into_owned())
}

#[cfg(test)]
pub(super) static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_published_line_is_the_crash_reports_message_until_it_is_cleared() {
        let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(CRASH_INFO.version, 5);
        publish("ardia-layout-writes traffic=3 glass=40 effect=0 page=1");
        assert_eq!(
            published().as_deref(),
            Some("ardia-layout-writes traffic=3 glass=40 effect=0 page=1")
        );
        publish("ardia-layout-writes traffic=0 glass=0 effect=0 page=0");
        assert_eq!(
            published().as_deref(),
            Some("ardia-layout-writes traffic=0 glass=0 effect=0 page=0")
        );
        clear();
        assert_eq!(published(), None);
    }

    #[test]
    fn a_line_longer_than_the_note_is_cut_and_still_ends_in_nul() {
        let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        publish(&"x".repeat(NOTE_CAPACITY * 2));
        assert_eq!(published().map(|text| text.len()), Some(NOTE_CAPACITY - 1));
        clear();
    }
}
