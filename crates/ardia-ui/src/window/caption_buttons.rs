use ardia_state::shortcuts::Platform;
use gpui::{
    AnyElement, App, Hsla, IntoElement, KeyDownEvent, ParentElement, Styled, Window,
    WindowControlArea, div, prelude::*, rgb,
};

use crate::look::Palette;
use crate::msg::{MenuTarget, Msg};
use crate::primitives::a11y::Accessible;
use crate::primitives::controls::{keyboard_focus, presses_focused_button};
use crate::primitives::icons::{Icon, icon};
use crate::scale::px;
use crate::window::chrome::Chrome;

pub const BUTTON: f32 = 16.0;
pub const PITCH: f32 = 18.0;
pub const GLYPH: f32 = 10.0;
pub const LEAD: f32 = 7.0;
pub const CLOSE_HOVER: u32 = 0xC42B1C;
pub const CLOSE_PRESSED: u32 = 0xA8251A;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Menu,
    Minimize,
    Maximize,
    Restore,
    Close,
}

impl Control {
    pub fn area(self) -> Option<WindowControlArea> {
        match self {
            Control::Menu => None,
            Control::Minimize => Some(WindowControlArea::Min),
            Control::Maximize | Control::Restore => Some(WindowControlArea::Max),
            Control::Close => Some(WindowControlArea::Close),
        }
    }

    fn glyph(self) -> Icon {
        match self {
            Control::Menu => Icon::Ellipsis,
            Control::Minimize => Icon::Minus,
            Control::Maximize => Icon::Square,
            Control::Restore => Icon::Tabs,
            Control::Close => Icon::XMark,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Control::Menu => "Menu",
            Control::Minimize => "Minimize",
            Control::Maximize => "Maximize",
            Control::Restore => "Restore Down",
            Control::Close => "Close",
        }
    }

    pub fn selector(self) -> &'static str {
        match self {
            Control::Menu => "app-menu",
            Control::Minimize => "caption-minimize",
            Control::Maximize => "caption-maximize",
            Control::Restore => "caption-restore",
            Control::Close => "caption-close",
        }
    }
}

pub fn captions(platform: Platform, maximized: bool, full_screen: bool) -> Vec<Control> {
    if platform != Platform::Windows || full_screen {
        return Vec::new();
    }
    vec![
        Control::Minimize,
        if maximized {
            Control::Restore
        } else {
            Control::Maximize
        },
        Control::Close,
    ]
}

pub fn controls(platform: Platform, maximized: bool, full_screen: bool) -> Vec<Control> {
    let mut out = Vec::new();
    if crate::sidebar::app_menu::shown_on(platform) {
        out.push(Control::Menu);
    }
    out.extend(captions(platform, maximized, full_screen));
    out
}

pub fn control_center(first_light: [f32; 2], index: usize) -> [f32; 2] {
    [first_light[0] - LEAD + index as f32 * PITCH, first_light[1]]
}

pub fn close_hover_fill() -> Hsla {
    rgb(CLOSE_HOVER).into()
}

pub fn close_pressed_fill() -> Hsla {
    rgb(CLOSE_PRESSED).into()
}

fn placed(selector: &'static str, center: [f32; 2]) -> gpui::Div {
    div()
        .debug_selector(move || selector.into())
        .absolute()
        .left(px(center[0] - BUTTON / 2.0))
        .top(px(center[1] - BUTTON / 2.0))
}

pub type CloseWith = std::rc::Rc<dyn Fn(&mut Window, &mut App)>;

pub fn removes_the_window() -> CloseWith {
    std::rc::Rc::new(|window, _| window.remove_window())
}

pub fn press_caption(control: Control, close: &CloseWith, window: &mut Window, cx: &mut App) {
    ardia_telemetry::counts::count("caption_buttons_pressed_by_assistive_tech");
    match control {
        Control::Minimize => window.minimize_window(),
        Control::Maximize | Control::Restore => window.zoom_window(),
        Control::Close => close(window, cx),
        Control::Menu => {}
    }
}

pub fn caption_button(
    control: Control,
    center: [f32; 2],
    p: &Palette,
    close_with: CloseWith,
) -> AnyElement {
    let selector = control.selector();
    let close = control == Control::Close;
    let (hover, pressed) = if close {
        (close_hover_fill(), close_pressed_fill())
    } else {
        (p.toolbar_hover, p.toolbar_pressed)
    };
    let group = selector;
    let glyph = |color: Hsla| icon(control.glyph(), GLYPH, color);
    let button = placed(selector, center)
        .id(selector)
        .group(group)
        .a11y_button(control.label())
        .on_a11y_action(gpui::accesskit::Action::Click, move |_, window, cx| {
            press_caption(control, &close_with, window, cx)
        })
        .size(px(BUTTON))
        .rounded(px(BUTTON / 2.0))
        .flex()
        .items_center()
        .justify_center()
        .occlude()
        .hover(move |style| style.bg(hover))
        .active(move |style| style.bg(pressed));
    let button = match control.area() {
        Some(area) => button.window_control_area(area),
        None => button,
    };
    if close {
        button
            .child(
                div()
                    .id("caption-close-glyph")
                    .group_hover(group, |style| style.opacity(0.0))
                    .group_active(group, |style| style.opacity(0.0))
                    .child(glyph(p.icon)),
            )
            .child(
                div()
                    .id("caption-close-glyph-lit")
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .opacity(0.0)
                    .group_hover(group, |style| style.opacity(1.0))
                    .group_active(group, |style| style.opacity(1.0))
                    .child(glyph(gpui::white())),
            )
            .into_any_element()
    } else {
        button.child(glyph(p.icon)).into_any_element()
    }
}

pub fn caption_buttons(
    first_light: [f32; 2],
    p: &Palette,
    platform: Platform,
    maximized: bool,
    full_screen: bool,
    close: CloseWith,
) -> Vec<AnyElement> {
    captions(platform, maximized, full_screen)
        .into_iter()
        .enumerate()
        .map(|(index, control)| {
            caption_button(
                control,
                control_center(first_light, index),
                p,
                std::rc::Rc::clone(&close),
            )
        })
        .collect()
}

fn closes_the_browser_window(c: &Chrome) -> CloseWith {
    let emit = c.emit.clone();
    std::rc::Rc::new(move |window, cx| {
        emit.send(
            Msg::command(ardia_state::commands::Command::CloseWindow.id()),
            window,
            cx,
        )
    })
}

pub fn menu_anchor(center: [f32; 2], origin: [f32; 2]) -> gpui::Point<gpui::Pixels> {
    gpui::point(
        px(center[0] + origin[0] - BUTTON / 2.0),
        px(center[1] + origin[1] + BUTTON / 2.0),
    )
}

fn menu_control(
    c: &Chrome,
    center: [f32; 2],
    origin: [f32; 2],
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let id: gpui::ElementId = "app-menu-key".into();
    let focus = keyboard_focus(&id, true, window, cx);
    let emit = c.emit.clone();
    let anchor = menu_anchor(center, origin);
    placed(Control::Menu.selector(), center)
        .id(id)
        .track_focus(&focus)
        .rounded(px(BUTTON / 2.0))
        .focus(|style| style.bg(c.p.toolbar_hover))
        .on_key_down(move |event: &KeyDownEvent, window, cx| {
            if presses_focused_button(&event.keystroke) {
                cx.stop_propagation();
                emit.send(Msg::Menu(Some((MenuTarget::App, anchor))), window, cx);
            }
        })
        .child(crate::sidebar::app_menu::button(
            c,
            BUTTON,
            BUTTON / 2.0,
            GLYPH,
        ))
        .into_any_element()
}

pub fn window_controls(
    c: &Chrome,
    platform: Platform,
    maximized: bool,
    full_screen: bool,
    origin: [f32; 2],
    window: &mut Window,
    cx: &mut App,
) -> Vec<AnyElement> {
    let Some(first) = c.layout.controls else {
        return Vec::new();
    };
    let first = [first[0] - origin[0], first[1] - origin[1]];
    window_controls_at(
        c,
        first,
        platform,
        maximized,
        full_screen,
        origin,
        window,
        cx,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn window_controls_at(
    c: &Chrome,
    first: [f32; 2],
    platform: Platform,
    maximized: bool,
    full_screen: bool,
    origin: [f32; 2],
    window: &mut Window,
    cx: &mut App,
) -> Vec<AnyElement> {
    controls(platform, maximized, full_screen)
        .into_iter()
        .enumerate()
        .map(|(index, control)| {
            let center = control_center(first, index);
            if control == Control::Menu {
                menu_control(c, center, origin, window, cx)
            } else {
                caption_button(control, center, c.p, closes_the_browser_window(c))
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ardia_theme::layout::lights;

    #[test]
    fn windows_draws_the_menu_and_caption_buttons_where_the_mac_has_traffic_lights() {
        assert!(controls(Platform::Mac, false, false).is_empty());
        assert_eq!(controls(Platform::Linux, false, false), vec![Control::Menu]);
        assert_eq!(
            controls(Platform::Windows, false, false),
            vec![
                Control::Menu,
                Control::Minimize,
                Control::Maximize,
                Control::Close
            ]
        );
        assert_eq!(
            controls(Platform::Windows, true, false)[2],
            Control::Restore
        );
        assert_eq!(
            controls(Platform::Windows, false, true),
            vec![Control::Menu],
            "full screen keeps the menu and drops the caption buttons"
        );
        assert_eq!(
            controls(Platform::Windows, false, false)
                .into_iter()
                .map(Control::area)
                .collect::<Vec<_>>(),
            vec![
                None,
                Some(WindowControlArea::Min),
                Some(WindowControlArea::Max),
                Some(WindowControlArea::Close)
            ]
        );
        assert_eq!(
            [
                Control::Menu,
                Control::Minimize,
                Control::Maximize,
                Control::Restore,
                Control::Close
            ]
            .map(Control::label),
            ["Menu", "Minimize", "Maximize", "Restore Down", "Close"]
        );
    }

    #[test]
    fn the_window_controls_stay_inside_the_sidebar_and_clear_of_its_toggle() {
        let last = control_center(lights::ARC_CENTER, 3);
        let toggle_left =
            crate::sidebar::header::TOOLS_TOGGLE_X - crate::sidebar::header::TOOLS_PLATE / 2.0;
        assert!(last[0] + BUTTON / 2.0 <= toggle_left, "{last:?}");
        let first = control_center(lights::ARC_CENTER, 0);
        assert!(
            first[0] - BUTTON / 2.0 >= ardia_theme::layout::CARD_INSET,
            "{first:?}"
        );
    }

    #[test]
    fn a_peeking_horizontal_strip_makes_room_for_the_window_controls() {
        use crate::sidebar::tab_strip::{
            PEEK_CONTROLS_LEFT, PEEK_HEIGHT, peek_controls_first, peek_controls_room,
        };
        assert_eq!(peek_controls_room(0), 0.0);
        let shown = controls(Platform::Windows, false, false).len();
        let first = control_center(peek_controls_first(), 0);
        let last = control_center(peek_controls_first(), shown - 1);
        assert!(first[0] - BUTTON / 2.0 >= PEEK_CONTROLS_LEFT, "{first:?}");
        assert!(
            last[0] + BUTTON / 2.0 <= PEEK_CONTROLS_LEFT + peek_controls_room(shown),
            "{last:?}"
        );
        assert_eq!(first[1], PEEK_HEIGHT / 2.0);
    }

    #[test]
    fn a_keyboard_opened_menu_hangs_under_its_button_at_any_interface_scale() {
        let before = crate::scale::current();
        for wanted in [1.0, 1.25, 0.875] {
            crate::scale::set(wanted);
            let scale = crate::scale::current();
            let anchor = menu_anchor([30.0, 20.0], [100.0, 4.0]);
            assert_eq!(anchor.x, gpui::px((130.0 - BUTTON / 2.0) * scale));
            assert_eq!(anchor.y, gpui::px((24.0 + BUTTON / 2.0) * scale));
        }
        crate::scale::set(before);
    }

    #[gpui::test]
    fn closing_the_app_menu_any_way_gives_keyboard_focus_back(cx: &mut gpui::TestAppContext) {
        use crate::msg::{MenuTarget, Msg};
        let browser = crate::tests::support::Browser::open(cx);
        let send = |cx: &mut gpui::TestAppContext, msg: Msg| {
            browser
                .handle
                .update(cx, |view, window, cx| view.handle(msg, window, cx))
                .expect("the window is open");
            browser.redraw(cx);
            cx.run_until_parked();
        };
        let root_focused = |cx: &mut gpui::TestAppContext| {
            browser
                .handle
                .update(cx, |view, window, cx| {
                    window.focused(cx) == Some(view.focus.clone())
                })
                .expect("the window is open")
        };
        browser
            .handle
            .update(cx, |view, window, cx| window.focus(&view.focus, cx))
            .expect("the window is open");
        cx.run_until_parked();
        assert!(root_focused(cx));
        for close in [Msg::CloseOverlays, Msg::Menu(None)] {
            send(
                cx,
                Msg::Menu(Some((
                    MenuTarget::App,
                    gpui::point(gpui::px(40.0), gpui::px(40.0)),
                ))),
            );
            assert!(!root_focused(cx), "the app menu takes keyboard focus");
            send(cx, close.clone());
            assert!(root_focused(cx), "focus comes back after {close:?}");
        }
    }

    fn luminance(color: Hsla) -> f32 {
        let rgba = color.to_rgb();
        let channel = |value: f32| {
            if value <= 0.03928 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(rgba.r) + 0.7152 * channel(rgba.g) + 0.0722 * channel(rgba.b)
    }

    fn contrast(a: Hsla, b: Hsla) -> f32 {
        let (light, dark) = {
            let (a, b) = (luminance(a), luminance(b));
            if a > b { (a, b) } else { (b, a) }
        };
        (light + 0.05) / (dark + 0.05)
    }

    #[test]
    fn a_full_screen_utility_window_draws_no_caption_buttons() {
        let look = crate::look::Look::new(
            &ardia_state::BrowserState::default(),
            "utility",
            gpui::WindowAppearance::Light,
        );
        let drawn = |full_screen: bool| {
            caption_buttons(
                [0.0, 0.0],
                &look.p,
                Platform::Windows,
                false,
                full_screen,
                removes_the_window(),
            )
            .len()
        };
        assert_eq!(drawn(false), 3);
        assert_eq!(
            drawn(true),
            0,
            "full screen hides minimize, maximize and close"
        );
    }

    #[test]
    fn a_hovered_or_pressed_close_button_shows_a_white_glyph_at_readable_contrast() {
        assert!(contrast(gpui::white(), close_hover_fill()) >= 4.5);
        assert!(contrast(gpui::white(), close_pressed_fill()) >= 4.5);
    }

    #[gpui::test]
    #[cfg(not(target_os = "macos"))]
    fn the_menu_button_opens_the_app_menu_on_windows_and_linux(cx: &mut gpui::TestAppContext) {
        let browser = crate::tests::support::Browser::open(cx);
        let button = browser
            .bounds(cx, "app-menu")
            .expect("the menu button is drawn");
        let header = browser
            .bounds(cx, "sidebar-header")
            .expect("the sidebar header is drawn");
        assert!(
            header.contains(&button.center()),
            "{button:?} in {header:?}"
        );
        browser.click(cx, "app-menu");
        let menu = browser.view(cx, |view| view.ui.menu.clone());
        assert!(
            matches!(menu, Some((crate::msg::MenuTarget::App, _))),
            "the app menu opens: {menu:?}"
        );
    }

    #[gpui::test]
    #[cfg(not(target_os = "macos"))]
    fn tab_from_the_window_reaches_the_menu_button_on_windows_and_linux(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::msg::{MenuTarget, Msg};
        let browser = crate::tests::support::Browser::open(cx);
        browser.redraw(cx);
        for keys in ["tab", "shift-tab"] {
            browser
                .handle
                .update(cx, |view, window, cx| window.focus(&view.focus, cx))
                .expect("the window is open");
            cx.run_until_parked();
            let mut reached = false;
            for _ in 0..32 {
                browser.keys(cx, keys);
                browser.keys(cx, "enter");
                let menu = browser.view(cx, |view| view.ui.menu.clone());
                if matches!(menu, Some((MenuTarget::App, _))) {
                    reached = true;
                    break;
                }
                if menu.is_some() {
                    browser
                        .handle
                        .update(cx, |view, window, cx| {
                            view.handle(Msg::Menu(None), window, cx)
                        })
                        .expect("the window is open");
                    browser.redraw(cx);
                }
            }
            assert!(reached, "{keys} then Enter reaches the menu button");
            browser
                .handle
                .update(cx, |view, window, cx| {
                    view.handle(Msg::Menu(None), window, cx)
                })
                .expect("the window is open");
            browser.redraw(cx);
        }
    }

    #[gpui::test]
    #[cfg(not(target_os = "macos"))]
    fn escape_from_the_menu_button_returns_focus_to_the_page(cx: &mut gpui::TestAppContext) {
        let browser = crate::tests::support::Browser::open(cx);
        browser.redraw(cx);
        browser
            .handle
            .update(cx, |view, window, cx| window.focus(&view.focus, cx))
            .expect("the window is open");
        cx.run_until_parked();
        browser.keys(cx, "tab");
        let on_root = browser
            .handle
            .update(cx, |view, window, cx| {
                window.focused(cx) == Some(view.focus.clone())
            })
            .expect("the window is open");
        assert!(!on_root, "Tab moves focus onto a chrome control");
        let sharing = crate::tests::sharing::on("escape-from-chrome");
        browser.keys(cx, "escape");
        assert!(
            sharing.taken("page_focus_returns_to_page") >= 1,
            "Escape from a focused chrome control gives focus back to the page"
        );
    }

    #[gpui::test]
    #[cfg(target_os = "windows")]
    fn pressing_a_caption_button_never_starts_a_window_drag(cx: &mut gpui::TestAppContext) {
        let sharing = crate::tests::sharing::on("caption-buttons-no-drag");
        let browser = crate::tests::support::Browser::open(cx);
        browser.redraw(cx);
        let _ = sharing.taken("window_drags_native");
        for selector in [
            "caption-minimize",
            "caption-maximize",
            "caption-close",
            "app-menu",
        ] {
            let bounds = browser
                .bounds(cx, selector)
                .unwrap_or_else(|| panic!("{selector} is drawn"));
            let mut visual = gpui::VisualTestContext::from_window(browser.handle.into(), cx);
            visual.simulate_mouse_down(
                bounds.center(),
                gpui::MouseButton::Left,
                gpui::Modifiers::none(),
            );
            visual.simulate_mouse_up(
                bounds.center(),
                gpui::MouseButton::Left,
                gpui::Modifiers::none(),
            );
            visual.run_until_parked();
            assert_eq!(
                sharing.taken("window_drags_native"),
                0,
                "{selector} started a window drag"
            );
        }
    }
}
