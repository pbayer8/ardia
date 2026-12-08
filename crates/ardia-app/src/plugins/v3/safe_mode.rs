use std::path::Path;

use super::crash_guard::{self, Verdict};

pub const SAFE_MODE_ON: &str =
    "Safe Mode is on. Turn it off in Settings › Plugins or the Plugin Inspector first.";
pub const SAFE_MODE_ENV: &str = "ARDIA_SAFE_MODE";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SafeModeReason {
    Flag,
    ShiftAtLaunch,
    CrashGuard,
    Chord,
    Inspector,
}

impl SafeModeReason {
    pub fn as_str(self) -> &'static str {
        match self {
            SafeModeReason::Flag => "flag",
            SafeModeReason::ShiftAtLaunch => "shift",
            SafeModeReason::CrashGuard => "crashGuard",
            SafeModeReason::Chord => "chord",
            SafeModeReason::Inspector => "inspector",
        }
    }

    pub fn banner(self) -> &'static str {
        match self {
            SafeModeReason::Flag => "Ardia started with --safe-mode, so every plugin is paused.",
            SafeModeReason::ShiftAtLaunch => {
                "Shift was held while Ardia started, so every plugin is paused."
            }
            SafeModeReason::CrashGuard => {
                "Ardia closed unexpectedly twice in a row while plugins were on, so every plugin is paused."
            }
            SafeModeReason::Chord => {
                "Safe Mode restored the stock browser and paused every plugin."
            }
            SafeModeReason::Inspector => "Every plugin is paused from the Plugin Inspector.",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SafeModeWish {
    Enter(SafeModeReason),
    Exit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LaunchAsk {
    pub flag: bool,
    pub shift_held: bool,
}

pub fn launch_reason(ask: LaunchAsk, verdict: Verdict) -> Option<SafeModeReason> {
    if ask.flag {
        Some(SafeModeReason::Flag)
    } else if ask.shift_held {
        Some(SafeModeReason::ShiftAtLaunch)
    } else if matches!(verdict, Verdict::SafeMode { .. }) {
        Some(SafeModeReason::CrashGuard)
    } else {
        None
    }
}

pub fn env_asks(value: Option<&str>) -> bool {
    value.is_some_and(|value| matches!(value.trim(), "1" | "true" | "yes"))
}

pub fn decide_at_launch(
    data_dir: &Path,
    flag: bool,
    background: bool,
    plugins_active: bool,
    now_ms: u64,
) -> Option<SafeModeReason> {
    let shift_held = !background && shift_held_now();
    let flag = flag || env_asks(std::env::var(SAFE_MODE_ENV).ok().as_deref());
    decide_with(
        data_dir,
        LaunchAsk { flag, shift_held },
        plugins_active,
        now_ms,
    )
}

pub fn decide_with(
    data_dir: &Path,
    ask: LaunchAsk,
    plugins_active: bool,
    now_ms: u64,
) -> Option<SafeModeReason> {
    let mut reason = None;
    crash_guard::note_launch_deciding(&crash_guard::path(data_dir), now_ms, |verdict| {
        reason = launch_reason(ask, verdict);
        plugins_active && reason.is_none()
    });
    reason
}

#[cfg(target_os = "macos")]
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventSourceFlagsState(state: i32) -> u64;
}

#[cfg(target_os = "macos")]
const COMBINED_SESSION_STATE: i32 = 0;

#[cfg(target_os = "macos")]
const SHIFT_FLAG: u64 = 0x0002_0000;

#[cfg(target_os = "macos")]
pub fn shift_held_now() -> bool {
    let flags = unsafe { CGEventSourceFlagsState(COMBINED_SESSION_STATE) };
    flags & SHIFT_FLAG != 0
}

#[cfg(windows)]
pub fn shift_held_now() -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_SHIFT};
    let state = unsafe { GetAsyncKeyState(i32::from(VK_SHIFT)) };
    state < 0
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn shift_held_now() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_flag_wins_then_shift_then_the_crash_guard() {
        let crashed = Verdict::SafeMode { crashes: 2 };
        let ask = |flag, shift_held| LaunchAsk { flag, shift_held };
        assert_eq!(
            launch_reason(ask(true, true), crashed),
            Some(SafeModeReason::Flag)
        );
        assert_eq!(
            launch_reason(ask(false, true), Verdict::Normal),
            Some(SafeModeReason::ShiftAtLaunch)
        );
        assert_eq!(
            launch_reason(ask(false, false), crashed),
            Some(SafeModeReason::CrashGuard)
        );
        assert_eq!(launch_reason(ask(false, false), Verdict::Normal), None);
    }

    #[test]
    fn the_environment_fallback_reads_like_the_other_flags() {
        assert!(env_asks(Some("1")));
        assert!(env_asks(Some(" true ")));
        assert!(!env_asks(Some("0")));
        assert!(!env_asks(None));
    }

    #[test]
    fn a_hidden_launch_never_reads_the_keyboard_and_a_crash_loop_still_counts() {
        let dir = tempfile::tempdir().unwrap();
        let start = 1_800_000_000_000;
        assert_eq!(decide_at_launch(dir.path(), false, true, true, start), None);
        assert_eq!(
            decide_at_launch(dir.path(), false, true, true, start + 2_000),
            None
        );
        assert_eq!(
            decide_at_launch(dir.path(), false, true, true, start + 4_000),
            Some(SafeModeReason::CrashGuard)
        );
        assert_eq!(
            decide_at_launch(dir.path(), true, true, false, start + 6_000),
            Some(SafeModeReason::Flag)
        );
    }

    #[test]
    fn quick_exits_from_a_forced_safe_mode_never_count_as_plugin_crashes() {
        let dir = tempfile::tempdir().unwrap();
        let start = 1_800_000_000_000;
        let forced = LaunchAsk {
            flag: true,
            shift_held: false,
        };
        let shifted = LaunchAsk {
            flag: false,
            shift_held: true,
        };
        let normal = LaunchAsk {
            flag: false,
            shift_held: false,
        };
        assert_eq!(
            decide_with(dir.path(), forced, true, start),
            Some(SafeModeReason::Flag)
        );
        assert_eq!(
            decide_with(dir.path(), shifted, true, start + 2_000),
            Some(SafeModeReason::ShiftAtLaunch)
        );
        assert_eq!(
            decide_with(dir.path(), forced, true, start + 4_000),
            Some(SafeModeReason::Flag)
        );
        let marker = crash_guard::read(&crash_guard::path(dir.path()));
        assert!(marker.launches.iter().all(|launch| !launch.plugins));
        assert_eq!(decide_with(dir.path(), normal, true, start + 6_000), None);
    }

    #[test]
    fn a_crash_guard_boot_is_not_counted_against_the_next_launch() {
        let dir = tempfile::tempdir().unwrap();
        let start = 1_800_000_000_000;
        let normal = LaunchAsk {
            flag: false,
            shift_held: false,
        };
        assert_eq!(decide_with(dir.path(), normal, true, start), None);
        assert_eq!(decide_with(dir.path(), normal, true, start + 2_000), None);
        assert_eq!(
            decide_with(dir.path(), normal, true, start + 4_000),
            Some(SafeModeReason::CrashGuard)
        );
        assert_eq!(decide_with(dir.path(), normal, true, start + 6_000), None);
        assert_eq!(decide_with(dir.path(), normal, true, start + 8_000), None);
    }

    #[test]
    fn every_reason_explains_itself() {
        for reason in [
            SafeModeReason::Flag,
            SafeModeReason::ShiftAtLaunch,
            SafeModeReason::CrashGuard,
            SafeModeReason::Chord,
            SafeModeReason::Inspector,
        ] {
            assert!(!reason.banner().is_empty());
            assert!(!reason.as_str().is_empty());
        }
    }
}
