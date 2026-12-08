use ardia_engine::NativeWindowHandle;
use ardia_state::windows::WindowKind;
use ardia_ui::host::UtilityWindowKind;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowRole {
    Dialog,
    Floating,
}

impl WindowRole {
    pub const fn subrole(self) -> &'static str {
        match self {
            WindowRole::Dialog => "AXDialog",
            WindowRole::Floating => "AXSystemFloatingWindow",
        }
    }
}

pub const STANDARD_SUBROLE: &str = "AXStandardWindow";

pub fn utility_role(kind: UtilityWindowKind) -> WindowRole {
    match kind {
        UtilityWindowKind::Settings
        | UtilityWindowKind::Import
        | UtilityWindowKind::Onboarding
        | UtilityWindowKind::Intro => WindowRole::Dialog,
        UtilityWindowKind::PluginInspector => WindowRole::Floating,
    }
}

pub fn browser_role(kind: WindowKind) -> Option<WindowRole> {
    (kind == WindowKind::LittleArdia).then_some(WindowRole::Floating)
}

pub fn float_for_window_managers(window: NativeWindowHandle, role: WindowRole) {
    #[cfg(target_os = "macos")]
    mac::mark(window.0.cast(), role);
    #[cfg(not(target_os = "macos"))]
    let _ = (window, role);
}

pub fn subrole_of(window: NativeWindowHandle) -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        mac::subrole(window.0.cast())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = window;
        None
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::c_void;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicPtr, Ordering};

    use block2::{Block, RcBlock};
    use objc2::ffi;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
    use objc2::{msg_send, sel};
    use objc2_foundation::NSString;
    use parking_lot::Mutex;

    use super::WindowRole;

    static ROLE_KEY: u8 = 0;
    static HOOKED: Mutex<Vec<(usize, Imp)>> = Mutex::new(Vec::new());

    type SubroleGetter = unsafe extern "C-unwind" fn(*mut AnyObject, Sel) -> *mut AnyObject;

    fn key() -> *const c_void {
        std::ptr::addr_of!(ROLE_KEY).cast()
    }

    fn answer_for_class(class: *const AnyClass) {
        if class.is_null() {
            return;
        }
        let mut hooked = HOOKED.lock();
        if hooked.iter().any(|(c, _)| *c == class as usize) {
            return;
        }
        let selector = sel!(accessibilitySubrole);
        let method = unsafe { ffi::class_getInstanceMethod(class, selector) };
        if method.is_null() {
            return;
        }
        let Some(inherited) = (unsafe { ffi::method_getImplementation(method) }) else {
            return;
        };
        if hooked
            .iter()
            .any(|(_, imp)| std::ptr::fn_addr_eq(*imp, inherited))
        {
            return;
        }
        let types = unsafe { ffi::method_getTypeEncoding(method) };
        let original = Arc::new(AtomicPtr::new(inherited as *mut c_void));
        let fallback = Arc::clone(&original);
        let block = RcBlock::new(move |this: *mut AnyObject| -> *mut AnyObject {
            let marked = unsafe { ffi::objc_getAssociatedObject(this, key()) };
            if !marked.is_null() {
                return marked.cast_mut();
            }
            let ptr = fallback.load(Ordering::Acquire);
            if ptr.is_null() {
                return std::ptr::null_mut();
            }
            let getter: SubroleGetter = unsafe { std::mem::transmute(ptr) };
            unsafe { getter(this, selector) }
        });
        let raw_block: *const Block<dyn Fn(*mut AnyObject) -> *mut AnyObject> = &*block;
        let answered: Imp =
            unsafe { ffi::imp_implementationWithBlock(raw_block.cast_mut().cast()) };
        let added = unsafe { ffi::class_addMethod(class.cast_mut(), selector, answered, types) };
        if !added.as_bool()
            && let Some(previous) = unsafe { ffi::method_setImplementation(method, answered) }
            && !std::ptr::fn_addr_eq(previous, answered)
        {
            original.store(previous as *mut c_void, Ordering::Release);
        }
        hooked.push((class as usize, answered));
    }

    pub fn mark(window: *mut AnyObject, role: WindowRole) {
        if window.is_null() {
            return;
        }
        let value: Retained<NSString> = NSString::from_str(role.subrole());
        unsafe {
            ffi::objc_setAssociatedObject(
                window,
                key(),
                Retained::as_ptr(&value).cast_mut().cast(),
                ffi::OBJC_ASSOCIATION_RETAIN_NONATOMIC,
            );
        }
        answer_for_class(unsafe { ffi::object_getClass(window) });
    }

    pub fn subrole(window: *mut AnyObject) -> Option<String> {
        if window.is_null() {
            return None;
        }
        let value: Option<Retained<NSString>> = unsafe { msg_send![window, accessibilitySubrole] };
        value.map(|v| v.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_import_onboarding_and_intro_float_as_dialogs() {
        for kind in [
            UtilityWindowKind::Settings,
            UtilityWindowKind::Import,
            UtilityWindowKind::Onboarding,
            UtilityWindowKind::Intro,
        ] {
            assert_eq!(utility_role(kind).subrole(), "AXDialog", "{kind:?}");
        }
    }

    #[test]
    fn little_ardia_floats_and_main_windows_keep_tiling() {
        assert_eq!(
            browser_role(WindowKind::LittleArdia).map(WindowRole::subrole),
            Some("AXSystemFloatingWindow")
        );
        assert_eq!(browser_role(WindowKind::Main), None);
        assert_eq!(browser_role(WindowKind::Incognito), None);
    }
}
