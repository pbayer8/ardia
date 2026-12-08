pub mod after_update;
#[cfg(unix)]
pub mod beneath;
#[cfg(windows)]
#[path = "beneath_windows.rs"]
pub mod beneath;
#[cfg(not(any(unix, windows)))]
#[path = "beneath_unsupported.rs"]
pub mod beneath;
pub mod defaults;
pub mod folders;
pub mod legacy_install;
pub mod official;
pub mod os_fs;
pub mod programs;
pub mod records;
pub mod secrets;
pub mod v3;

use ardia_state::WindowId;
use ardia_state::windows::WindowKind;

pub fn eligible(state: &ardia_state::BrowserState, window: &WindowId) -> bool {
    state.window(window.as_str()).is_some_and(|w| {
        matches!(w.kind, WindowKind::Main | WindowKind::LittleArdia) && !w.profile_id.is_incognito()
    })
}
