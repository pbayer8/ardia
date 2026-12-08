use gpui::WindowKind;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ToplevelRole {
    pub(crate) parented: bool,
    pub(crate) dialog: bool,
    pub(crate) modal: bool,
}

impl ToplevelRole {
    pub(crate) fn of(kind: &WindowKind) -> Self {
        match kind {
            WindowKind::Floating => Self {
                parented: true,
                dialog: true,
                modal: false,
            },
            WindowKind::Dialog => Self {
                parented: true,
                dialog: true,
                modal: true,
            },
            _ => Self::default(),
        }
    }
}

pub(crate) fn floating_parent<W>(
    keyboard_focused: Option<W>,
    last_active: Option<W>,
    is_floating: impl Fn(&W) -> bool,
) -> Option<W> {
    keyboard_focused
        .filter(|window| !is_floating(window))
        .or(last_active)
}

pub(crate) fn opening_parent<W>(
    role: ToplevelRole,
    keyboard_focused: Option<W>,
    last_active: Option<W>,
    is_floating: impl Fn(&W) -> bool,
) -> Option<W> {
    if role.parented && !role.modal {
        floating_parent(keyboard_focused, last_active, is_floating)
    } else {
        keyboard_focused
    }
}

#[cfg(test)]
mod tests {
    use super::{ToplevelRole, floating_parent, opening_parent};
    use gpui::WindowKind;

    #[test]
    fn a_floating_window_is_a_parented_dialog_that_leaves_its_parent_usable() {
        assert_eq!(
            ToplevelRole::of(&WindowKind::Floating),
            ToplevelRole {
                parented: true,
                dialog: true,
                modal: false,
            }
        );
    }

    #[test]
    fn a_dialog_window_is_a_parented_modal_dialog() {
        assert_eq!(
            ToplevelRole::of(&WindowKind::Dialog),
            ToplevelRole {
                parented: true,
                dialog: true,
                modal: true,
            }
        );
    }

    #[test]
    fn a_normal_window_is_an_unparented_toplevel() {
        assert_eq!(
            ToplevelRole::of(&WindowKind::Normal),
            ToplevelRole::default()
        );
        assert_eq!(
            ToplevelRole::of(&WindowKind::PopUp),
            ToplevelRole::default()
        );
    }

    #[test]
    fn a_floating_window_follows_the_focused_ordinary_window() {
        assert_eq!(floating_parent(Some(2), Some(1), |_| false), Some(2));
    }

    #[test]
    fn a_floating_window_never_parents_to_another_floating_window() {
        let settings = 9;
        assert_eq!(
            floating_parent(Some(settings), Some(1), |window| *window == settings),
            Some(1),
            "Import opened from Settings floats over the browser window, so no two windows are transient for each other"
        );
    }

    #[test]
    fn with_nothing_focused_the_last_active_ordinary_window_is_the_parent() {
        assert_eq!(floating_parent(None, Some(1), |_| false), Some(1));
        assert_eq!(floating_parent::<u32>(None, None, |_| false), None);
    }

    #[test]
    fn a_modal_dialog_is_modal_to_the_focused_window_only() {
        let dialog = ToplevelRole::of(&WindowKind::Dialog);
        let settings = 9;
        let is_settings = |window: &i32| *window == settings;
        assert_eq!(
            opening_parent(dialog, Some(settings), Some(1), is_settings),
            Some(settings),
            "a dialog asked for from Settings is modal to Settings, not to the last active browser window"
        );
        assert_eq!(
            opening_parent(dialog, None, Some(1), |_| false),
            None,
            "with nothing focused a dialog has no parent, as before"
        );
    }

    #[test]
    fn only_a_floating_window_falls_back_to_the_last_active_window() {
        let floating = ToplevelRole::of(&WindowKind::Floating);
        let normal = ToplevelRole::of(&WindowKind::Normal);
        assert_eq!(opening_parent(floating, None, Some(1), |_| false), Some(1));
        assert_eq!(opening_parent(normal, None, Some(1), |_| false), None);
        assert_eq!(opening_parent(normal, Some(2), Some(1), |_| false), Some(2));
    }
}
