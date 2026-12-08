#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::{CStr, c_void};
    use std::mem::size_of;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use libc::{kern_return_t, mach_port_t};
    use mach2::dyld::{_dyld_get_image_header, _dyld_get_image_name, _dyld_image_count};
    use mach2::kern_return::KERN_SUCCESS;
    use mach2::loader::mach_header;
    use mach2::thread_act::{thread_get_state, thread_resume, thread_suspend};
    use mach2::traps::mach_task_self;
    use mach2::vm::mach_vm_read_overwrite;

    use crate::freeze::{self, Images, Range, RawStack, Sampler, Taken, Wait};
    use crate::record::now_ns;

    const FRAME_RECORD_BYTES: u64 = 16;
    const PROC_BYTES: usize = 1024;
    const P_FLAG_OFFSET: usize = 32;
    const P_TRACED: u32 = 0x800;
    const LC_UUID: u32 = 0x1b;
    const UUID_BYTES: usize = 8;
    const HEADER_64_BYTES: usize = size_of::<mach_header>() + size_of::<u32>();

    #[cfg(target_arch = "aarch64")]
    mod arch {
        use mach2::structs::arm_thread_state64_t;

        use crate::freeze::Registers;

        pub type State = arm_thread_state64_t;

        pub fn flavor() -> i32 {
            mach2::thread_status::ARM_THREAD_STATE64
        }

        pub fn count() -> u32 {
            State::count()
        }

        pub fn registers(state: &State) -> Registers {
            Registers {
                pc: state.__pc,
                lr: state.__lr,
                fp: state.__fp as usize,
            }
        }
    }

    #[cfg(target_arch = "x86_64")]
    mod arch {
        use mach2::structs::x86_thread_state64_t;

        use crate::freeze::Registers;

        pub type State = x86_thread_state64_t;

        pub fn flavor() -> i32 {
            mach2::thread_status::x86_THREAD_STATE64
        }

        pub fn count() -> u32 {
            State::count()
        }

        pub fn registers(state: &State) -> Registers {
            Registers {
                pc: state.__rip,
                lr: 0,
                fp: state.__rbp as usize,
            }
        }
    }

    fn debugger_attached() -> bool {
        let mut name = [
            libc::CTL_KERN,
            libc::KERN_PROC,
            libc::KERN_PROC_PID,
            std::process::id() as libc::pid_t,
        ];
        let mut info = [0_u8; PROC_BYTES];
        let mut size = PROC_BYTES;
        let status = unsafe {
            libc::sysctl(
                name.as_mut_ptr(),
                name.len() as u32,
                info.as_mut_ptr().cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if status != 0 || size < P_FLAG_OFFSET + 4 {
            return true;
        }
        let flags = u32::from_ne_bytes([
            info[P_FLAG_OFFSET],
            info[P_FLAG_OFFSET + 1],
            info[P_FLAG_OFFSET + 2],
            info[P_FLAG_OFFSET + 3],
        ]);
        flags & P_TRACED != 0
    }

    fn read_frame_record(address: usize) -> Option<[u64; 2]> {
        let mut record = [0_u64; 2];
        let mut got = 0_u64;
        let status = unsafe {
            mach_vm_read_overwrite(
                mach_task_self(),
                address as u64,
                FRAME_RECORD_BYTES,
                record.as_mut_ptr() as u64,
                &mut got,
            )
        };
        (status == KERN_SUCCESS && got == FRAME_RECORD_BYTES).then_some(record)
    }

    unsafe fn read_at<T: Copy>(base: *const u8, offset: usize) -> T {
        unsafe { base.add(offset).cast::<T>().read_unaligned() }
    }

    unsafe fn text_range(header: *const u8) -> Option<Range> {
        let image = unsafe { read_at::<mach_header>(header, 0) };
        if image.magic != libc::MH_MAGIC_64 {
            return None;
        }
        let low = header as u64;
        let mut high = 0_u64;
        let mut uuid = None;
        let mut command = unsafe { header.add(HEADER_64_BYTES) };
        for _ in 0..image.ncmds {
            let load = unsafe { read_at::<libc::load_command>(command, 0) };
            let size = load.cmdsize as usize;
            if size < size_of::<libc::load_command>() {
                break;
            }
            match load.cmd {
                libc::LC_SEGMENT_64 if size >= size_of::<libc::segment_command_64>() => {
                    let segment = unsafe { read_at::<libc::segment_command_64>(command, 0) };
                    if segment
                        .segname
                        .map(|byte| byte as u8)
                        .starts_with(b"__TEXT\0")
                    {
                        high = low.saturating_add(segment.vmsize);
                    }
                }
                LC_UUID if size >= UUID_BYTES + 16 => {
                    uuid = Some(unsafe { read_at::<[u8; 16]>(command, UUID_BYTES) });
                }
                _ => {}
            }
            command = unsafe { command.add(size) };
        }
        Some(Range {
            low,
            high,
            uuid: uuid?,
        })
        .filter(|range| range.high > range.low)
    }

    fn shared_cache() -> Option<Range> {
        type RangeFn = unsafe extern "C" fn(*mut usize) -> *const c_void;
        type UuidFn = unsafe extern "C" fn(*mut u8) -> bool;
        let range =
            unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"_dyld_get_shared_cache_range".as_ptr()) };
        let uuid =
            unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"_dyld_get_shared_cache_uuid".as_ptr()) };
        if range.is_null() || uuid.is_null() {
            return None;
        }
        let range = unsafe { std::mem::transmute::<*mut c_void, RangeFn>(range) };
        let uuid = unsafe { std::mem::transmute::<*mut c_void, UuidFn>(uuid) };
        let mut length = 0_usize;
        let low = unsafe { range(&mut length) } as u64;
        let mut bytes = [0_u8; 16];
        let found = low != 0 && length != 0 && unsafe { uuid(bytes.as_mut_ptr()) };
        found.then(|| Range {
            low,
            high: low.saturating_add(length as u64),
            uuid: bytes,
        })
    }

    fn load_images() -> Images {
        let mut images = Images::default();
        for index in 0..unsafe { _dyld_image_count() } {
            let header = unsafe { _dyld_get_image_header(index) }.cast::<u8>();
            let name = unsafe { _dyld_get_image_name(index) };
            if header.is_null() || name.is_null() {
                continue;
            }
            let path = unsafe { CStr::from_ptr(name) }.to_bytes();
            let base = path.rsplit(|byte| *byte == b'/').next().unwrap_or(path);
            let slot = if index == 0 {
                &mut images.ardia
            } else if base == b"Chromium Framework" {
                &mut images.chromium
            } else {
                continue;
            };
            *slot = unsafe { text_range(header) };
        }
        images.system = shared_cache();
        images
    }

    struct MainThread {
        port: mach_port_t,
        low: usize,
        high: usize,
        image_count: u32,
    }

    impl MainThread {
        fn current() -> Option<Self> {
            let thread = unsafe { libc::pthread_self() };
            let high = unsafe { libc::pthread_get_stackaddr_np(thread) } as usize;
            let size = unsafe { libc::pthread_get_stacksize_np(thread) };
            let port = unsafe { libc::pthread_mach_thread_np(thread) };
            (high != 0 && size != 0 && size <= high && port != 0).then_some(MainThread {
                port,
                low: high - size,
                high,
                image_count: 0,
            })
        }

        fn refresh_images(&mut self) {
            let count = unsafe { _dyld_image_count() };
            if count != self.image_count {
                self.image_count = count;
                freeze::set_images(load_images());
            }
        }

        fn walk(&self, state: &arch::State, out: &mut RawStack) {
            freeze::walk(
                &arch::registers(state),
                self.low..self.high,
                read_frame_record,
                out,
            );
        }

        fn suspended(&self) -> bool {
            let mut info: libc::thread_basic_info = unsafe { std::mem::zeroed() };
            let mut count = libc::THREAD_BASIC_INFO_COUNT;
            let described: kern_return_t = unsafe {
                libc::thread_info(
                    self.port,
                    libc::THREAD_BASIC_INFO as libc::thread_flavor_t,
                    (&raw mut info).cast(),
                    &mut count,
                )
            };
            described != KERN_SUCCESS || info.suspend_count > 0
        }

        fn sample(&self, out: &mut RawStack) -> bool {
            if self.port == unsafe { libc::pthread_mach_thread_np(libc::pthread_self()) } {
                return false;
            }
            if self.suspended() {
                return false;
            }
            let mut state = arch::State::default();
            let mut words = arch::count();
            if unsafe { thread_suspend(self.port) } != KERN_SUCCESS {
                return false;
            }
            let read = unsafe {
                thread_get_state(
                    self.port,
                    arch::flavor(),
                    (&raw mut state).cast(),
                    &mut words,
                )
            };
            if read == KERN_SUCCESS {
                self.walk(&state, out);
            }
            unsafe { thread_resume(self.port) };
            out.len() > 0
        }
    }

    impl Sampler for MainThread {
        fn take(&mut self, out: &mut RawStack) -> Taken {
            if debugger_attached() {
                return Taken::Declined;
            }
            self.refresh_images();
            if self.sample(out) {
                Taken::Stack
            } else {
                Taken::Missed
            }
        }
    }

    fn watch(main: &mut MainThread) {
        while !crate::STOPPING.load(Ordering::Acquire) {
            match freeze::turn(now_ns(), main) {
                Wait::Until(at) => {
                    std::thread::park_timeout(Duration::from_nanos(at.saturating_sub(now_ns())));
                }
                Wait::Idle(done) => {
                    if !freeze::disarm(done) {
                        std::thread::park();
                    }
                }
            }
        }
    }

    static STARTED: AtomicBool = AtomicBool::new(false);

    pub fn start() -> bool {
        if STARTED.swap(true, Ordering::AcqRel) {
            return false;
        }
        let Some(mut main) = MainThread::current() else {
            return false;
        };
        let spawned = std::thread::Builder::new()
            .name("ardia-freeze-watch".into())
            .spawn(move || watch(&mut main));
        match spawned {
            Ok(handle) => {
                freeze::begin_watching(handle.thread().clone());
                true
            }
            Err(problem) => {
                log::warn!("freezes can't be sampled: {problem}");
                false
            }
        }
    }
}

#[cfg(target_os = "macos")]
pub fn start() -> bool {
    mac::start()
}

#[cfg(not(target_os = "macos"))]
pub fn start() -> bool {
    false
}
