use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
    sync::Once,
};

use gpui::ForeignWindowShade;
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::{
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            GetModuleHandleExW,
        },
        System::Threading::{GetCurrentProcessId, GetCurrentThreadId},
        UI::{
            Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent},
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::*,
        },
    },
    core::*,
};

const SHADE_CLASS_NAME: PCWSTR = w!("Zed::ForeignWindowShade");
const FOLLOW_SUBCLASS: usize = 0x5AD3;
const PLACEMENT_SLACK: i32 = 1;

#[derive(Default)]
pub(crate) struct ForeignShades {
    state: Rc<RefCell<State>>,
}

#[derive(Default)]
struct State {
    owner: Option<HWND>,
    wanted: Vec<ForeignWindowShade>,
    bound: Vec<Shaded>,
}

struct Shaded {
    id: u64,
    page: HWND,
    shade: HWND,
    alpha: u8,
}

thread_local! {
    static WAITING: RefCell<Vec<(isize, Weak<RefCell<State>>)>> = const { RefCell::new(Vec::new()) };
    static WATCH: Cell<Option<HWINEVENTHOOK>> = const { Cell::new(None) };
}

impl ForeignShades {
    pub(crate) fn set(&self, owner: HWND, wanted: &[ForeignWindowShade]) {
        {
            let mut state = self.state.borrow_mut();
            state.owner = Some(owner);
            state.wanted = wanted.to_vec();
        }
        resolve(&self.state);
    }

    pub(crate) fn clear(&self) {
        let owner = {
            let mut state = self.state.borrow_mut();
            state.wanted.clear();
            state.bound.clear();
            state.owner.take()
        };
        if let Some(owner) = owner {
            wait_for_placement(owner, &self.state, false);
        }
    }

    #[cfg(test)]
    fn shade_of(&self, page: HWND) -> Option<HWND> {
        self.state
            .borrow()
            .bound
            .iter()
            .find(|entry| entry.page == page)
            .map(|entry| entry.shade)
    }
}

impl Drop for ForeignShades {
    fn drop(&mut self) {
        self.clear();
    }
}

fn resolve(state: &Rc<RefCell<State>>) {
    let Ok(mut current) = state.try_borrow_mut() else {
        return;
    };
    let Some(owner) = current.owner else {
        return;
    };
    let wanted = current.wanted.clone();
    current.bound.retain(|entry| {
        wanted.iter().any(|shade| shade.id == entry.id) && entry.still_bound(owner)
    });
    let mut waiting = false;
    for shade in &wanted {
        let alpha = shade_alpha(shade.opacity);
        if let Some(entry) = current.bound.iter_mut().find(|entry| entry.id == shade.id) {
            entry.set_alpha(alpha);
            continue;
        }
        let taken: Vec<HWND> = current.bound.iter().map(|entry| entry.page).collect();
        match owned_window_at(owner, shade.bounds, &taken) {
            Some(page) => {
                if let Some(entry) = Shaded::new(shade.id, owner, page, alpha) {
                    current.bound.push(entry);
                }
            }
            None => waiting = true,
        }
    }
    drop(current);
    wait_for_placement(owner, state, waiting);
}

fn wait_for_placement(owner: HWND, state: &Rc<RefCell<State>>, waiting: bool) {
    WAITING.with_borrow_mut(|list| {
        list.retain(|(waiter, weak)| *waiter != owner.0 as isize && weak.strong_count() > 0);
        if waiting {
            list.push((owner.0 as isize, Rc::downgrade(state)));
        }
        match (list.is_empty(), WATCH.get()) {
            (false, None) => {
                let hook = unsafe {
                    SetWinEventHook(
                        EVENT_OBJECT_SHOW,
                        EVENT_OBJECT_LOCATIONCHANGE,
                        None,
                        Some(placement_changed),
                        GetCurrentProcessId(),
                        GetCurrentThreadId(),
                        WINEVENT_OUTOFCONTEXT,
                    )
                };
                if !hook.is_invalid() {
                    WATCH.set(Some(hook));
                }
            }
            (true, Some(hook)) => {
                unsafe {
                    let _ = UnhookWinEvent(hook);
                }
                WATCH.set(None);
            }
            _ => {}
        }
    });
}

unsafe extern "system" fn placement_changed(
    _hook: HWINEVENTHOOK,
    event: u32,
    window: HWND,
    object: i32,
    child: i32,
    _thread: u32,
    _time: u32,
) {
    let placed = matches!(event, EVENT_OBJECT_SHOW | EVENT_OBJECT_LOCATIONCHANGE);
    if !placed || object != OBJID_WINDOW.0 || child != CHILDID_SELF as i32 {
        return;
    }
    let Ok(owner) = (unsafe { GetWindow(window, GW_OWNER) }) else {
        return;
    };
    let waiter = WAITING.with_borrow(|list| {
        list.iter()
            .find(|(waiter, _)| *waiter == owner.0 as isize)
            .and_then(|(_, weak)| weak.upgrade())
    });
    if let Some(state) = waiter {
        resolve(&state);
    }
}

impl Shaded {
    fn new(id: u64, owner: HWND, page: HWND, alpha: u8) -> Option<Self> {
        let instance = module_instance();
        register_shade_class(instance);
        let shade = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                SHADE_CLASS_NAME,
                None,
                WS_POPUP,
                0,
                0,
                0,
                0,
                Some(page),
                None,
                Some(instance),
                None,
            )
        };
        let shade = match shade {
            Ok(shade) => shade,
            Err(error) => {
                log::error!("creating a shade over a foreign window: {error}");
                return None;
            }
        };
        unsafe { SetWindowLongPtrW(shade, GWLP_USERDATA, owner.0 as isize) };
        let mut entry = Self {
            id,
            page,
            shade,
            alpha: 0,
        };
        if !entry.apply_alpha(alpha) {
            return None;
        }
        let followed = unsafe {
            SetWindowSubclass(page, Some(follow_page), FOLLOW_SUBCLASS, shade.0 as usize)
        };
        if !followed.as_bool() {
            log::error!("a shade can't follow a window of another thread");
            return None;
        }
        entry.alpha = alpha;
        follow(page, shade);
        Some(entry)
    }

    fn apply_alpha(&self, alpha: u8) -> bool {
        match unsafe { SetLayeredWindowAttributes(self.shade, COLORREF(0), alpha, LWA_ALPHA) } {
            Ok(()) => true,
            Err(error) => {
                log::error!("setting a shade's opacity: {error}");
                false
            }
        }
    }

    fn set_alpha(&mut self, alpha: u8) {
        if alpha != self.alpha && self.apply_alpha(alpha) {
            self.alpha = alpha;
        }
    }

    fn still_bound(&self, owner: HWND) -> bool {
        unsafe {
            IsWindow(Some(self.page)).as_bool()
                && IsWindow(Some(self.shade)).as_bool()
                && IsWindowVisible(self.page).as_bool()
                && GetWindow(self.page, GW_OWNER).ok() == Some(owner)
        }
    }
}

impl Drop for Shaded {
    fn drop(&mut self) {
        unsafe {
            if IsWindow(Some(self.page)).as_bool() {
                let _ = RemoveWindowSubclass(self.page, Some(follow_page), FOLLOW_SUBCLASS);
            }
            if IsWindow(Some(self.shade)).as_bool() {
                DestroyWindow(self.shade).ok();
            }
        }
    }
}

pub(crate) fn shade_alpha(opacity: f32) -> u8 {
    if opacity.is_nan() {
        return 0;
    }
    (opacity.clamp(0.0, 1.0) * 255.0).round() as u8
}

pub(crate) fn same_place(found: RECT, wanted: RECT) -> bool {
    (found.left - wanted.left).abs() <= PLACEMENT_SLACK
        && (found.top - wanted.top).abs() <= PLACEMENT_SLACK
        && (found.right - wanted.right).abs() <= PLACEMENT_SLACK
        && (found.bottom - wanted.bottom).abs() <= PLACEMENT_SLACK
}

fn screen_rect(owner: HWND, bounds: gpui::Bounds<gpui::DevicePixels>) -> Option<RECT> {
    let mut origin = POINT {
        x: bounds.origin.x.0,
        y: bounds.origin.y.0,
    };
    if !unsafe { ClientToScreen(owner, &mut origin) }.as_bool() {
        return None;
    }
    Some(RECT {
        left: origin.x,
        top: origin.y,
        right: origin.x.saturating_add(bounds.size.width.0),
        bottom: origin.y.saturating_add(bounds.size.height.0),
    })
}

fn owned_window_at(
    owner: HWND,
    bounds: gpui::Bounds<gpui::DevicePixels>,
    taken: &[HWND],
) -> Option<HWND> {
    if bounds.size.width.0 <= 0 || bounds.size.height.0 <= 0 {
        return None;
    }
    let wanted = screen_rect(owner, bounds)?;
    owned_windows(owner).into_iter().rev().find(|window| {
        let mut found = RECT::default();
        let visible = unsafe { IsWindowVisible(*window) }.as_bool();
        visible
            && !taken.contains(window)
            && !is_gpui_window(*window)
            && unsafe { GetWindowRect(*window, &mut found) }.is_ok()
            && same_place(found, wanted)
    })
}

fn owned_windows(owner: HWND) -> Vec<HWND> {
    unsafe extern "system" fn collect(window: HWND, found: LPARAM) -> BOOL {
        let found = unsafe { &mut *(found.0 as *mut (HWND, Vec<HWND>)) };
        if unsafe { GetWindow(window, GW_OWNER) }.ok() == Some(found.0) {
            found.1.push(window);
        }
        true.into()
    }
    let mut found = (owner, Vec::new());
    unsafe {
        EnumWindows(
            Some(collect),
            LPARAM(&mut found as *mut (HWND, Vec<HWND>) as isize),
        )
        .ok();
    }
    found.1
}

fn is_gpui_window(window: HWND) -> bool {
    let mut class = [0u16; 64];
    let length = unsafe { GetClassNameW(window, &mut class) } as usize;
    let class = String::from_utf16_lossy(class.get(..length).unwrap_or_default());
    class.starts_with("Zed::") || class.starts_with("GpuiFast::")
}

fn follow(page: HWND, shade: HWND) {
    unsafe {
        let mut place = RECT::default();
        let shown = IsWindowVisible(page).as_bool()
            && !IsIconic(page).as_bool()
            && GetWindowRect(page, &mut place).is_ok()
            && place.right > place.left
            && place.bottom > place.top;
        if !shown {
            ShowWindow(shade, SW_HIDE).ok().ok();
            return;
        }
        let copied = CreateRectRgn(0, 0, 0, 0);
        if GetWindowRgn(page, copied) == GDI_REGION_TYPE(0) {
            DeleteObject(copied.into()).ok().ok();
            SetWindowRgn(shade, None, true);
        } else if SetWindowRgn(shade, Some(copied), true) == 0 {
            DeleteObject(copied.into()).ok().ok();
        }
        let above_page = GetWindow(page, GW_HWNDPREV).ok();
        let order = match above_page {
            Some(window) if window == shade => None,
            Some(window) => Some(window),
            None => Some(HWND_TOP),
        };
        let mut flags = SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_SHOWWINDOW;
        if order.is_none() {
            flags |= SWP_NOZORDER;
        }
        SetWindowPos(
            shade,
            order,
            place.left,
            place.top,
            place.right - place.left,
            place.bottom - place.top,
            flags,
        )
        .ok();
    }
}

unsafe extern "system" fn follow_page(
    page: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    shade: usize,
) -> LRESULT {
    let result = unsafe { DefSubclassProc(page, message, wparam, lparam) };
    let shade = HWND(shade as *mut core::ffi::c_void);
    match message {
        WM_WINDOWPOSCHANGED | WM_SHOWWINDOW => follow(page, shade),
        WM_NCDESTROY => unsafe {
            let _ = RemoveWindowSubclass(page, Some(follow_page), FOLLOW_SUBCLASS);
            if IsWindow(Some(shade)).as_bool() {
                DestroyWindow(shade).ok();
            }
        },
        _ => {}
    }
    result
}

fn module_instance() -> HINSTANCE {
    let mut module = HMODULE::default();
    let address = register_shade_class as *const () as *const u16;
    unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            PCWSTR(address),
            &mut module,
        )
        .ok();
    }
    module.into()
}

fn register_shade_class(instance: HINSTANCE) {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let class = WNDCLASSW {
            lpfnWndProc: Some(shade_procedure),
            lpszClassName: SHADE_CLASS_NAME,
            hInstance: instance,
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
            hbrBackground: HBRUSH(unsafe { GetStockObject(BLACK_BRUSH) }.0),
            ..Default::default()
        };
        unsafe { RegisterClassW(&class) };
    });
}

fn forwards_to_owner(message: u32) -> bool {
    matches!(
        message,
        WM_MOUSEMOVE
            | WM_LBUTTONDOWN
            | WM_LBUTTONUP
            | WM_RBUTTONDOWN
            | WM_RBUTTONUP
            | WM_MBUTTONDOWN
            | WM_MBUTTONUP
            | WM_XBUTTONDOWN
            | WM_XBUTTONUP
    )
}

unsafe extern "system" fn shade_procedure(
    shade: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_MOUSEACTIVATE {
        return LRESULT(MA_NOACTIVATE as isize);
    }
    if forwards_to_owner(message) {
        let owner =
            HWND(unsafe { GetWindowLongPtrW(shade, GWLP_USERDATA) } as *mut core::ffi::c_void);
        if unsafe { IsWindow(Some(owner)) }.as_bool() {
            let mut point = POINT {
                x: (lparam.0 & 0xFFFF) as u16 as i16 as i32,
                y: ((lparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32,
            };
            unsafe { MapWindowPoints(Some(shade), Some(owner), std::slice::from_mut(&mut point)) };
            let moved = LPARAM(((point.y as u16 as isize) << 16) | (point.x as u16 as isize));
            return unsafe { SendMessageW(owner, message, Some(wparam), Some(moved)) };
        }
    }
    unsafe { DefWindowProcW(shade, message, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Bounds, DevicePixels, point, size};
    use std::cell::Cell;
    use windows::Win32::{
        Graphics::Dwm::DwmFlush,
        UI::Input::KeyboardAndMouse::{GetActiveWindow, GetFocus},
    };

    thread_local! {
        static OWNER_PRESSES: Cell<Option<(i32, i32)>> = const { Cell::new(None) };
    }

    unsafe extern "system" fn plain(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if message == WM_LBUTTONDOWN {
            let x = (lparam.0 & 0xFFFF) as u16 as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
            OWNER_PRESSES.with(|presses| presses.set(Some((x, y))));
            return LRESULT(0);
        }
        unsafe { DefWindowProcW(window, message, wparam, lparam) }
    }

    fn register_test_classes() {
        static ONCE: Once = Once::new();
        ONCE.call_once(|| {
            let instance = module_instance();
            for (name, brush) in [
                (w!("ForeignShadeTestOwner"), GRAY_BRUSH),
                (w!("ForeignShadeTestPage"), WHITE_BRUSH),
            ] {
                let class = WNDCLASSW {
                    lpfnWndProc: Some(plain),
                    lpszClassName: name,
                    hInstance: instance,
                    hbrBackground: HBRUSH(unsafe { GetStockObject(brush) }.0),
                    ..Default::default()
                };
                unsafe { RegisterClassW(&class) };
            }
        });
    }

    struct Scene {
        owner: HWND,
        page: HWND,
    }

    impl Drop for Scene {
        fn drop(&mut self) {
            unsafe {
                if IsWindow(Some(self.page)).as_bool() {
                    DestroyWindow(self.page).ok();
                }
                DestroyWindow(self.owner).ok();
            }
        }
    }

    const PAGE: [i32; 4] = [20, 30, 400, 300];

    fn popup(class: PCWSTR, owner: Option<HWND>, rect: [i32; 4]) -> HWND {
        unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class,
                None,
                WS_POPUP | WS_VISIBLE,
                rect[0],
                rect[1],
                rect[2],
                rect[3],
                owner,
                None,
                Some(module_instance()),
                None,
            )
            .expect("a test window")
        }
    }

    fn scene() -> Scene {
        register_test_classes();
        let owner = popup(w!("ForeignShadeTestOwner"), None, [60, 60, 480, 400]);
        unsafe {
            SetWindowPos(
                owner,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            )
            .ok();
        }
        let mut origin = POINT::default();
        unsafe { ClientToScreen(owner, &mut origin).ok().ok() };
        let page = popup(
            w!("ForeignShadeTestPage"),
            Some(owner),
            [origin.x + PAGE[0], origin.y + PAGE[1], PAGE[2], PAGE[3]],
        );
        Scene { owner, page }
    }

    fn page_shade(opacity: f32) -> ForeignWindowShade {
        shade_at(PAGE, opacity)
    }

    fn shade_at(rect: [i32; 4], opacity: f32) -> ForeignWindowShade {
        ForeignWindowShade {
            id: 7,
            bounds: Bounds {
                origin: point(DevicePixels(rect[0]), DevicePixels(rect[1])),
                size: size(DevicePixels(rect[2]), DevicePixels(rect[3])),
            },
            opacity,
        }
    }

    fn move_page(scene: &Scene, rect: [i32; 4]) {
        let mut origin = POINT::default();
        unsafe {
            ClientToScreen(scene.owner, &mut origin).ok().ok();
            SetWindowPos(
                scene.page,
                None,
                origin.x + rect[0],
                origin.y + rect[1],
                rect[2],
                rect[3],
                SWP_NOACTIVATE | SWP_NOZORDER,
            )
            .ok();
        }
    }

    fn cut(page: HWND, radius: i32) {
        unsafe {
            let region = CreateRectRgn(0, 0, PAGE[2], PAGE[3]);
            let hole = CreateRoundRectRgn(60, 40, 220, 160, radius * 2, radius * 2);
            CombineRgn(Some(region), Some(region), Some(hole), RGN_DIFF);
            DeleteObject(hole.into()).ok().ok();
            SetWindowRgn(page, Some(region), true);
        }
    }

    fn region_of(window: HWND) -> HRGN {
        let region = unsafe { CreateRectRgn(0, 0, 0, 0) };
        assert_ne!(unsafe { GetWindowRgn(window, region) }, GDI_REGION_TYPE(0));
        region
    }

    fn pump() {
        unsafe {
            let mut message = MSG::default();
            for _ in 0..4 {
                while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
                DwmFlush().ok();
            }
        }
    }

    fn rect_of(window: HWND) -> RECT {
        let mut rect = RECT::default();
        unsafe { GetWindowRect(window, &mut rect).ok() };
        rect
    }

    #[test]
    fn a_shade_is_as_dark_as_asked_and_never_more_than_opaque() {
        assert_eq!(shade_alpha(0.45), 115);
        assert_eq!(shade_alpha(0.0), 0);
        assert_eq!(shade_alpha(1.0), 255);
        assert_eq!(shade_alpha(3.0), 255);
        assert_eq!(shade_alpha(-1.0), 0);
        assert_eq!(shade_alpha(f32::NAN), 0);
    }

    #[test]
    fn a_page_within_a_pixel_of_its_slot_is_the_one_shaded() {
        let wanted = RECT {
            left: 10,
            top: 20,
            right: 110,
            bottom: 220,
        };
        assert!(same_place(wanted, wanted));
        assert!(same_place(
            RECT {
                left: 11,
                top: 19,
                right: 111,
                bottom: 219
            },
            wanted
        ));
        assert!(!same_place(RECT { left: 12, ..wanted }, wanted));
    }

    #[test]
    fn the_owned_page_at_the_slot_gets_a_layered_shade_right_above_it() {
        let scene = scene();
        cut(scene.page, 12);
        let shades = ForeignShades::default();
        shades.set(scene.owner, &[page_shade(0.45)]);
        let shade = shades.shade_of(scene.page).expect("the page is shaded");
        unsafe {
            assert_eq!(GetWindow(shade, GW_OWNER).ok(), Some(scene.page));
            let extended = GetWindowLongPtrW(shade, GWL_EXSTYLE) as u32;
            assert_ne!(extended & WS_EX_LAYERED.0, 0);
            assert_ne!(extended & WS_EX_NOACTIVATE.0, 0);
            let mut alpha = 0u8;
            let mut flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS(0);
            GetLayeredWindowAttributes(shade, None, Some(&mut alpha), Some(&mut flags))
                .expect("the shade's opacity");
            assert_eq!(alpha, 115);
            assert_eq!(GetWindow(scene.page, GW_HWNDPREV).ok(), Some(shade));
            assert_eq!(rect_of(shade), rect_of(scene.page));
            let page = region_of(scene.page);
            let copied = region_of(shade);
            assert!(
                EqualRgn(page, copied).as_bool(),
                "the shade is cut exactly like the page"
            );
            assert!(!PtInRegion(copied, 140, 100).as_bool());
            assert!(PtInRegion(copied, 10, 10).as_bool());
            DeleteObject(page.into()).ok().ok();
            DeleteObject(copied.into()).ok().ok();
        }
        shades.set(scene.owner, &[]);
        assert!(
            !unsafe { IsWindow(Some(shade)) }.as_bool(),
            "an unwanted shade is gone"
        );
    }

    #[test]
    fn rounded_cutouts_at_every_display_scale_are_copied_exactly() {
        for radius in [12, 15, 18, 24] {
            let scene = scene();
            cut(scene.page, radius);
            let shades = ForeignShades::default();
            shades.set(scene.owner, &[page_shade(0.45)]);
            let shade = shades.shade_of(scene.page).expect("the page is shaded");
            let page = region_of(scene.page);
            let copied = region_of(shade);
            assert!(
                unsafe { EqualRgn(page, copied) }.as_bool(),
                "a {radius}px rounded cutout differs between the page and its shade"
            );
            unsafe {
                DeleteObject(page.into()).ok().ok();
                DeleteObject(copied.into()).ok().ok();
            }
        }
    }

    #[test]
    fn the_shade_follows_the_page_as_it_moves_resizes_reshapes_and_hides() {
        let scene = scene();
        let shades = ForeignShades::default();
        shades.set(scene.owner, &[page_shade(0.45)]);
        let shade = shades.shade_of(scene.page).expect("the page is shaded");
        unsafe {
            SetWindowPos(
                scene.page,
                None,
                140,
                150,
                360,
                260,
                SWP_NOACTIVATE | SWP_NOZORDER,
            )
            .ok();
        }
        assert_eq!(
            rect_of(shade),
            rect_of(scene.page),
            "the shade moves and resizes with the page"
        );
        cut(scene.page, 18);
        let page = region_of(scene.page);
        let copied = region_of(shade);
        assert!(
            unsafe { EqualRgn(page, copied) }.as_bool(),
            "a new cutout reaches the shade"
        );
        unsafe {
            DeleteObject(page.into()).ok().ok();
            DeleteObject(copied.into()).ok().ok();
            ShowWindow(scene.page, SW_HIDE).ok().ok();
            assert!(
                !IsWindowVisible(shade).as_bool(),
                "a hidden page hides its shade"
            );
            ShowWindow(scene.page, SW_SHOWNOACTIVATE).ok().ok();
            assert!(IsWindowVisible(shade).as_bool());
            DestroyWindow(scene.page).ok();
            assert!(
                !IsWindow(Some(shade)).as_bool(),
                "a destroyed page takes its shade along"
            );
        }
    }

    #[test]
    fn a_window_shown_above_the_page_stays_above_its_shade() {
        let scene = scene();
        let rect = rect_of(scene.page);
        let peek = popup(
            w!("ForeignShadeTestPage"),
            Some(scene.owner),
            [rect.left + 60, rect.top + 40, 200, 160],
        );
        let shades = ForeignShades::default();
        shades.set(scene.owner, &[page_shade(0.45)]);
        let shade = shades.shade_of(scene.page).expect("the page is shaded");
        unsafe {
            assert_eq!(GetWindow(peek, GW_HWNDNEXT).ok(), Some(shade));
            assert_eq!(GetWindow(shade, GW_HWNDNEXT).ok(), Some(scene.page));
            DestroyWindow(peek).ok();
        }
    }

    #[test]
    fn a_press_on_the_shade_reaches_its_owner_without_taking_the_keyboard() {
        let scene = scene();
        let shades = ForeignShades::default();
        shades.set(scene.owner, &[page_shade(0.45)]);
        let shade = shades.shade_of(scene.page).expect("the page is shaded");
        let active = unsafe { GetActiveWindow() };
        let focus = unsafe { GetFocus() };
        let activation = unsafe {
            SendMessageW(
                shade,
                WM_MOUSEACTIVATE,
                Some(WPARAM(scene.owner.0 as usize)),
                None,
            )
        };
        assert_eq!(activation.0, MA_NOACTIVATE as isize);
        OWNER_PRESSES.with(|presses| presses.set(None));
        unsafe {
            PostMessageW(
                Some(shade),
                WM_LBUTTONDOWN,
                WPARAM(1),
                LPARAM((15 << 16) | 25),
            )
            .ok();
        }
        pump();
        assert_eq!(
            OWNER_PRESSES.with(Cell::get),
            Some((PAGE[0] + 25, PAGE[1] + 15)),
            "the press lands on the owner where it was made"
        );
        assert_eq!(unsafe { GetActiveWindow() }, active);
        assert_eq!(unsafe { GetFocus() }, focus);
    }

    #[test]
    fn a_shade_dims_the_page_on_screen_and_leaves_its_cutouts_bright() {
        let scene = scene();
        cut(scene.page, 0);
        pump();
        let at = |x: i32, y: i32| unsafe {
            let rect = rect_of(scene.page);
            let screen = GetDC(None);
            let pixel = GetPixel(screen, rect.left + x, rect.top + y);
            ReleaseDC(None, screen);
            (pixel.0 & 0xFF) as u8
        };
        let bright = at(20, 20);
        let shades = ForeignShades::default();
        shades.set(scene.owner, &[page_shade(0.45)]);
        pump();
        let dimmed = at(20, 20);
        assert!(
            bright >= 250,
            "the page is white before the shade: {bright}"
        );
        assert!(
            (130..=150).contains(&dimmed),
            "45% black over the white page reads about 140: {dimmed}"
        );
        let behind_cutout = at(140, 100);
        assert!(
            (120..=135).contains(&behind_cutout),
            "the cutout shows the owner's gray, not the shade: {behind_cutout}"
        );
    }

    #[test]
    fn a_shade_asked_for_before_its_page_arrives_binds_when_the_page_is_placed() {
        let scene = scene();
        let moved = [60, 50, 360, 280];
        let shades = ForeignShades::default();
        shades.set(scene.owner, &[shade_at(moved, 0.45)]);
        assert!(
            shades.shade_of(scene.page).is_none(),
            "no page sits at the new slot yet"
        );
        move_page(&scene, moved);
        pump();
        let shade = shades
            .shade_of(scene.page)
            .expect("the page placed at the slot is shaded without another request");
        assert_eq!(rect_of(shade), rect_of(scene.page));
    }

    #[test]
    fn a_bound_shade_stays_with_its_page_while_the_slot_moves_ahead_of_it() {
        let scene = scene();
        let shades = ForeignShades::default();
        shades.set(scene.owner, &[page_shade(0.45)]);
        let shade = shades.shade_of(scene.page).expect("the page is shaded");
        let resized = [20, 30, 520, 340];
        shades.set(scene.owner, &[shade_at(resized, 0.45)]);
        assert_eq!(
            shades.shade_of(scene.page),
            Some(shade),
            "a slot that moves before its page keeps the page's shade"
        );
        move_page(&scene, resized);
        pump();
        assert_eq!(shades.shade_of(scene.page), Some(shade));
        assert_eq!(
            rect_of(shade),
            rect_of(scene.page),
            "the shade follows the page"
        );
    }

    #[test]
    fn of_two_windows_at_the_same_place_the_lower_one_is_shaded() {
        let scene = scene();
        let rect = rect_of(scene.page);
        let peek = popup(
            w!("ForeignShadeTestPage"),
            Some(scene.owner),
            [
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
            ],
        );
        let shades = ForeignShades::default();
        shades.set(scene.owner, &[page_shade(0.45)]);
        let shade = shades
            .shade_of(scene.page)
            .expect("the page under the Peek is shaded");
        assert!(
            shades.shade_of(peek).is_none(),
            "the Peek above it stays bright"
        );
        unsafe {
            assert_eq!(GetWindow(peek, GW_HWNDNEXT).ok(), Some(shade));
            DestroyWindow(peek).ok();
        }
    }
}
