use gpui::{MouseButton, NavigationDirection};
use gpui_util::ResultExt;
use windows::Win32::{
    Foundation::{HWND, POINT},
    UI::{
        Controls::HOVER_DEFAULT,
        Input::KeyboardAndMouse::{
            GetKeyState, ReleaseCapture, TRACKMOUSEEVENT, TRACKMOUSEEVENT_FLAGS, TrackMouseEvent,
            VIRTUAL_KEY, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON, VK_XBUTTON1, VK_XBUTTON2,
        },
        WindowsAndMessaging::GetMessagePos,
    },
};

pub(crate) fn message_point() -> POINT {
    let at = unsafe { GetMessagePos() };
    POINT {
        x: (at & 0xFFFF) as u16 as i16 as i32,
        y: (at >> 16) as u16 as i16 as i32,
    }
}

pub(crate) fn track(hwnd: HWND, flags: TRACKMOUSEEVENT_FLAGS) {
    unsafe {
        TrackMouseEvent(&mut TRACKMOUSEEVENT {
            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: flags,
            hwndTrack: hwnd,
            dwHoverTime: HOVER_DEFAULT,
        })
    }
    .log_err();
}

pub(crate) fn release_capture() {
    if pressed_button().is_none() {
        unsafe { ReleaseCapture() }.log_err();
    }
}

fn pressed_button() -> Option<MouseButton> {
    first_pressed(|key| unsafe { GetKeyState(key.0 as i32) } < 0)
}

fn first_pressed(pressed: impl Fn(VIRTUAL_KEY) -> bool) -> Option<MouseButton> {
    [
        (VK_LBUTTON, MouseButton::Left),
        (VK_RBUTTON, MouseButton::Right),
        (VK_MBUTTON, MouseButton::Middle),
        (
            VK_XBUTTON1,
            MouseButton::Navigate(NavigationDirection::Back),
        ),
        (
            VK_XBUTTON2,
            MouseButton::Navigate(NavigationDirection::Forward),
        ),
    ]
    .into_iter()
    .find_map(|(key, button)| pressed(key).then_some(button))
}

#[cfg(test)]
mod tests {
    use super::first_pressed;
    use gpui::MouseButton;
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_LBUTTON, VK_RBUTTON};

    #[test]
    fn the_capture_stays_while_another_button_is_held() {
        assert_eq!(
            first_pressed(|key| key == VK_LBUTTON),
            Some(MouseButton::Left)
        );
        assert_eq!(
            first_pressed(|key| key == VK_RBUTTON),
            Some(MouseButton::Right)
        );
        assert_eq!(first_pressed(|_| false), None);
    }
}
