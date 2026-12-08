use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering, fence};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::Thread;

use serde_json::{Map, Value, json};

use crate::record::{BUSY_SINCE_NS, HANG_EVENT_FLOOR_US};

pub const MAX_FRAMES: usize = 24;
pub const MAX_SAMPLES: usize = 3;
pub const RAW_FIELDS: [&str; 3] = ["freeze_frames", "freeze_images", "freeze_system_cache"];

const MARK_NS: u64 = HANG_EVENT_FLOOR_US * 1_000;
const GAP_NS: u64 = 100_000_000;
const SIGNATURE_FRAMES: usize = 3;
const ACTIVE_UNKNOWN: u8 = 0;
const ACTIVE_NO: u8 = 1;
const ACTIVE_YES: u8 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Image {
    Ardia,
    Chromium,
    System,
    Other,
}

impl Image {
    pub const fn name(self) -> &'static str {
        match self {
            Image::Ardia => "Ardia",
            Image::Chromium => "Chromium Framework",
            Image::System => "system",
            Image::Other => "other",
        }
    }

    const fn is_own(self) -> bool {
        matches!(self, Image::Ardia | Image::Chromium)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    pub image: Image,
    pub offset: u64,
}

const NO_FRAME: Frame = Frame {
    image: Image::Other,
    offset: 0,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stack {
    len: u8,
    frames: [Frame; MAX_FRAMES],
}

impl Stack {
    pub const EMPTY: Stack = Stack {
        len: 0,
        frames: [NO_FRAME; MAX_FRAMES],
    };

    #[cfg(test)]
    pub(crate) fn from_frames(frames: &[Frame]) -> Self {
        let mut stack = Self::EMPTY;
        for frame in frames.iter().take(MAX_FRAMES) {
            stack.frames[usize::from(stack.len)] = *frame;
            stack.len += 1;
        }
        stack
    }

    pub fn frames(&self) -> &[Frame] {
        &self.frames[..usize::from(self.len)]
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl Default for Stack {
    fn default() -> Self {
        Self::EMPTY
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range {
    pub low: u64,
    pub high: u64,
    pub uuid: [u8; 16],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Images {
    pub ardia: Option<Range>,
    pub chromium: Option<Range>,
    pub system: Option<Range>,
}

impl Images {
    const NONE: Images = Images {
        ardia: None,
        chromium: None,
        system: None,
    };

    fn range(&self, image: Image) -> Option<Range> {
        match image {
            Image::Ardia => self.ardia,
            Image::Chromium => self.chromium,
            Image::System => self.system,
            Image::Other => None,
        }
    }

    pub fn resolve(&self, address: u64) -> Frame {
        [Image::Ardia, Image::Chromium, Image::System]
            .into_iter()
            .find_map(|image| {
                let range = self.range(image)?;
                (address >= range.low && address < range.high).then(|| Frame {
                    image,
                    offset: address - range.low,
                })
            })
            .unwrap_or(NO_FRAME)
    }
}

static IMAGES: Mutex<Images> = Mutex::new(Images::NONE);

pub(crate) fn set_images(images: Images) {
    *IMAGES.lock().unwrap_or_else(PoisonError::into_inner) = images;
}

fn images() -> Images {
    *IMAGES.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone, Copy)]
pub(crate) struct RawStack {
    at_ns: u64,
    len: usize,
    addresses: [u64; MAX_FRAMES],
}

impl RawStack {
    pub(crate) const EMPTY: RawStack = RawStack {
        at_ns: 0,
        len: 0,
        addresses: [0; MAX_FRAMES],
    };

    pub(crate) fn push(&mut self, address: u64) -> bool {
        match self.addresses.get_mut(self.len) {
            Some(slot) => {
                *slot = address;
                self.len += 1;
                true
            }
            None => false,
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.len
    }

    fn resolved(&self, images: &Images) -> Stack {
        let mut stack = Stack::EMPTY;
        for address in &self.addresses[..self.len] {
            stack.frames[usize::from(stack.len)] = images.resolve(*address);
            stack.len += 1;
        }
        stack
    }
}

const ADDRESS_MASK: u64 = 0x0000_7fff_ffff_ffff;
const FRAME_ALIGN: usize = 16;

pub(crate) struct Registers {
    pub pc: u64,
    pub lr: u64,
    pub fp: usize,
}

pub(crate) fn walk(
    registers: &Registers,
    stack: std::ops::Range<usize>,
    read: impl Fn(usize) -> Option<[u64; 2]>,
    out: &mut RawStack,
) {
    let pc = registers.pc & ADDRESS_MASK;
    let lr = registers.lr & ADDRESS_MASK;
    for address in [pc, lr] {
        if address != 0 {
            out.push(address);
        }
    }
    let last = stack.end.saturating_sub(FRAME_ALIGN);
    let mut frame = registers.fp;
    while out.len() < MAX_FRAMES {
        if !frame.is_multiple_of(FRAME_ALIGN) || frame < stack.start || frame > last {
            break;
        }
        let Some([next, returns_to]) = read(frame) else {
            break;
        };
        let returns_to = returns_to & ADDRESS_MASK;
        if returns_to == 0 {
            break;
        }
        if !(lr != 0 && out.len() == 2 && returns_to == lr) {
            out.push(returns_to);
        }
        let next = next as usize;
        if next <= frame {
            break;
        }
        frame = next;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Taken {
    Stack,
    Missed,
    Declined,
}

pub(crate) trait Sampler {
    fn take(&mut self, out: &mut RawStack) -> Taken;
}

struct Pending {
    since_ns: u64,
    active: Option<bool>,
    attempts: u8,
    taken: u8,
    last_ns: u64,
    stacks: [RawStack; MAX_SAMPLES],
}

impl Pending {
    const EMPTY: Pending = Pending {
        since_ns: 0,
        active: None,
        attempts: 0,
        taken: 0,
        last_ns: 0,
        stacks: [RawStack::EMPTY; MAX_SAMPLES],
    };

    fn at_mark(since_ns: u64) -> Self {
        Pending {
            since_ns,
            active: app_active(),
            ..Self::EMPTY
        }
    }
}

static PENDING: Mutex<Pending> = Mutex::new(Pending::EMPTY);
static APP_ACTIVE: AtomicU8 = AtomicU8::new(ACTIVE_UNKNOWN);
static SAMPLING: AtomicBool = AtomicBool::new(false);
static ARMED: AtomicBool = AtomicBool::new(false);
static WATCHDOG: OnceLock<Thread> = OnceLock::new();

fn pending() -> MutexGuard<'static, Pending> {
    PENDING.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn set_app_active(active: bool) {
    APP_ACTIVE.store(
        if active { ACTIVE_YES } else { ACTIVE_NO },
        Ordering::Relaxed,
    );
}

fn app_active() -> Option<bool> {
    match APP_ACTIVE.load(Ordering::Relaxed) {
        ACTIVE_YES => Some(true),
        ACTIVE_NO => Some(false),
        _ => None,
    }
}

pub(crate) fn begin_watching(watchdog: Thread) {
    let _ = WATCHDOG.set(watchdog);
    SAMPLING.store(true, Ordering::Release);
}

#[inline]
pub(crate) fn busy_began() {
    fence(Ordering::SeqCst);
    if !ARMED.load(Ordering::SeqCst)
        && !ARMED.swap(true, Ordering::SeqCst)
        && let Some(watchdog) = WATCHDOG.get()
    {
        watchdog.unpark();
    }
}

pub(crate) fn disarm(done: u64) -> bool {
    ARMED.store(false, Ordering::SeqCst);
    fence(Ordering::SeqCst);
    let since = BUSY_SINCE_NS.load(Ordering::SeqCst);
    let begun = since != 0 && since != done;
    if begun {
        ARMED.store(true, Ordering::SeqCst);
    }
    begun
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Wait {
    Until(u64),
    Idle(u64),
}

pub(crate) fn turn(now_ns: u64, sampler: &mut impl Sampler) -> Wait {
    let since = BUSY_SINCE_NS.load(Ordering::SeqCst);
    if since == 0 {
        return Wait::Idle(0);
    }
    let mark = since.saturating_add(MARK_NS);
    if now_ns < mark {
        return Wait::Until(mark);
    }
    let due = {
        let mut pending = pending();
        if pending.since_ns != since {
            *pending = Pending::at_mark(since);
        }
        if usize::from(pending.attempts) >= MAX_SAMPLES {
            return Wait::Idle(since);
        }
        if pending.attempts == 0 {
            mark
        } else {
            pending.last_ns.saturating_add(GAP_NS)
        }
    };
    if now_ns < due {
        return Wait::Until(due);
    }
    let mut stack = RawStack::EMPTY;
    let taken = sampler.take(&mut stack);
    let mut pending = pending();
    if pending.since_ns != since || BUSY_SINCE_NS.load(Ordering::SeqCst) != since {
        return Wait::Until(now_ns);
    }
    match taken {
        Taken::Declined => pending.attempts = MAX_SAMPLES as u8,
        Taken::Missed => pending.attempts += 1,
        Taken::Stack => {
            pending.attempts += 1;
            stack.at_ns = now_ns;
            let slot = usize::from(pending.taken);
            if let Some(kept) = pending.stacks.get_mut(slot) {
                *kept = stack;
                pending.taken += 1;
            }
        }
    }
    pending.last_ns = now_ns;
    if usize::from(pending.attempts) >= MAX_SAMPLES {
        Wait::Idle(since)
    } else {
        Wait::Until(now_ns.saturating_add(GAP_NS))
    }
}

pub(crate) struct Captured {
    pub app_active: Option<bool>,
    pub samples: Option<u8>,
    pub stack: Stack,
}

pub(crate) fn take(at_ns: u64) -> Captured {
    let sampling = SAMPLING.load(Ordering::Acquire);
    let busy = BUSY_SINCE_NS.load(Ordering::SeqCst);
    let images = images();
    let mut pending = pending();
    let ours = pending.since_ns != 0 && (pending.since_ns == at_ns || pending.since_ns == busy);
    let kept = usize::from(pending.taken);
    let mut matched = pending.stacks[..kept]
        .iter()
        .filter(|stack| ours && stack.at_ns >= at_ns);
    let first = matched.next().copied();
    let samples = u8::from(first.is_some()) + u8::try_from(matched.count()).unwrap_or(u8::MAX);
    let at_mark = ours.then_some(pending.active).flatten();
    let active = at_mark.or_else(app_active);
    if pending.since_ns == at_ns {
        *pending = Pending::EMPTY;
    }
    Captured {
        app_active: active,
        samples: sampling.then_some(samples),
        stack: first.map_or(Stack::EMPTY, |raw| raw.resolved(&images)),
    }
}

fn fnv1a(text: &str) -> u32 {
    text.bytes().fold(0x811c_9dc5_u32, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    })
}

fn uuid_text(bytes: &[u8; 16]) -> String {
    let mut text = String::with_capacity(36);
    for (index, byte) in bytes.iter().enumerate() {
        if matches!(index, 4 | 6 | 8 | 10) {
            text.push('-');
        }
        let _ = write!(text, "{byte:02x}");
    }
    text
}

fn build_of(images: &Images, image: Image) -> String {
    images
        .range(image)
        .map(|range| uuid_text(&range.uuid))
        .unwrap_or_default()
}

pub fn signature(thread: &str, stack: &Stack, images: &Images) -> String {
    let own: Vec<String> = stack
        .frames()
        .iter()
        .filter(|frame| frame.image.is_own())
        .take(SIGNATURE_FRAMES)
        .map(|frame| {
            format!(
                "{}@{}+{:x}",
                frame.image.name(),
                build_of(images, frame.image),
                frame.offset
            )
        })
        .collect();
    if own.is_empty() {
        format!("none_{thread}")
    } else {
        format!("sig_{:08x}", fnv1a(&format!("{thread}|{}", own.join("|"))))
    }
}

fn frames_json(stack: &Stack) -> Value {
    Value::Array(
        stack
            .frames()
            .iter()
            .rev()
            .map(|frame| {
                let name = frame.image.name();
                let offset = format!("0x{:x}", frame.offset);
                json!({
                    "platform": "custom",
                    "lang": "native",
                    "function": format!("{name} + {offset}"),
                    "module": name,
                    "filename": name,
                    "lineno": Value::Null,
                    "colno": Value::Null,
                    "resolved": false,
                    "in_app": frame.image.is_own(),
                    "image_offset": offset,
                })
            })
            .collect(),
    )
}

fn images_json(stack: &Stack, images: &Images) -> Value {
    Value::Array(
        [Image::Ardia, Image::Chromium]
            .into_iter()
            .filter(|image| stack.frames().iter().any(|frame| frame.image == *image))
            .filter_map(|image| {
                let range = images.range(image)?;
                Some(json!({"name": image.name(), "uuid": uuid_text(&range.uuid)}))
            })
            .collect(),
    )
}

pub(crate) fn describe(
    app_active: Option<bool>,
    samples: Option<u8>,
    stack: &Stack,
    fields: &mut Map<String, Value>,
) {
    if let Some(active) = app_active {
        fields.insert("app_active".into(), active.into());
    }
    let Some(samples) = samples else {
        return;
    };
    fields.insert("samples".into(), samples.into());
    if stack.is_empty() {
        return;
    }
    let images = images();
    fields.insert("signature".into(), signature("main", stack, &images).into());
    fields.insert("freeze_frames".into(), frames_json(stack));
    fields.insert("freeze_images".into(), images_json(stack, &images));
    let in_system = stack
        .frames()
        .iter()
        .any(|frame| frame.image == Image::System);
    fields.insert(
        "freeze_system_cache".into(),
        match images.system {
            Some(range) if in_system => uuid_text(&range.uuid).into(),
            _ => Value::Null,
        },
    );
}

#[cfg(test)]
pub(crate) fn reset_for_tests() {
    *pending() = Pending::EMPTY;
    APP_ACTIVE.store(ACTIVE_UNKNOWN, Ordering::Relaxed);
    SAMPLING.store(false, Ordering::Release);
    ARMED.store(false, Ordering::SeqCst);
    set_images(Images::NONE);
}

#[cfg(test)]
pub(crate) fn sampling_for_tests(on: bool) {
    SAMPLING.store(on, Ordering::Release);
}

#[cfg(test)]
pub(crate) fn armed_for_tests() -> bool {
    ARMED.load(Ordering::SeqCst)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::{self, now_ns};
    use crate::tests::GLOBALS;

    const MS: u64 = 1_000_000;
    const ARDIA_UUID: [u8; 16] = [
        0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff,
        0x00,
    ];
    const CACHE_UUID: [u8; 16] = [0xab; 16];

    struct Fake {
        replies: Vec<Taken>,
        addresses: Vec<u64>,
        calls: usize,
    }

    impl Fake {
        fn with(addresses: &[u64]) -> Self {
            Fake {
                replies: Vec::new(),
                addresses: addresses.to_vec(),
                calls: 0,
            }
        }
    }

    impl Sampler for Fake {
        fn take(&mut self, out: &mut RawStack) -> Taken {
            let reply = self
                .replies
                .get(self.calls)
                .copied()
                .unwrap_or(Taken::Stack);
            self.calls += 1;
            if reply == Taken::Stack {
                for address in &self.addresses {
                    out.push(*address);
                }
            }
            reply
        }
    }

    fn setup() -> MutexGuard<'static, ()> {
        let guard = GLOBALS.lock().unwrap_or_else(|e| e.into_inner());
        record::reset_for_tests();
        set_images(Images {
            ardia: Some(Range {
                low: 0x1000,
                high: 0x9000,
                uuid: ARDIA_UUID,
            }),
            chromium: Some(Range {
                low: 0x10_0000,
                high: 0x20_0000,
                uuid: [0x0c; 16],
            }),
            system: Some(Range {
                low: 0x100_0000,
                high: 0x200_0000,
                uuid: CACHE_UUID,
            }),
        });
        guard
    }

    fn began() -> u64 {
        let since = now_ns();
        record::main_busy_began(since);
        since
    }

    fn only_hang() -> crate::Hang {
        let hangs = crate::recent_hangs();
        assert_eq!(hangs.len(), 1);
        hangs[0]
    }

    fn stack_of(records: &[(usize, [u64; 2])]) -> impl Fn(usize) -> Option<[u64; 2]> {
        let records = records.to_vec();
        move |at| {
            records
                .iter()
                .find(|(address, _)| *address == at)
                .map(|(_, record)| *record)
        }
    }

    fn walked(registers: &Registers, records: &[(usize, [u64; 2])]) -> Vec<u64> {
        let mut out = RawStack::EMPTY;
        walk(registers, 0x7000..0x8000, stack_of(records), &mut out);
        out.addresses[..out.len].to_vec()
    }

    #[test]
    fn the_walk_reports_pc_and_lr_then_each_frames_return_address() {
        let registers = Registers {
            pc: 0xa1,
            lr: 0xb2,
            fp: 0x7100,
        };
        let records = [
            (0x7100, [0x7200, 0xb2]),
            (0x7200, [0x7300, 0xc3]),
            (0x7300, [0x7400, 0xd4]),
            (0x7400, [0, 0]),
        ];
        assert_eq!(walked(&registers, &records), [0xa1, 0xb2, 0xc3, 0xd4]);
    }

    #[test]
    fn a_leaf_function_before_its_prologue_keeps_the_callers_frame() {
        let registers = Registers {
            pc: 0xa1,
            lr: 0xb2,
            fp: 0x7100,
        };
        let records = [(0x7100, [0x7200, 0xc3]), (0x7200, [0, 0])];
        assert_eq!(walked(&registers, &records), [0xa1, 0xb2, 0xc3]);
    }

    #[test]
    fn without_a_link_register_every_frame_record_counts() {
        let registers = Registers {
            pc: 0xa1,
            lr: 0,
            fp: 0x7100,
        };
        let records = [(0x7100, [0x7200, 0xb2]), (0x7200, [0x7300, 0xc3])];
        assert_eq!(walked(&registers, &records), [0xa1, 0xb2, 0xc3]);
    }

    #[test]
    fn the_walk_stops_at_a_bad_frame_pointer() {
        let live = |fp| Registers {
            pc: 0xa1,
            lr: 0,
            fp,
        };
        let record = [(0x7100, [0x7200, 0xb2]), (0x7200, [0x7300, 0xc3])];
        for fp in [0x7101, 0x6ff0, 0x7ff8, 0x8000, 0] {
            assert_eq!(walked(&live(fp), &record), [0xa1], "{fp:#x}");
        }
        let unreadable = [(0x7100, [0x7200, 0xb2])];
        assert_eq!(walked(&live(0x7100), &unreadable), [0xa1, 0xb2]);
    }

    #[test]
    fn a_frame_pointer_that_does_not_climb_ends_the_walk() {
        let registers = Registers {
            pc: 0xa1,
            lr: 0,
            fp: 0x7100,
        };
        let cycle = [(0x7100, [0x7100, 0xb2])];
        assert_eq!(walked(&registers, &cycle), [0xa1, 0xb2]);
        let down = [(0x7200, [0x7100, 0xb2]), (0x7100, [0x7200, 0xc3])];
        let registers = Registers {
            fp: 0x7200,
            ..registers
        };
        assert_eq!(walked(&registers, &down), [0xa1, 0xb2]);
    }

    #[test]
    fn the_walk_keeps_at_most_24_frames_and_strips_pointer_authentication() {
        let records: Vec<(usize, [u64; 2])> = (0..40)
            .map(|index| {
                let at = 0x7100 + index * 0x20;
                (
                    at,
                    [
                        (at + 0x20) as u64,
                        0xffff_8000_0000_0000 | (0x100 + index as u64),
                    ],
                )
            })
            .collect();
        let registers = Registers {
            pc: 0xdead_0000_0000_00a1,
            lr: 0,
            fp: 0x7100,
        };
        let mut out = RawStack::EMPTY;
        walk(&registers, 0x7000..0x9000, stack_of(&records), &mut out);
        assert_eq!(out.len(), MAX_FRAMES);
        assert_eq!(out.addresses[0], 0xa1);
        assert_eq!(out.addresses[1], 0x100);
        assert_eq!(out.addresses[MAX_FRAMES - 1], 0x100 + 22);
    }

    #[test]
    fn fnv1a_matches_the_published_vectors() {
        assert_eq!(fnv1a(""), 0x811c_9dc5);
        assert_eq!(fnv1a("a"), 0xe40c_292c);
        assert_eq!(fnv1a("foobar"), 0xbf9c_f968);
    }

    #[test]
    fn a_stretch_is_sampled_at_400_ms_then_every_100_ms_up_to_three_times() {
        let _guard = setup();
        sampling_for_tests(true);
        let since = began();
        let mark = since + 400 * MS;
        let mut fake = Fake::with(&[0x1100, 0x1200]);
        assert_eq!(turn(since + 399 * MS, &mut fake), Wait::Until(mark));
        assert_eq!(fake.calls, 0);
        assert_eq!(turn(mark, &mut fake), Wait::Until(mark + 100 * MS));
        assert_eq!(
            turn(mark + 50 * MS, &mut fake),
            Wait::Until(mark + 100 * MS)
        );
        assert_eq!(fake.calls, 1);
        assert_eq!(
            turn(mark + 100 * MS, &mut fake),
            Wait::Until(mark + 200 * MS)
        );
        assert_eq!(turn(mark + 200 * MS, &mut fake), Wait::Idle(since));
        assert_eq!(turn(mark + 300 * MS, &mut fake), Wait::Idle(since));
        assert_eq!(fake.calls, MAX_SAMPLES);
        record::main_busy_ended(since + 700 * MS);
        let hang = only_hang();
        assert_eq!(hang.samples, Some(3));
        assert_eq!(
            hang.stack.frames(),
            [
                Frame {
                    image: Image::Ardia,
                    offset: 0x100
                },
                Frame {
                    image: Image::Ardia,
                    offset: 0x200
                },
            ]
        );
    }

    #[test]
    fn an_idle_main_thread_is_never_sampled() {
        let _guard = setup();
        let mut fake = Fake::with(&[0x1100]);
        assert_eq!(turn(now_ns() + 10_000 * MS, &mut fake), Wait::Idle(0));
        assert_eq!(fake.calls, 0);
    }

    #[test]
    fn a_600_ms_stretch_while_inactive_reports_app_active_false() {
        let _guard = setup();
        sampling_for_tests(true);
        set_app_active(true);
        let since = began();
        let mark = since + 400 * MS;
        set_app_active(false);
        let mut fake = Fake::with(&[0x1100]);
        turn(mark, &mut fake);
        set_app_active(true);
        record::main_busy_ended(since + 600 * MS);
        let hang = only_hang();
        assert_eq!(hang.app_active, Some(false));
        let event = crate::report::freeze_event(&hang, std::time::Duration::from_secs(60));
        assert_eq!(event["app_active"], Value::Bool(false));
    }

    #[test]
    fn the_activity_at_the_400_ms_mark_wins_over_what_changed_after_it() {
        let _guard = setup();
        sampling_for_tests(true);
        set_app_active(false);
        let since = began();
        let mut fake = Fake::with(&[0x1100]);
        set_app_active(true);
        turn(since + 400 * MS, &mut fake);
        set_app_active(false);
        record::main_busy_ended(since + 900 * MS);
        assert_eq!(only_hang().app_active, Some(true));
    }

    #[test]
    fn a_freeze_the_watchdog_never_saw_reports_the_current_activity() {
        let _guard = setup();
        sampling_for_tests(true);
        set_app_active(true);
        let since = began();
        record::main_busy_ended(since + 500 * MS);
        let hang = only_hang();
        assert_eq!((hang.app_active, hang.samples), (Some(true), Some(0)));
        assert!(hang.stack.is_empty());
    }

    #[test]
    fn without_a_watchdog_or_activity_nothing_is_added_to_the_event() {
        let _guard = setup();
        let since = began();
        record::main_busy_ended(since + 500 * MS);
        let hang = only_hang();
        assert_eq!((hang.app_active, hang.samples), (None, None));
        let event = crate::report::freeze_event(&hang, std::time::Duration::from_secs(60));
        for key in ["app_active", "samples", "signature", "freeze_frames"] {
            assert!(event.get(key).is_none(), "{key}");
        }
    }

    #[test]
    fn a_hang_with_sampled_own_frames_gets_a_sig_signature_and_its_frames() {
        let _guard = setup();
        sampling_for_tests(true);
        let since = began();
        let mut fake = Fake::with(&[0x1100, 0x10_0200, 0x100_0300, 0x5, 0x1400]);
        turn(since + 400 * MS, &mut fake);
        record::main_busy_ended(since + 650 * MS);
        let hang = only_hang();
        let event = crate::report::freeze_event(&hang, std::time::Duration::from_secs(60));
        let expected = format!(
            "sig_{:08x}",
            fnv1a(
                "main|Ardia@11223344-5566-7788-99aa-bbccddeeff00+100|Chromium Framework@0c0c0c0c-0c0c-0c0c-0c0c-0c0c0c0c0c0c+200|Ardia@11223344-5566-7788-99aa-bbccddeeff00+400"
            )
        );
        assert_eq!(event["signature"], Value::String(expected));
        assert_eq!(event["samples"], 1);
        let frames = event["freeze_frames"].as_array().expect("frames");
        let modules: Vec<_> = frames
            .iter()
            .map(|frame| frame["module"].as_str().unwrap_or_default())
            .collect();
        assert_eq!(
            modules,
            ["Ardia", "other", "system", "Chromium Framework", "Ardia"]
        );
        assert_eq!(frames[4]["image_offset"], "0x100");
        assert_eq!(frames[4]["in_app"], true);
        assert_eq!(frames[2]["in_app"], false);
        assert_eq!(frames[2]["image_offset"], "0x300");
        assert_eq!(
            event["freeze_images"],
            json!([
                {"name": "Ardia", "uuid": "11223344-5566-7788-99aa-bbccddeeff00"},
                {"name": "Chromium Framework", "uuid": "0c0c0c0c-0c0c-0c0c-0c0c-0c0c0c0c0c0c"},
            ])
        );
        assert_eq!(
            event["freeze_system_cache"],
            "abababab-abab-abab-abab-abababababab"
        );
    }

    #[test]
    fn a_stack_with_only_system_frames_has_no_own_signature() {
        let _guard = setup();
        sampling_for_tests(true);
        let since = began();
        let mut fake = Fake::with(&[0x100_0300, 0x100_0400]);
        turn(since + 400 * MS, &mut fake);
        record::main_busy_ended(since + 650 * MS);
        let hang = only_hang();
        let stack = hang.stack;
        assert_eq!(signature("main", &stack, &images()), "none_main".to_owned());
        let event = crate::report::freeze_event(&hang, std::time::Duration::from_secs(60));
        assert_eq!(event["signature"], "none_main");
        assert_eq!(event["freeze_images"], json!([]));
        assert_eq!(
            event["freeze_system_cache"],
            "abababab-abab-abab-abab-abababababab"
        );
    }

    #[test]
    fn the_signature_reads_only_the_first_three_own_frames() {
        let _guard = setup();
        let images = images();
        let frame = |offset| Frame {
            image: Image::Ardia,
            offset,
        };
        let short = Stack::from_frames(&[frame(1), frame(2), frame(3)]);
        let long = Stack::from_frames(&[
            frame(1),
            Frame {
                image: Image::System,
                offset: 9,
            },
            frame(2),
            frame(3),
            frame(4),
        ]);
        assert_eq!(
            signature("main", &short, &images),
            signature("main", &long, &images)
        );
        let other = Stack::from_frames(&[frame(1), frame(2), frame(4)]);
        assert_ne!(
            signature("main", &short, &images),
            signature("main", &other, &images)
        );
        assert_ne!(
            signature("main", &short, &images),
            signature("js", &short, &images)
        );
    }

    #[test]
    fn a_stretch_that_ends_while_it_is_sampled_keeps_no_sample() {
        let _guard = setup();
        sampling_for_tests(true);
        let since = began();
        struct Ends;
        impl Sampler for Ends {
            fn take(&mut self, out: &mut RawStack) -> Taken {
                out.push(0x1100);
                BUSY_SINCE_NS.store(0, Ordering::SeqCst);
                Taken::Stack
            }
        }
        turn(since + 400 * MS, &mut Ends);
        assert_eq!(pending().taken, 0);
        record::main_busy_began(since + 1_000 * MS);
        record::main_busy_ended(since + 1_600 * MS);
        let hang = only_hang();
        assert_eq!(hang.samples, Some(0));
        assert!(hang.stack.is_empty());
    }

    #[test]
    fn a_debugger_ends_the_sampling_of_that_stretch() {
        let _guard = setup();
        sampling_for_tests(true);
        let since = began();
        let mut fake = Fake::with(&[0x1100]);
        fake.replies = vec![Taken::Declined];
        assert_eq!(turn(since + 400 * MS, &mut fake), Wait::Idle(since));
        assert_eq!(turn(since + 500 * MS, &mut fake), Wait::Idle(since));
        assert_eq!(fake.calls, 1);
        record::main_busy_ended(since + 700 * MS);
        assert_eq!(only_hang().samples, Some(0));
    }

    #[test]
    fn a_missed_sample_is_retried_after_100_ms() {
        let _guard = setup();
        sampling_for_tests(true);
        let since = began();
        let mark = since + 400 * MS;
        let mut fake = Fake::with(&[0x1100]);
        fake.replies = vec![Taken::Missed];
        assert_eq!(turn(mark, &mut fake), Wait::Until(mark + 100 * MS));
        assert_eq!(
            turn(mark + 100 * MS, &mut fake),
            Wait::Until(mark + 200 * MS)
        );
        record::main_busy_ended(since + 700 * MS);
        assert_eq!(only_hang().samples, Some(1));
    }

    #[test]
    fn a_new_stretch_starts_its_own_samples() {
        let _guard = setup();
        sampling_for_tests(true);
        let first = began();
        let mut fake = Fake::with(&[0x1100]);
        turn(first + 400 * MS, &mut fake);
        record::main_busy_ended(first + 450 * MS);
        let second = first + 2_000 * MS;
        record::main_busy_began(second);
        assert_eq!(
            turn(second + 400 * MS, &mut fake),
            Wait::Until(second + 500 * MS)
        );
        assert_eq!(fake.calls, 2);
        assert_eq!(pending().taken, 1);
    }

    #[test]
    fn samples_from_before_a_span_began_do_not_belong_to_it() {
        let _guard = setup();
        sampling_for_tests(true);
        let since = began();
        let mut fake = Fake::with(&[0x1100]);
        turn(since + 400 * MS, &mut fake);
        turn(since + 500 * MS, &mut fake);
        let during = take(since + 450 * MS);
        assert_eq!(during.samples, Some(1));
        let before = take(since + 250 * MS);
        assert_eq!(before.samples, Some(2));
        let after = take(since + 700 * MS);
        assert_eq!(after.samples, Some(0));
        assert!(after.stack.is_empty());
    }

    #[test]
    fn samples_of_an_earlier_stretch_are_not_handed_to_a_later_stall() {
        let _guard = setup();
        sampling_for_tests(true);
        set_app_active(false);
        let first = began();
        let mut fake = Fake::with(&[0x1100]);
        turn(first + 400 * MS, &mut fake);
        record::main_busy_ended(first + 450 * MS);
        set_app_active(true);
        let later = first + 5_000 * MS;
        record::main_busy_began(later);
        let captured = take(later + 10 * MS);
        assert_eq!(captured.samples, Some(0));
        assert_eq!(captured.app_active, Some(true));
    }

    #[test]
    fn the_watchdog_is_woken_only_when_it_is_asleep() {
        let _guard = setup();
        assert!(!armed_for_tests());
        busy_began();
        assert!(armed_for_tests());
        busy_began();
        assert!(armed_for_tests());
    }

    #[test]
    fn going_idle_rechecks_for_a_stretch_that_began_meanwhile() {
        let _guard = setup();
        busy_began();
        assert!(!disarm(0));
        assert!(!armed_for_tests());
        let since = began();
        assert!(disarm(0));
        assert!(armed_for_tests());
        assert!(!disarm(since));
        assert!(!armed_for_tests());
        record::main_busy_ended(since + 1);
        assert!(!disarm(since));
    }
}
