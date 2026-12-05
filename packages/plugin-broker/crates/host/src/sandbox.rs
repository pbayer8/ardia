use crate::platform::RawHandle;

pub struct ConfinePoint<'a> {
    #[cfg(unix)]
    pub channel_fd: RawHandle,
    #[cfg(unix)]
    pub kept_fds: &'a [RawHandle],
    #[cfg(not(unix))]
    pub channel_handle: RawHandle,
    #[cfg(not(unix))]
    pub kept_handles: &'a [RawHandle],
    pub threads: usize,
}

pub trait Sandbox {
    fn confine(&mut self, point: &ConfinePoint<'_>) -> Result<(), String>;
}

pub struct Unconfined;

impl Sandbox for Unconfined {
    fn confine(&mut self, _point: &ConfinePoint<'_>) -> Result<(), String> {
        Ok(())
    }
}

pub const SYSCALLS_AFTER_CONFINE: &[&str] = &[
    "read",
    "write",
    "poll",
    "ppoll",
    "clock_gettime",
    "clock_nanosleep",
    "nanosleep",
    "getrandom",
    "brk",
    "mmap",
    "munmap",
    "mremap",
    "madvise",
    "futex",
    "rt_sigreturn",
    "exit_group",
];
