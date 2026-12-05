#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
pub use unix::*;
#[cfg(windows)]
pub use windows::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IoStep {
    Bytes(usize),
    WouldBlock,
    Closed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WaitReady {
    pub readable: bool,
    pub writable: bool,
    pub woken: bool,
    pub error: bool,
}
