mod crash_note;
mod ledger;

use crate::main_thread_marker;
use core_foundation::base::CFRelease;
use core_foundation_sys::base::kCFAllocatorDefault;
use core_foundation_sys::runloop::{
    CFRunLoopActivity, CFRunLoopAddObserver, CFRunLoopGetMain, CFRunLoopObserverCreate,
    CFRunLoopObserverRef, kCFRunLoopAfterWaiting, kCFRunLoopCommonModes, kCFRunLoopEntry,
};
use ledger::Ledger;
pub use ledger::Writer;
use objc2::rc::Retained;
use objc2_app_kit::{NSView, NSWindow};
use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    ptr,
    sync::atomic::{AtomicU64, Ordering},
};

type BurstObserver = fn(Writer);

static TURN: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static LEDGER: RefCell<Ledger> = RefCell::new(Ledger::default());
    static BURST_OBSERVER: Cell<Option<BurstObserver>> = const { Cell::new(None) };
    static WATCHING_TURNS: Cell<Option<bool>> = const { Cell::new(None) };
}

pub fn observe_layout_write_bursts(observer: Option<BurstObserver>) {
    BURST_OBSERVER.set(observer);
}

pub(super) fn record_in_view(writer: Writer, view: &NSView) {
    let window = view
        .window()
        .map_or(0, |window| Retained::as_ptr(&window) as usize);
    record(writer, window);
}

pub(super) fn record_in_window(writer: Writer, window: &NSWindow) {
    record(writer, ptr::from_ref(window) as usize);
}

fn record(writer: Writer, window: usize) {
    if main_thread_marker().is_none() || !watching_turns() {
        return;
    }
    let observer = BURST_OBSERVER.get();
    let turn = TURN.load(Ordering::Acquire);
    LEDGER.with(|ledger| {
        if let Ok(mut ledger) = ledger.try_borrow_mut() {
            ledger.note(turn, window, writer, observer);
        }
    });
}

extern "C" fn begin_turn(
    _observer: CFRunLoopObserverRef,
    _activity: CFRunLoopActivity,
    _info: *mut c_void,
) {
    TURN.fetch_add(1, Ordering::AcqRel);
    crash_note::clear();
}

fn watching_turns() -> bool {
    if let Some(watching) = WATCHING_TURNS.get() {
        return watching;
    }
    let watching = unsafe {
        let observer = CFRunLoopObserverCreate(
            kCFAllocatorDefault,
            kCFRunLoopEntry | kCFRunLoopAfterWaiting,
            1,
            0,
            begin_turn,
            ptr::null_mut(),
        );
        if observer.is_null() {
            false
        } else {
            CFRunLoopAddObserver(CFRunLoopGetMain(), observer, kCFRunLoopCommonModes);
            CFRelease(observer.cast());
            true
        }
    };
    WATCHING_TURNS.set(Some(watching));
    watching
}
