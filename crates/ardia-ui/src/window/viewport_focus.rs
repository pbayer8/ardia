use ardia_state::TabId;
use gpui::{App, InteractiveElement, MouseButton, MouseDownEvent, Window};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewportFocus {
    pub focused: (TabId, Option<TabId>),
    pub activate: Option<TabId>,
}

pub fn clicked_viewport(tab: &TabId, active: Option<&TabId>, root_replaced: bool) -> ViewportFocus {
    if !root_replaced || active == Some(tab) {
        return ViewportFocus {
            focused: (tab.clone(), active.cloned()),
            activate: None,
        };
    }
    ViewportFocus {
        focused: (tab.clone(), Some(tab.clone())),
        activate: Some(tab.clone()),
    }
}

pub fn activates_on_press<E: InteractiveElement>(shell: E, tab: &TabId) -> E {
    let tab = tab.clone();
    shell.capture_any_mouse_down(
        move |event: &MouseDownEvent, window: &mut Window, cx: &mut App| {
            if event.button != MouseButton::Left {
                return;
            }
            if let Some(Some(root)) =
                window.root::<crate::window::browser_window::BrowserWindowView>()
            {
                root.update(cx, |view, cx| view.pane_focused(tab.clone(), window, cx));
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clicking_a_pane_of_a_replaced_root_makes_its_tab_the_active_tab() {
        let left = TabId::from("left");
        let right = TabId::from("right");
        let moved = clicked_viewport(&right, Some(&left), true);
        assert_eq!(moved.activate, Some(right.clone()));
        assert_eq!(
            moved.focused,
            (right.clone(), Some(right)),
            "the focus survives the activation it asked for"
        );
        let same = clicked_viewport(&left, Some(&left), true);
        assert_eq!(same.activate, None, "an active pane is left alone");
        assert_eq!(same.focused, (left.clone(), Some(left.clone())));
        let fresh = clicked_viewport(&left, None, true);
        assert_eq!(fresh.activate, Some(left));
    }

    #[test]
    fn a_side_viewport_beside_stock_content_never_steals_the_active_tab() {
        let left = TabId::from("left");
        let right = TabId::from("right");
        let side = clicked_viewport(&right, Some(&left), false);
        assert_eq!(side.activate, None);
        assert_eq!(side.focused, (right, Some(left)));
    }
}
