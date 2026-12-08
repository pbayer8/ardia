use std::time::Instant;

use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, HC_ACTION, HHOOK, MSG, PM_REMOVE, SetWindowsHookExW, WH_GETMESSAGE, WM_KEYDOWN,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDBLCLK, WM_MBUTTONDOWN, WM_MBUTTONUP,
    WM_NCLBUTTONDBLCLK, WM_NCLBUTTONDOWN, WM_NCLBUTTONUP, WM_NCMBUTTONDOWN, WM_NCRBUTTONDOWN,
    WM_NCXBUTTONDOWN, WM_RBUTTONDBLCLK, WM_RBUTTONDOWN, WM_SYSKEYDOWN, WM_XBUTTONDBLCLK,
    WM_XBUTTONDOWN, WM_XBUTTONUP,
};

use crate::peek_links::{KEY_COMMAND, KEY_CONTROL, KEY_OPTION, KEY_SHIFT};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    LeftPress,
    LeftRelease,
    Other,
}

pub fn input_of(message: u32) -> Option<Input> {
    Some(match message {
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK => {
            Input::LeftPress
        }
        WM_LBUTTONUP | WM_NCLBUTTONUP => Input::LeftRelease,
        WM_RBUTTONDOWN | WM_RBUTTONDBLCLK | WM_NCRBUTTONDOWN | WM_MBUTTONDOWN
        | WM_MBUTTONDBLCLK | WM_MBUTTONUP | WM_NCMBUTTONDOWN | WM_XBUTTONDOWN
        | WM_XBUTTONDBLCLK | WM_XBUTTONUP | WM_NCXBUTTONDOWN | WM_KEYDOWN | WM_SYSKEYDOWN => {
            Input::Other
        }
        _ => return None,
    })
}

pub fn keys_held(held: impl Fn(u16) -> bool) -> u8 {
    let mut keys = 0;
    if held(VK_SHIFT) {
        keys |= KEY_SHIFT;
    }
    if held(VK_MENU) {
        keys |= KEY_OPTION;
    }
    if held(VK_LWIN) || held(VK_RWIN) {
        keys |= KEY_COMMAND;
    }
    if held(VK_CONTROL) {
        keys |= KEY_CONTROL;
    }
    keys
}

fn held_now(key: u16) -> bool {
    unsafe { GetKeyState(i32::from(key)) < 0 }
}

pub fn note(message: u32, at: Instant) {
    match input_of(message) {
        Some(Input::LeftPress) => crate::peek_links::note_mouse_down(),
        Some(Input::LeftRelease) => crate::peek_links::note_mouse_up(keys_held(held_now), at),
        Some(Input::Other) => crate::link_clicks::note_input(at),
        None => {}
    }
}

pub fn install() -> HHOOK {
    let hook = unsafe {
        SetWindowsHookExW(
            WH_GETMESSAGE,
            Some(message_hook),
            std::ptr::null_mut(),
            GetCurrentThreadId(),
        )
    };
    if hook.is_null() {
        ardia_telemetry::counts::count("page_click_hook_failed");
        log::warn!("Shift and Alt link clicks can't open a peek: the click hook didn't install");
    }
    hook
}

unsafe extern "system" fn message_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && wparam == PM_REMOVE as WPARAM && lparam != 0 {
        let seen = unsafe { std::ptr::read_unaligned(lparam as *const MSG) };
        note(seen.message, Instant::now());
    }
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control_scope::ControlScope;
    use crate::peek_links::{LinkAction, decide, last_mouse_up};
    use ardia_state::TabId;
    use serde_json::json;
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyboardState, SetKeyboardState};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, PeekMessageW, PostMessageW, UnhookWindowsHookEx,
        WM_MOUSEMOVE, WS_OVERLAPPEDWINDOW,
    };

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    struct Page(HWND);

    impl Page {
        fn open() -> Self {
            let class = wide("STATIC");
            Self(unsafe {
                CreateWindowExW(
                    0,
                    class.as_ptr(),
                    class.as_ptr(),
                    WS_OVERLAPPEDWINDOW,
                    -32000,
                    -32000,
                    200,
                    200,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    GetModuleHandleW(std::ptr::null()),
                    std::ptr::null(),
                )
            })
        }

        fn click(&self, message: u32) {
            unsafe { PostMessageW(self.0, message, 0, 0) };
            let mut queued: MSG = unsafe { std::mem::zeroed() };
            while unsafe { PeekMessageW(&mut queued, self.0, message, message, PM_REMOVE) } != 0 {}
        }
    }

    impl Drop for Page {
        fn drop(&mut self) {
            unsafe { DestroyWindow(self.0) };
        }
    }

    struct Hook(HHOOK);

    impl Drop for Hook {
        fn drop(&mut self) {
            unsafe { UnhookWindowsHookEx(self.0) };
        }
    }

    struct Held([u8; 256]);

    impl Held {
        fn keys(keys: &[u16]) -> Self {
            let mut before = [0u8; 256];
            unsafe { GetKeyboardState(before.as_mut_ptr()) };
            let mut held = [0u8; 256];
            for key in keys {
                held[usize::from(*key)] = 0x80;
            }
            unsafe { SetKeyboardState(held.as_ptr()) };
            Self(before)
        }
    }

    impl Drop for Held {
        fn drop(&mut self) {
            unsafe { SetKeyboardState(self.0.as_ptr()) };
        }
    }

    fn state() -> ardia_state::BrowserState {
        ardia_state::BrowserState::from_session(
            ardia_state::persistence::session::SessionData::fresh(Default::default()),
            1_795_000_000_000,
        )
    }

    fn peek(key: &str) -> serde_json::Value {
        json!({ "url": "https://example.com/next", "key": key, "x": 10.0, "y": 10.0 })
    }

    #[test]
    fn only_a_left_release_records_the_keys_a_peek_checks() {
        assert_eq!(input_of(WM_LBUTTONUP), Some(Input::LeftRelease));
        assert_eq!(input_of(WM_NCLBUTTONUP), Some(Input::LeftRelease));
        assert_eq!(input_of(WM_LBUTTONDOWN), Some(Input::LeftPress));
        assert_eq!(input_of(WM_LBUTTONDBLCLK), Some(Input::LeftPress));
        assert_eq!(input_of(WM_RBUTTONDOWN), Some(Input::Other));
        assert_eq!(input_of(WM_SYSKEYDOWN), Some(Input::Other));
        assert_eq!(input_of(WM_MOUSEMOVE), None);
    }

    #[test]
    fn windows_keys_map_to_the_page_scripts_key_names() {
        assert_eq!(keys_held(|key| key == VK_SHIFT), KEY_SHIFT);
        assert_eq!(keys_held(|key| key == VK_MENU), KEY_OPTION);
        assert_eq!(keys_held(|key| key == VK_RWIN), KEY_COMMAND);
        assert_eq!(keys_held(|key| key == VK_CONTROL), KEY_CONTROL);
        assert_eq!(
            keys_held(|key| key == VK_MENU || key == VK_CONTROL),
            KEY_OPTION | KEY_CONTROL,
            "AltGr is Ctrl+Alt, which the page never peeks with"
        );
        assert_eq!(keys_held(|_| false), 0);
    }

    #[test]
    fn a_shift_or_alt_click_on_a_windows_page_opens_its_peek() {
        let scope = ControlScope::fresh();
        let page = Page::open();
        assert!(!page.0.is_null());
        let hook = Hook(install());
        assert!(!hook.0.is_null(), "the click hook installs on this thread");
        let tab = TabId::new("tab");

        for (keys, setting, key) in [
            (
                VK_SHIFT,
                ardia_state::settings::PeekModifier::Shift,
                "shift",
            ),
            (VK_MENU, ardia_state::settings::PeekModifier::Alt, "alt"),
        ] {
            let mut state = state();
            std::sync::Arc::make_mut(&mut state.settings).peek_modifier = setting;
            scope.run(|| {
                assert!(
                    decide(
                        &state,
                        &tab,
                        &peek(key),
                        true,
                        &last_mouse_up(),
                        Instant::now()
                    )
                    .is_err(),
                    "no {key}-click has been seen yet"
                );
                page.click(WM_LBUTTONDOWN);
                {
                    let _held = Held::keys(&[keys]);
                    page.click(WM_LBUTTONUP);
                }
                let mouse = last_mouse_up();
                assert!(
                    mouse.at.is_some(),
                    "the hook saw the {key} click's mouse-up"
                );
                assert!(!mouse.pressed_since);
                assert_eq!(
                    decide(&state, &tab, &peek(key), true, &mouse, Instant::now()),
                    Ok((LinkAction::Peek, "https://example.com/next".to_owned())),
                    "a {key}-click peeks once the hook has seen its mouse-up"
                );
                crate::peek_links::spend_mouse_up();
            });
        }
    }

    #[test]
    fn a_plain_click_or_a_new_press_does_not_open_a_shift_peek() {
        let scope = ControlScope::fresh();
        let page = Page::open();
        let _hook = Hook(install());
        let tab = TabId::new("tab");
        let mut state = state();
        std::sync::Arc::make_mut(&mut state.settings).peek_modifier =
            ardia_state::settings::PeekModifier::Shift;
        scope.run(|| {
            {
                let _held = Held::keys(&[]);
                page.click(WM_LBUTTONUP);
            }
            assert!(
                decide(
                    &state,
                    &tab,
                    &peek("shift"),
                    true,
                    &last_mouse_up(),
                    Instant::now()
                )
                .is_err(),
                "a mouse-up without Shift can't stand in for a Shift-click"
            );
            {
                let _held = Held::keys(&[VK_SHIFT]);
                page.click(WM_LBUTTONUP);
            }
            page.click(WM_LBUTTONDOWN);
            assert!(
                decide(
                    &state,
                    &tab,
                    &peek("shift"),
                    true,
                    &last_mouse_up(),
                    Instant::now()
                )
                .is_err(),
                "a press after the Shift-click's mouse-up spends it"
            );
        });
    }
}
