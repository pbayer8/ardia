use std::sync::Arc;

use gpui::App;

use crate::coordinator::{AppCoordinator, ShellEffect};

pub fn install(cx: &mut App, coordinator: &Arc<AppCoordinator>) {
    let weak = Arc::downgrade(coordinator);
    observe(move || {
        if let Some(coordinator) = weak.upgrade() {
            coordinator.effect(ShellEffect::SystemContrast(increase_contrast()));
            coordinator.effect(ShellEffect::SystemReduceMotion(reduce_motion()));
        }
    });
    ardia_ui::look::set_system_increase_contrast(increase_contrast(), cx);
    cx.set_reduce_motion(reduce_motion());
}

#[cfg(target_os = "macos")]
fn increase_contrast() -> bool {
    use objc2::msg_send;
    use objc2_app_kit::NSWorkspace;
    let workspace = NSWorkspace::sharedWorkspace();
    unsafe { msg_send![&*workspace, accessibilityDisplayShouldIncreaseContrast] }
}

#[cfg(not(target_os = "macos"))]
fn increase_contrast() -> bool {
    false
}

#[cfg(target_os = "macos")]
fn reduce_motion() -> bool {
    use objc2::msg_send;
    use objc2_app_kit::NSWorkspace;
    let workspace = NSWorkspace::sharedWorkspace();
    unsafe { msg_send![&*workspace, accessibilityDisplayShouldReduceMotion] }
}

#[cfg(not(target_os = "macos"))]
fn reduce_motion() -> bool {
    false
}

#[cfg(target_os = "macos")]
fn observe(changed: impl Fn() + 'static) {
    use std::ptr::NonNull;

    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::NSString;

    let workspace = NSWorkspace::sharedWorkspace();
    unsafe {
        let center: Option<Retained<AnyObject>> = msg_send![&*workspace, notificationCenter];
        let queue: Option<Retained<AnyObject>> = msg_send![class!(NSOperationQueue), mainQueue];
        let (Some(center), Some(queue)) = (center, queue) else {
            return;
        };
        let block = RcBlock::new(move |_: NonNull<AnyObject>| changed());
        let name =
            NSString::from_str("NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification");
        let nothing: *const AnyObject = std::ptr::null();
        let observer: Option<Retained<AnyObject>> = msg_send![
            &*center,
            addObserverForName: &*name,
            object: nothing,
            queue: &*queue,
            usingBlock: &*block
        ];
        std::mem::forget(observer);
        std::mem::forget(block);
    }
}

#[cfg(not(target_os = "macos"))]
fn observe(_changed: impl Fn() + 'static) {}
