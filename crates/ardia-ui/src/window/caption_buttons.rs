use std::cell::Cell;

use ardia_state::settings::WindowButtons;
use ardia_state::shortcuts::Platform;
use gpui::{
    AnyElement, App, Hsla, IntoElement, KeyDownEvent, MouseButton, ParentElement, Rgba, Styled,
    Window, WindowControlArea, div, linear_color_stop, linear_gradient, prelude::*, rgb,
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
pub const LIGHT: f32 = 14.0;
pub const LIGHT_PITCH: f32 = 23.0;
pub const LIGHT_RIM: f32 = 0.5;
pub const LIGHT_MARK: f32 = 12.0;
pub const CAPTION_ROW_HEIGHT: f32 = 34.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Menu,
    Minimize,
    Maximize,
    Restore,
    Close,
    CloseLight,
    MinimizeLight,
    ZoomLight,
}

impl Control {
    pub fn area(self) -> Option<WindowControlArea> {
        match self {
            Control::Menu => None,
            Control::Minimize | Control::MinimizeLight => Some(WindowControlArea::Min),
            Control::Maximize | Control::Restore | Control::ZoomLight => {
                Some(WindowControlArea::Max)
            }
            Control::Close | Control::CloseLight => Some(WindowControlArea::Close),
        }
    }

    pub fn is_light(self) -> bool {
        matches!(
            self,
            Control::CloseLight | Control::MinimizeLight | Control::ZoomLight
        )
    }

    fn glyph(self) -> Icon {
        match self {
            Control::Menu => Icon::Ellipsis,
            Control::Minimize | Control::MinimizeLight => Icon::Minus,
            Control::Maximize | Control::ZoomLight => Icon::Square,
            Control::Restore => Icon::Tabs,
            Control::Close | Control::CloseLight => Icon::XMark,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Control::Menu => "Menu",
            Control::Minimize | Control::MinimizeLight => "Minimize",
            Control::Maximize => "Maximize",
            Control::Restore => "Restore Down",
            Control::ZoomLight => "Zoom",
            Control::Close | Control::CloseLight => "Close",
        }
    }

    pub fn selector(self) -> &'static str {
        match self {
            Control::Menu => "app-menu",
            Control::Minimize => "caption-minimize",
            Control::Maximize => "caption-maximize",
            Control::Restore => "caption-restore",
            Control::Close => "caption-close",
            Control::CloseLight => "traffic-light-close",
            Control::MinimizeLight => "traffic-light-minimize",
            Control::ZoomLight => "traffic-light-zoom",
        }
    }
}

thread_local! {
    static STYLE: Cell<WindowButtons> = const { Cell::new(WindowButtons::Native) };
}

pub fn style() -> WindowButtons {
    STYLE.with(Cell::get)
}

pub fn set_style(style: WindowButtons) -> bool {
    STYLE.with(|cell| cell.replace(style) != style)
}

pub fn style_choosable(platform: Platform) -> bool {
    platform == Platform::Linux
}

pub fn captions(platform: Platform, maximized: bool, full_screen: bool) -> Vec<Control> {
    let style = match platform {
        Platform::Windows => WindowButtons::Native,
        Platform::Linux => style(),
        Platform::Mac => return Vec::new(),
    };
    if full_screen {
        return Vec::new();
    }
    match style {
        WindowButtons::Native => vec![
            Control::Minimize,
            if maximized {
                Control::Restore
            } else {
                Control::Maximize
            },
            Control::Close,
        ],
        WindowButtons::TrafficLights => vec![
            Control::CloseLight,
            Control::MinimizeLight,
            Control::ZoomLight,
        ],
        WindowButtons::Hidden => Vec::new(),
    }
}

fn lights(shown: &[Control]) -> bool {
    shown.first().is_some_and(|control| control.is_light())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spot {
    ArcSidebar,
    DiaSidebar,
    Strip,
    Bare,
    BareToolbar,
}

impl Spot {
    pub fn of(layout: &crate::window::layout::ChromeLayout) -> Spot {
        use ardia_state::model::EffectiveLayout;
        if layout.strip.is_some() {
            Spot::Strip
        } else if layout.controls.is_none() {
            if layout.layout == EffectiveLayout::ArcSidebar {
                Spot::Bare
            } else {
                Spot::BareToolbar
            }
        } else if layout.layout == EffectiveLayout::ArcSidebar {
            Spot::ArcSidebar
        } else {
            Spot::DiaSidebar
        }
    }

    fn sidebar(self) -> bool {
        matches!(self, Spot::ArcSidebar | Spot::DiaSidebar)
    }

    fn bare(self) -> bool {
        matches!(self, Spot::Bare | Spot::BareToolbar)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Placement {
    pub spot: Vec<Control>,
    pub corner: Vec<Control>,
    pub header_menu: bool,
    pub caption_row: bool,
}

pub fn placement(platform: Platform, spot: Spot, maximized: bool, full_screen: bool) -> Placement {
    let shown = captions(platform, maximized, full_screen);
    match platform {
        Platform::Mac => Placement::default(),
        Platform::Windows => {
            let mut row = vec![Control::Menu];
            row.extend(shown.iter().copied());
            if spot.bare() {
                Placement {
                    corner: shown,
                    ..Placement::default()
                }
            } else {
                Placement {
                    spot: row,
                    ..Placement::default()
                }
            }
        }
        Platform::Linux if full_screen => Placement {
            spot: if spot.bare() {
                Vec::new()
            } else {
                vec![Control::Menu]
            },
            ..Placement::default()
        },
        Platform::Linux => linux_placement(shown, spot),
    }
}

fn linux_placement(shown: Vec<Control>, spot: Spot) -> Placement {
    let menu_row = || {
        let mut row = vec![Control::Menu];
        row.extend(shown.iter().copied());
        row
    };
    if lights(&shown) {
        let header = spot.sidebar();
        return Placement {
            spot: if spot.bare() {
                Vec::new()
            } else {
                shown.clone()
            },
            corner: if spot == Spot::Strip {
                vec![Control::Menu]
            } else {
                Vec::new()
            },
            header_menu: header,
            caption_row: spot == Spot::ArcSidebar,
        };
    }
    if shown.is_empty() {
        return Placement {
            corner: if spot == Spot::Strip {
                vec![Control::Menu]
            } else {
                Vec::new()
            },
            header_menu: spot.sidebar(),
            ..Placement::default()
        };
    }
    match spot {
        Spot::ArcSidebar => Placement {
            spot: menu_row(),
            caption_row: true,
            ..Placement::default()
        },
        Spot::Bare => Placement {
            corner: shown,
            ..Placement::default()
        },
        Spot::DiaSidebar | Spot::Strip | Spot::BareToolbar => Placement {
            corner: menu_row(),
            ..Placement::default()
        },
    }
}

pub fn controls(platform: Platform, maximized: bool, full_screen: bool) -> Vec<Control> {
    placement(platform, Spot::ArcSidebar, maximized, full_screen).spot
}

pub fn spot_controls(
    layout: &crate::window::layout::ChromeLayout,
    platform: Platform,
    maximized: bool,
    full_screen: bool,
) -> Vec<Control> {
    placement(platform, Spot::of(layout), maximized, full_screen).spot
}

pub fn corner_controls_in(
    layout: &crate::window::layout::ChromeLayout,
    platform: Platform,
    maximized: bool,
    full_screen: bool,
) -> Vec<Control> {
    placement(platform, Spot::of(layout), maximized, full_screen).corner
}

pub fn header_menu(
    layout: &crate::window::layout::ChromeLayout,
    platform: Platform,
    full_screen: bool,
) -> bool {
    placement(platform, Spot::of(layout), false, full_screen).header_menu
}

pub fn caption_row(platform: Platform, spot: Spot, full_screen: bool) -> bool {
    placement(platform, spot, false, full_screen).caption_row
}

pub fn wants_corner(platform: Platform, spot: Spot, full_screen: bool) -> bool {
    if platform == Platform::Linux {
        !placement(platform, spot, false, full_screen)
            .corner
            .is_empty()
    } else {
        spot.bare()
    }
}

pub fn menu_shown(platform: Platform, spot: Spot, full_screen: bool) -> bool {
    placement(platform, spot, false, full_screen)
        .spot
        .contains(&Control::Menu)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    pub button: f32,
    pub height: f32,
    pub pitch: f32,
    pub lead: f32,
    pub glyph: f32,
    pub radius: f32,
}

pub const CAPTION_METRICS: Metrics = Metrics {
    button: BUTTON,
    height: BUTTON,
    pitch: PITCH,
    lead: LEAD,
    glyph: GLYPH,
    radius: BUTTON / 2.0,
};

pub const LINUX_METRICS: Metrics = Metrics {
    button: 30.0,
    height: 28.0,
    pitch: 33.0,
    lead: -2.0,
    glyph: 13.0,
    radius: 7.0,
};

pub const LIGHT_METRICS: Metrics = Metrics {
    button: LIGHT,
    height: LIGHT,
    pitch: LIGHT_PITCH,
    lead: 0.0,
    glyph: LIGHT_MARK,
    radius: LIGHT / 2.0,
};

pub fn metrics_of(platform: Platform) -> Metrics {
    if lights(&captions(platform, false, false)) {
        LIGHT_METRICS
    } else {
        caption_metrics_of(platform)
    }
}

pub fn caption_metrics_of(platform: Platform) -> Metrics {
    if platform == Platform::Linux {
        LINUX_METRICS
    } else {
        CAPTION_METRICS
    }
}

pub fn corner_metrics() -> Metrics {
    caption_metrics_of(platform())
}

pub fn spot_metrics() -> Metrics {
    metrics_of(platform())
}

pub fn control_center(first_light: [f32; 2], index: usize) -> [f32; 2] {
    let row = spot_metrics();
    [
        first_light[0] - row.lead + index as f32 * row.pitch,
        first_light[1],
    ]
}

pub fn close_hover_fill() -> Hsla {
    rgb(CLOSE_HOVER).into()
}

pub fn close_pressed_fill() -> Hsla {
    rgb(CLOSE_PRESSED).into()
}

fn placed_sized(selector: &'static str, center: [f32; 2], width: f32, height: f32) -> gpui::Div {
    div()
        .debug_selector(move || selector.into())
        .absolute()
        .left(px(center[0] - width / 2.0))
        .top(px(center[1] - height / 2.0))
}

pub type CloseWith = std::rc::Rc<dyn Fn(&mut Window, &mut App)>;

pub fn removes_the_window() -> CloseWith {
    std::rc::Rc::new(|window, _| window.remove_window())
}

pub fn press_caption(control: Control, close: &CloseWith, window: &mut Window, cx: &mut App) {
    ardia_telemetry::counts::count("caption_buttons_pressed_by_assistive_tech");
    act(control, close, window, cx);
}

fn act(control: Control, close: &CloseWith, window: &mut Window, cx: &mut App) {
    match control {
        Control::Minimize | Control::MinimizeLight => window.minimize_window(),
        Control::Maximize | Control::Restore | Control::ZoomLight => window.zoom_window(),
        Control::Close | Control::CloseLight => close(window, cx),
        Control::Menu => {}
    }
}

fn clicked_by_the_app(platform: Platform) -> bool {
    platform != Platform::Windows
}

fn takes_clicks(
    this: gpui::Stateful<gpui::Div>,
    control: Control,
    close_with: CloseWith,
) -> gpui::Stateful<gpui::Div> {
    if !clicked_by_the_app(platform()) {
        return this;
    }
    this.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, window, cx| {
            ardia_telemetry::counts::count("window_buttons_pressed");
            act(control, &close_with, window, cx);
        })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CaptionInk {
    pub icon: Hsla,
    pub hover: Hsla,
    pub pressed: Hsla,
}

impl CaptionInk {
    pub fn of_palette(p: &Palette) -> CaptionInk {
        CaptionInk {
            icon: p.icon,
            hover: p.toolbar_hover,
            pressed: p.toolbar_pressed,
        }
    }

    pub fn of_toolbar(ink: &crate::content::toolbar::ToolbarInk) -> CaptionInk {
        CaptionInk {
            icon: ink.icon,
            hover: ink.hover,
            pressed: ink.pressed,
        }
    }
}

pub fn corner_caption_ink(
    toolbar: &crate::content::toolbar::ToolbarInk,
    on_plate: bool,
    p: &Palette,
) -> CaptionInk {
    if on_plate {
        CaptionInk::of_palette(p)
    } else {
        CaptionInk::of_toolbar(toolbar)
    }
}

pub fn caption_button(
    control: Control,
    center: [f32; 2],
    p: &Palette,
    close_with: CloseWith,
) -> AnyElement {
    if control.is_light() {
        return traffic_light(control, center, p.dark, close_with);
    }
    inked_caption_button(
        control,
        center,
        CaptionInk::of_palette(p),
        caption_metrics_of(platform()),
        close_with,
    )
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LightArt {
    pub top: Rgba,
    pub bottom: Rgba,
    pub rim: Rgba,
}

const fn srgb(r: f32, g: f32, b: f32) -> Rgba {
    Rgba { r, g, b, a: 1.0 }
}

pub fn light_art(control: Control, dark: bool) -> LightArt {
    match (control, dark) {
        (Control::CloseLight, false) => LightArt {
            top: srgb(0.9216, 0.4627, 0.4118),
            bottom: srgb(0.8824, 0.5098, 0.4784),
            rim: srgb(0.8235, 0.3569, 0.3176),
        },
        (Control::MinimizeLight, false) => LightArt {
            top: srgb(0.9412, 0.7294, 0.3020),
            bottom: srgb(0.9412, 0.7922, 0.3569),
            rim: srgb(0.8000, 0.5882, 0.2235),
        },
        (_, false) => LightArt {
            top: srgb(0.4902, 0.7961, 0.2863),
            bottom: srgb(0.6118, 0.7882, 0.4588),
            rim: srgb(0.4000, 0.6314, 0.2588),
        },
        (Control::CloseLight, true) => LightArt {
            top: srgb(0.9059, 0.4353, 0.3843),
            bottom: srgb(0.9961, 0.6275, 0.5882),
            rim: srgb(0.8863, 0.3882, 0.3333),
        },
        (Control::MinimizeLight, true) => LightArt {
            top: srgb(0.9412, 0.7216, 0.2157),
            bottom: srgb(1.0, 0.9569, 0.4471),
            rim: srgb(0.9529, 0.7451, 0.0196),
        },
        (_, true) => LightArt {
            top: srgb(0.4314, 0.7608, 0.2667),
            bottom: srgb(0.5961, 0.9216, 0.4706),
            rim: srgb(0.3490, 0.7333, 0.0510),
        },
    }
}

fn light_mark(control: Control) -> &'static str {
    match control {
        Control::CloseLight => "×",
        Control::MinimizeLight => "−",
        _ => "+",
    }
}

pub fn traffic_light(
    control: Control,
    center: [f32; 2],
    dark: bool,
    close_with: CloseWith,
) -> AnyElement {
    let selector = control.selector();
    let art = light_art(control, dark);
    let pressed_with = std::rc::Rc::clone(&close_with);
    let light = placed_sized(selector, center, LIGHT, LIGHT)
        .id(selector)
        .group(selector)
        .a11y_button(control.label())
        .on_a11y_action(gpui::accesskit::Action::Click, move |_, window, cx| {
            press_caption(control, &pressed_with, window, cx)
        })
        .size(px(LIGHT))
        .rounded(px(LIGHT / 2.0))
        .border(px(LIGHT_RIM))
        .border_color(art.rim)
        .bg(linear_gradient(
            180.0,
            linear_color_stop(art.top, 0.0),
            linear_color_stop(art.bottom, 1.0),
        ))
        .flex()
        .items_center()
        .justify_center()
        .occlude();
    takes_clicks(light, control, close_with)
        .child(
            div()
                .id("traffic-light-mark")
                .text_size(px(LIGHT_MARK))
                .line_height(px(LIGHT))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(gpui::hsla(0.0, 0.0, 0.0, 0.65))
                .opacity(0.0)
                .group_hover(selector, |style| style.opacity(1.0))
                .child(light_mark(control)),
        )
        .into_any_element()
}

pub fn inked_caption_button(
    control: Control,
    center: [f32; 2],
    ink: CaptionInk,
    m: Metrics,
    close_with: CloseWith,
) -> AnyElement {
    let selector = control.selector();
    let close = control == Control::Close;
    let (hover, pressed) = if close {
        (close_hover_fill(), close_pressed_fill())
    } else {
        (ink.hover, ink.pressed)
    };
    let group = selector;
    let glyph = |color: Hsla| icon(control.glyph(), m.glyph, color);
    let pressed_with = std::rc::Rc::clone(&close_with);
    let button = placed_sized(selector, center, m.button, m.height)
        .id(selector)
        .group(group)
        .a11y_button(control.label())
        .on_a11y_action(gpui::accesskit::Action::Click, move |_, window, cx| {
            press_caption(control, &pressed_with, window, cx)
        })
        .w(px(m.button))
        .h(px(m.height))
        .rounded(px(m.radius))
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
    let button = takes_clicks(button, control, close_with);
    if close {
        button
            .child(
                div()
                    .id("caption-close-glyph")
                    .group_hover(group, |style| style.opacity(0.0))
                    .group_active(group, |style| style.opacity(0.0))
                    .child(glyph(ink.icon)),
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
        button.child(glyph(ink.icon)).into_any_element()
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
    let shown = captions(platform, maximized, full_screen);
    let m = utility_metrics(&shown, platform);
    shown
        .into_iter()
        .enumerate()
        .map(|(index, control)| {
            let center = [
                first_light[0] - m.lead + index as f32 * m.pitch,
                first_light[1],
            ];
            let close = std::rc::Rc::clone(&close);
            if control.is_light() {
                traffic_light(control, center, p.dark, close)
            } else {
                inked_caption_button(control, center, CaptionInk::of_palette(p), m, close)
            }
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

pub const CORNER_INSET: f32 = 8.0;
pub const CORNER_GAP: f32 = 4.0;
pub const CORNER_PLATE_PAD: f32 = 3.0;

pub fn corner_first(corner: [f32; 2], count: usize) -> [f32; 2] {
    let m = corner_metrics();
    let last = corner[0] - CORNER_INSET - m.button / 2.0;
    [last - count.saturating_sub(1) as f32 * m.pitch, corner[1]]
}

pub fn corner_room(count: usize) -> f32 {
    let m = corner_metrics();
    if count == 0 {
        0.0
    } else {
        CORNER_INSET + m.button + (count - 1) as f32 * m.pitch + CORNER_GAP
    }
}

pub fn toolbar_corner_room(
    layout: &crate::window::layout::ChromeLayout,
    platform: Platform,
    pane_right: f32,
) -> f32 {
    if layout.caption_corner.is_none()
        || corner_in_strip(layout)
        || pane_right < layout.card.w - 0.5
    {
        return 0.0;
    }
    corner_room(corner_controls_in(layout, platform, false, false).len())
}

pub fn corner_in_strip(layout: &crate::window::layout::ChromeLayout) -> bool {
    layout
        .caption_corner
        .is_some_and(|corner| layout.strip.is_some() && corner[1] < layout.card.y)
}

pub fn strip_corner_room(layout: &crate::window::layout::ChromeLayout, platform: Platform) -> f32 {
    if corner_in_strip(layout) {
        corner_room(corner_controls_in(layout, platform, false, false).len())
    } else {
        0.0
    }
}

pub fn strip_slot_empty(platform: Platform, full_screen: bool) -> bool {
    platform == Platform::Linux
        && placement(platform, Spot::Strip, false, full_screen)
            .spot
            .is_empty()
}

pub fn bar_trailing_edge(
    layout: &crate::window::layout::ChromeLayout,
    platform: Platform,
    bar_width: f32,
    edge: f32,
) -> f32 {
    edge + toolbar_corner_room(layout, platform, bar_width)
}

pub const MOST_CONTROLS: usize = 4;

pub fn controls_on_screen(
    first_light: [f32; 2],
    window_width: f32,
    spot: Spot,
    full_screen: bool,
) -> bool {
    let platform = platform();
    let count = if platform == Platform::Linux {
        placement(platform, spot, false, full_screen).spot.len()
    } else {
        MOST_CONTROLS
    };
    if count == 0 {
        return true;
    }
    let m = if count == 1 && platform == Platform::Linux {
        caption_metrics_of(platform)
    } else {
        spot_metrics()
    };
    let first = control_center(first_light, 0);
    let last = control_center(first_light, count - 1);
    let half = m.button / 2.0;
    first[0] - half >= 0.0 && last[0] + half <= window_width
}

fn utility_metrics(shown: &[Control], platform: Platform) -> Metrics {
    if lights(shown) {
        LIGHT_METRICS
    } else {
        caption_metrics_of(platform)
    }
}

pub fn utility_row_right(first_light: [f32; 2], platform: Platform) -> f32 {
    let shown = captions(platform, false, false);
    if shown.is_empty() {
        return 0.0;
    }
    let m = utility_metrics(&shown, platform);
    first_light[0] - m.lead + (shown.len() - 1) as f32 * m.pitch + m.button / 2.0
}

#[cfg(test)]
thread_local! {
    static PLATFORM_FOR_TESTS: std::cell::Cell<Option<Platform>> =
        const { std::cell::Cell::new(None) };
}

#[cfg(test)]
pub fn draw_as(platform: Option<Platform>) {
    PLATFORM_FOR_TESTS.with(|cell| cell.set(platform));
}

pub fn platform() -> Platform {
    #[cfg(test)]
    if let Some(platform) = PLATFORM_FOR_TESTS.with(std::cell::Cell::get) {
        return platform;
    }
    Platform::current()
}

pub fn corner_left(
    layout: &crate::window::layout::ChromeLayout,
    platform: Platform,
) -> Option<f32> {
    let corner = layout.caption_corner?;
    let count = corner_controls_in(layout, platform, false, false).len();
    (count > 0).then(|| corner_first(corner, count)[0] - corner_metrics().button / 2.0)
}

pub const CAPTION_COUNT: usize = 3;

pub fn corner_floor() -> f32 {
    let m = corner_metrics();
    let most = if platform() == Platform::Linux {
        CAPTION_COUNT + 1
    } else {
        CAPTION_COUNT
    };
    CORNER_INSET + m.button + (most - 1) as f32 * m.pitch
}

pub fn corner_plate(
    layout: &crate::window::layout::ChromeLayout,
    count: usize,
) -> Option<crate::window::layout::Rect> {
    let corner = layout.caption_corner?;
    if count == 0 {
        return None;
    }
    let first = corner_first(corner, count);
    let m = corner_metrics();
    let top = corner[1] - m.height / 2.0 - CORNER_PLATE_PAD;
    let bottom = corner[1] + m.height / 2.0 + CORNER_PLATE_PAD;
    if layout.card.y + layout.toolbar >= bottom {
        return None;
    }
    let left = first[0] - m.button / 2.0 - CORNER_PLATE_PAD;
    let right = corner[0] - CORNER_INSET + CORNER_PLATE_PAD;
    Some(crate::window::layout::Rect::new(
        left,
        top,
        right - left,
        bottom - top,
    ))
}

pub fn corner_captions(
    c: &Chrome,
    platform: Platform,
    maximized: bool,
    full_screen: bool,
    window: &mut Window,
    cx: &mut App,
) -> Vec<AnyElement> {
    let Some(corner) = c.layout.caption_corner else {
        return Vec::new();
    };
    let shown = corner_controls_in(c.layout, platform, maximized, full_screen);
    let first = corner_first(corner, shown.len());
    let plate = corner_plate(c.layout, shown.len()).map(|rect| {
        let radius = rect.h / 2.0;
        div()
            .debug_selector(|| "caption-corner-plate".into())
            .absolute()
            .left(px(rect.x))
            .top(px(rect.y))
            .w(px(rect.w))
            .h(px(rect.h))
            .rounded(px(radius))
            .bg(c.p.card)
            .occlude()
            .window_control_area(WindowControlArea::Drag)
            .child(crate::content::web_slot::page_hole(radius))
            .into_any_element()
    });
    if shown.is_empty() {
        return Vec::new();
    }
    let ink = corner_caption_ink(
        &crate::content::toolbar::corner_ink(c),
        plate.is_some(),
        c.p,
    );
    let m = corner_metrics();
    let left = first[0] - m.button / 2.0;
    let top = first[1] - m.height / 2.0;
    let menu_look = MenuLook {
        icon: if shown.len() == 1 {
            Icon::LineThree
        } else {
            Icon::Ellipsis
        },
        ..MenuLook::of(m)
    };
    let group = div()
        .debug_selector(|| "caption-corner".into())
        .absolute()
        .left(px(left))
        .top(px(top))
        .w(px(corner[0] - CORNER_INSET - left))
        .h(px(m.height))
        .children(shown.into_iter().enumerate().map(|(index, control)| {
            let center = [m.button / 2.0 + index as f32 * m.pitch, m.height / 2.0];
            if control == Control::Menu {
                menu_element(c.emit, c.p, menu_look, center, [left, top], window, cx)
            } else {
                inked_caption_button(control, center, ink, m, closes_the_browser_window(c))
            }
        }))
        .into_any_element();
    plate.into_iter().chain([group]).collect()
}

pub fn menu_anchor(center: [f32; 2], origin: [f32; 2]) -> gpui::Point<gpui::Pixels> {
    sized_menu_anchor(center, origin, BUTTON, BUTTON)
}

fn sized_menu_anchor(
    center: [f32; 2],
    origin: [f32; 2],
    width: f32,
    height: f32,
) -> gpui::Point<gpui::Pixels> {
    gpui::point(
        px(center[0] + origin[0] - width / 2.0),
        px(center[1] + origin[1] + height / 2.0),
    )
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MenuLook {
    pub icon: Icon,
    pub size: f32,
    pub height: f32,
    pub radius: f32,
    pub glyph: f32,
}

impl MenuLook {
    pub fn of(m: Metrics) -> MenuLook {
        MenuLook {
            icon: Icon::Ellipsis,
            size: m.button,
            height: m.height,
            radius: m.radius,
            glyph: m.glyph,
        }
    }
}

fn menu_control(
    c: &Chrome,
    m: Metrics,
    center: [f32; 2],
    origin: [f32; 2],
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    menu_element(c.emit, c.p, MenuLook::of(m), center, origin, window, cx)
}

fn menu_element(
    emit: &crate::msg::Emit,
    p: &Palette,
    look: MenuLook,
    center: [f32; 2],
    origin: [f32; 2],
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let id: gpui::ElementId = "app-menu-key".into();
    let focus = keyboard_focus(&id, true, window, cx);
    let opens = emit.clone();
    let laid_out = sized_menu_anchor(center, origin, look.size, look.height);
    let drawn: std::rc::Rc<Cell<Option<gpui::Bounds<gpui::Pixels>>>> = std::rc::Rc::default();
    let measured = std::rc::Rc::clone(&drawn);
    let hover = p.toolbar_hover;
    placed_sized(Control::Menu.selector(), center, look.size, look.height)
        .id(id)
        .track_focus(&focus)
        .rounded(px(look.radius))
        .focus(move |style| style.bg(hover))
        .on_key_down(move |event: &KeyDownEvent, window, cx| {
            if presses_focused_button(&event.keystroke) {
                cx.stop_propagation();
                let anchor = drawn.get().map_or(laid_out, |bounds| {
                    gpui::point(bounds.left(), bounds.bottom())
                });
                opens.send(Msg::Menu(Some((MenuTarget::App, anchor))), window, cx);
            }
        })
        .child(
            gpui::canvas(
                move |bounds, _, _| measured.set(Some(bounds)),
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
        .flex()
        .items_center()
        .justify_center()
        .child(crate::sidebar::app_menu::button(
            emit,
            p,
            look.icon,
            look.size.min(look.height),
            look.radius,
            look.glyph,
        ))
        .into_any_element()
}

#[derive(IntoElement)]
pub struct HeaderMenu {
    pub emit: crate::msg::Emit,
    pub p: Palette,
    pub look: MenuLook,
    pub center: [f32; 2],
    pub origin: [f32; 2],
}

impl RenderOnce for HeaderMenu {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        menu_element(
            &self.emit,
            &self.p,
            self.look,
            self.center,
            self.origin,
            window,
            cx,
        )
    }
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
    draw_controls(
        c,
        first,
        spot_controls(c.layout, platform, maximized, full_screen),
        origin,
        window,
        cx,
    )
}

pub fn strip_peek_controls(
    platform: Platform,
    maximized: bool,
    full_screen: bool,
    corner_holds_captions: bool,
) -> Vec<Control> {
    let cornered = if corner_holds_captions {
        placement(platform, Spot::BareToolbar, maximized, full_screen).corner
    } else {
        Vec::new()
    };
    let strip = placement(platform, Spot::Strip, maximized, full_screen);
    let mut out: Vec<Control> = strip
        .spot
        .into_iter()
        .filter(|control| !cornered.contains(control) || *control == Control::Menu)
        .collect();
    if strip.corner.contains(&Control::Menu)
        && !cornered.contains(&Control::Menu)
        && !out.contains(&Control::Menu)
    {
        out.push(Control::Menu);
    }
    out
}

#[allow(clippy::too_many_arguments)]
pub fn strip_peek_window_controls(
    c: &Chrome,
    first: [f32; 2],
    platform: Platform,
    maximized: bool,
    full_screen: bool,
    origin: [f32; 2],
    window: &mut Window,
    cx: &mut App,
) -> Vec<AnyElement> {
    draw_controls(
        c,
        first,
        strip_peek_controls(
            platform,
            maximized,
            full_screen,
            c.layout.caption_corner.is_some(),
        ),
        origin,
        window,
        cx,
    )
}

pub fn strip_body_right(
    layout: &crate::window::layout::ChromeLayout,
    platform: Platform,
    body_right: f32,
    pad: f32,
) -> f32 {
    corner_left(layout, platform).map_or(pad, |left| pad.max(body_right - left + CORNER_GAP))
}

fn draw_controls(
    c: &Chrome,
    first: [f32; 2],
    shown: Vec<Control>,
    origin: [f32; 2],
    window: &mut Window,
    cx: &mut App,
) -> Vec<AnyElement> {
    shown
        .into_iter()
        .enumerate()
        .map(|(index, control)| {
            let center = control_center(first, index);
            if control == Control::Menu {
                menu_control(
                    c,
                    caption_metrics_of(platform()),
                    center,
                    origin,
                    window,
                    cx,
                )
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

    struct Pinned(WindowButtons);

    impl Pinned {
        fn on(platform: Platform) -> Pinned {
            draw_as(Some(platform));
            Pinned(style())
        }
    }

    impl Drop for Pinned {
        fn drop(&mut self) {
            draw_as(None);
            set_style(self.0);
        }
    }

    #[test]
    fn linux_places_each_window_buttons_style_like_0_2_50_and_others_ignore_the_choice() {
        use Control::*;
        let _linux = Pinned::on(Platform::Linux);
        let menu_captions = vec![Menu, Minimize, Maximize, Close];
        let lights_set = vec![CloseLight, MinimizeLight, ZoomLight];
        let spots = [
            Spot::ArcSidebar,
            Spot::DiaSidebar,
            Spot::Strip,
            Spot::Bare,
            Spot::BareToolbar,
        ];
        for style in [
            WindowButtons::Native,
            WindowButtons::TrafficLights,
            WindowButtons::Hidden,
        ] {
            set_style(style);
            for spot in spots {
                assert_eq!(
                    placement(Platform::Mac, spot, false, false),
                    Placement::default()
                );
                let windows = placement(Platform::Windows, spot, false, false);
                if spot.bare() {
                    assert_eq!(windows.corner, vec![Minimize, Maximize, Close]);
                    assert!(windows.spot.is_empty());
                } else {
                    assert_eq!(windows.spot, menu_captions, "{style:?} {spot:?}");
                    assert!(windows.corner.is_empty());
                }
                assert!(!windows.header_menu && !windows.caption_row);
                assert_eq!(wants_corner(Platform::Windows, spot, false), spot.bare());
                assert_eq!(wants_corner(Platform::Mac, spot, false), spot.bare());
                let linux = placement(Platform::Linux, spot, false, false);
                let sidebar = matches!(spot, Spot::ArcSidebar | Spot::DiaSidebar);
                let case = format!("{style:?} {spot:?}");
                match style {
                    WindowButtons::Native if spot == Spot::ArcSidebar => {
                        assert_eq!(linux.spot, menu_captions, "{case}");
                        assert!(linux.corner.is_empty() && linux.caption_row, "{case}");
                    }
                    WindowButtons::Native if spot == Spot::Bare => {
                        assert!(linux.spot.is_empty(), "{case}");
                        assert_eq!(linux.corner, vec![Minimize, Maximize, Close], "{case}");
                        assert!(!linux.caption_row, "{case}");
                    }
                    WindowButtons::Native => {
                        assert!(linux.spot.is_empty(), "{case}");
                        assert_eq!(linux.corner, menu_captions, "{case}");
                        assert!(!linux.caption_row, "{case}");
                    }
                    WindowButtons::TrafficLights => {
                        assert_eq!(linux.caption_row, spot == Spot::ArcSidebar, "{case}");
                        let spot_lights = if spot.bare() {
                            Vec::new()
                        } else {
                            lights_set.clone()
                        };
                        assert_eq!(linux.spot, spot_lights, "{case}");
                        assert_eq!(linux.header_menu, sidebar, "{case}");
                        assert_eq!(
                            linux.corner,
                            if spot == Spot::Strip {
                                vec![Menu]
                            } else {
                                Vec::new()
                            },
                            "{case}"
                        );
                    }
                    WindowButtons::Hidden => {
                        assert!(linux.spot.is_empty(), "{case}");
                        assert_eq!(linux.header_menu, sidebar, "{case}");
                        assert_eq!(
                            linux.corner,
                            if spot == Spot::Strip {
                                vec![Menu]
                            } else {
                                Vec::new()
                            },
                            "{case}"
                        );
                    }
                }
                assert!(!linux.header_menu || linux.corner.is_empty(), "{case}");
                let keeps_toolbar_menu =
                    style == WindowButtons::Native && spot == Spot::BareToolbar;
                assert_eq!(
                    linux.header_menu || linux.spot.contains(&Menu) || linux.corner.contains(&Menu),
                    !spot.bare() || keeps_toolbar_menu,
                    "{case}: no floating menu when bare"
                );
                let full_screen = placement(Platform::Linux, spot, false, true);
                assert_eq!(
                    full_screen,
                    Placement {
                        spot: if spot.bare() { Vec::new() } else { vec![Menu] },
                        ..Placement::default()
                    },
                    "{case}: full screen keeps only the menu, where it was before"
                );
            }
            assert_eq!(
                placement(Platform::Linux, Spot::Bare, true, false)
                    .corner
                    .contains(&Restore),
                style == WindowButtons::Native,
                "{style:?}"
            );
            assert_eq!(
                metrics_of(Platform::Linux),
                if style == WindowButtons::TrafficLights {
                    LIGHT_METRICS
                } else {
                    LINUX_METRICS
                }
            );
        }
        assert_eq!(
            [CloseLight, MinimizeLight, ZoomLight].map(Control::area),
            [
                Some(WindowControlArea::Close),
                Some(WindowControlArea::Min),
                Some(WindowControlArea::Max)
            ]
        );
    }

    #[test]
    fn traffic_lights_sit_where_the_mac_draws_them_clear_of_the_sidebar_toggle() {
        let _linux = Pinned::on(Platform::Linux);
        set_style(WindowButtons::TrafficLights);
        for (index, mac) in lights::DIA_SIDEBAR_CENTERS.iter().enumerate() {
            let light = control_center(lights::DIA_SIDEBAR_CENTERS[0], index);
            assert!((light[0] - mac[0]).abs() < 0.01, "{light:?} vs {mac:?}");
        }
        let last = control_center(lights::ARC_CENTER, 2);
        let toggle_left =
            crate::sidebar::header::TOOLS_TOGGLE_X - crate::sidebar::header::TOOLS_PLATE / 2.0;
        assert!(last[0] + LIGHT / 2.0 <= toggle_left, "{last:?}");
    }

    #[test]
    fn linux_layouts_keep_the_corner_only_where_its_style_puts_buttons() {
        use ardia_state::model::EffectiveLayout;
        let _linux = Pinned::on(Platform::Linux);
        for style in [
            WindowButtons::Native,
            WindowButtons::TrafficLights,
            WindowButtons::Hidden,
        ] {
            set_style(style);
            for kind in [EffectiveLayout::Sidebar, EffectiveLayout::ArcSidebar] {
                let docked = hidden_layout(kind, 1.0, 0.0, true);
                assert!(docked.controls.is_some(), "{style:?} {kind:?}");
                let cornered = style == WindowButtons::Native && kind == EffectiveLayout::Sidebar;
                assert_eq!(
                    docked.caption_corner.is_some(),
                    cornered,
                    "{style:?} {kind:?}"
                );
                let room = toolbar_corner_room(&docked, Platform::Linux, docked.card.w);
                assert_eq!(
                    room,
                    if cornered { corner_room(4) } else { 0.0 },
                    "{style:?} {kind:?}"
                );
                let caption_row =
                    style != WindowButtons::Hidden && kind == EffectiveLayout::ArcSidebar;
                if kind == EffectiveLayout::ArcSidebar {
                    assert_eq!(
                        docked.header,
                        ardia_theme::layout::sidebar::HEADER
                            + if caption_row { CAPTION_ROW_HEIGHT } else { 0.0 },
                        "{style:?}"
                    );
                }
                let hidden = hidden_layout(kind, 0.0, 0.0, true);
                assert_eq!(
                    hidden.caption_corner.is_some(),
                    style == WindowButtons::Native,
                    "{style:?} {kind:?}: only native keeps min/max/close in the corner"
                );
                if kind == EffectiveLayout::Sidebar {
                    let peeking = hidden_layout(kind, 0.0, 1.0, true);
                    assert_eq!(
                        toolbar_corner_room(&hidden, Platform::Linux, hidden.card.w),
                        toolbar_corner_room(&peeking, Platform::Linux, peeking.card.w),
                        "{style:?}: toolbar corner room stays steady across sidebar peek"
                    );
                    assert_eq!(
                        toolbar_corner_room(&hidden, Platform::Linux, hidden.card.w),
                        room,
                        "{style:?}: toolbar corner room stays steady when sidebar hides"
                    );
                }
            }
        }
    }

    #[test]
    fn windows_draws_the_menu_and_caption_buttons_where_the_mac_has_traffic_lights() {
        assert!(controls(Platform::Mac, false, false).is_empty());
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
        let _windows = Pinned::on(Platform::Windows);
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

    fn hidden_layout(
        kind: ardia_state::model::EffectiveLayout,
        dock: f32,
        peek: f32,
        has_sidebar: bool,
    ) -> crate::window::layout::ChromeLayout {
        crate::window::layout::chrome_layout(crate::window::layout::LayoutInput {
            dock,
            peek,
            has_sidebar,
            ..input_of(kind)
        })
    }

    #[test]
    fn a_hidden_sidebar_puts_the_caption_buttons_in_the_top_right_corner() {
        let _windows = Pinned::on(Platform::Windows);
        use ardia_state::model::EffectiveLayout;
        for (kind, has_sidebar) in [
            (EffectiveLayout::Sidebar, true),
            (EffectiveLayout::ArcSidebar, true),
            (EffectiveLayout::TopStrip, false),
            (EffectiveLayout::Sidebar, false),
        ] {
            let layout = hidden_layout(kind, 0.0, 0.0, has_sidebar);
            assert_eq!(layout.controls, None, "{kind:?}: no sidebar holds them");
            let corner = layout
                .caption_corner
                .unwrap_or_else(|| panic!("{kind:?}: the caption buttons keep a spot"));
            let count = captions(Platform::Windows, false, false).len();
            let first = corner_first(corner, count);
            let last = [first[0] + (count - 1) as f32 * PITCH, first[1]];
            let card = layout.card;
            assert!(
                (card.right() - (last[0] + BUTTON / 2.0) - CORNER_INSET).abs() < 0.01,
                "{kind:?}: close sits at the card's right edge: {last:?} in {card:?}"
            );
            assert!(first[0] - BUTTON / 2.0 > card.x + card.w / 2.0, "{kind:?}");
            assert!(
                first[1] - BUTTON / 2.0 >= card.y,
                "{kind:?}: below the window's top edge"
            );
            assert!(
                first[1] + BUTTON / 2.0 <= card.y + ardia_theme::layout::toolbar::REGULAR.height,
                "{kind:?}: within the toolbar row"
            );
            let room = toolbar_corner_room(&layout, Platform::Windows, card.w);
            assert!(
                card.right() - room <= first[0] - BUTTON / 2.0 - CORNER_GAP + 0.01,
                "{kind:?}: the toolbar's trailing items stop short of minimize"
            );
            assert_eq!(
                toolbar_corner_room(&layout, Platform::Windows, card.w / 2.0),
                0.0,
                "{kind:?}: only the rightmost toolbar makes room"
            );
            assert_eq!(
                toolbar_corner_room(&layout, Platform::Mac, card.w),
                0.0,
                "{kind:?}: the Mac has no caption buttons to make room for"
            );
        }
    }

    #[test]
    fn the_caption_buttons_draw_in_one_place_at_a_time() {
        let _windows = Pinned::on(Platform::Windows);
        use ardia_state::model::EffectiveLayout;
        for kind in [EffectiveLayout::Sidebar, EffectiveLayout::ArcSidebar] {
            let docked = hidden_layout(kind, 1.0, 0.0, true);
            assert!(docked.controls.is_some(), "{kind:?}");
            assert_eq!(docked.caption_corner, None, "{kind:?}: docked sidebar");
            let peeking = hidden_layout(kind, 0.0, 1.0, true);
            assert!(peeking.controls.is_some(), "{kind:?}");
            assert_eq!(peeking.caption_corner, None, "{kind:?}: peeking sidebar");
            let sliding = hidden_layout(kind, 0.5, 0.0, true);
            assert!(
                sliding.controls.is_some() != sliding.caption_corner.is_some(),
                "{kind:?}: a sliding sidebar hands the controls over without a gap or a double"
            );
        }
        let strip = hidden_layout(EffectiveLayout::TopStrip, 0.0, 0.0, true);
        assert!(strip.controls.is_some());
        assert_eq!(strip.caption_corner, None, "a shown tab strip holds them");
        let full_screen =
            crate::window::layout::chrome_layout(crate::window::layout::LayoutInput {
                full_screen: true,
                ..input_of(EffectiveLayout::Sidebar)
            });
        assert_eq!(full_screen.caption_corner, None, "full screen has none");
        let page_full_screen =
            crate::window::layout::chrome_layout(crate::window::layout::LayoutInput {
                page_full_screen: true,
                ..input_of(EffectiveLayout::Sidebar)
            });
        assert_eq!(
            page_full_screen.caption_corner, None,
            "a full-screen page has none"
        );
    }

    fn input_of(kind: ardia_state::model::EffectiveLayout) -> crate::window::layout::LayoutInput {
        crate::window::layout::LayoutInput {
            width: 1200.0,
            height: 800.0,
            layout: kind,
            inset: 9.0,
            sidebar_width: 236.0,
            trailing: false,
            dock: 0.0,
            peek: 0.0,
            compact: false,
            full_screen: false,
            page_full_screen: false,
            has_sidebar: true,
            field_hidden: false,
            window_radius: crate::window::layout::WINDOW_CORNER_RADIUS,
            window_edge_radius: crate::window::layout::WINDOW_CORNER_RADIUS,
        }
    }

    #[test]
    fn corner_captions_over_the_page_sit_on_a_plate_and_inside_a_toolbar_need_none() {
        let _windows = Pinned::on(Platform::Windows);
        use ardia_state::model::EffectiveLayout;
        let count = captions(Platform::Windows, false, false).len();
        let arc = hidden_layout(EffectiveLayout::ArcSidebar, 0.0, 0.0, true);
        assert_eq!(arc.toolbar, 0.0);
        let plate = corner_plate(&arc, count).expect("over the page they need a plate");
        let corner = arc.caption_corner.expect("a corner");
        let first = corner_first(corner, count);
        assert!(plate.x < first[0] - BUTTON / 2.0);
        assert!(plate.right() > corner[0] - CORNER_INSET);
        assert!(plate.y < corner[1] - BUTTON / 2.0);
        assert!(plate.y + plate.h > corner[1] + BUTTON / 2.0);
        assert!(plate.right() <= arc.card.right());
        let dia = hidden_layout(EffectiveLayout::Sidebar, 0.0, 0.0, true);
        assert_eq!(
            corner_plate(&dia, count),
            None,
            "the toolbar row backs them"
        );
        assert_eq!(corner_plate(&arc, 0), None, "no captions, no plate");
        assert_eq!(corner_room(0), 0.0);
    }

    #[test]
    fn a_sliding_sidebar_takes_the_controls_only_once_they_are_all_on_screen() {
        let _windows = Pinned::on(Platform::Windows);
        use ardia_state::model::EffectiveLayout;
        for kind in [EffectiveLayout::Sidebar, EffectiveLayout::ArcSidebar] {
            for trailing in [false, true] {
                for step in 0..=100 {
                    let t = step as f32 / 100.0;
                    for (dock, peek) in [(t, 0.0), (0.0, t)] {
                        let layout = crate::window::layout::chrome_layout(
                            crate::window::layout::LayoutInput {
                                dock,
                                peek,
                                trailing,
                                ..input_of(kind)
                            },
                        );
                        let case = format!("{kind:?} trailing {trailing} dock {dock} peek {peek}");
                        assert!(
                            layout.controls.is_some() != layout.caption_corner.is_some(),
                            "{case}: exactly one set of window controls"
                        );
                        if let Some(spot) = layout.controls {
                            let first = control_center(spot, 0);
                            let last = control_center(spot, MOST_CONTROLS - 1);
                            assert!(
                                first[0] - BUTTON / 2.0 >= 0.0
                                    && last[0] + BUTTON / 2.0 <= layout.width,
                                "{case}: the sidebar's controls are on screen: {first:?}..{last:?}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn an_open_side_panel_moves_the_corner_caption_buttons_off_its_header() {
        let _windows = Pinned::on(Platform::Windows);
        use ardia_state::model::EffectiveLayout;
        for kind in [EffectiveLayout::Sidebar, EffectiveLayout::ArcSidebar] {
            let mut layout = hidden_layout(kind, 0.0, 0.0, true);
            let panel_room = 320.0;
            layout.reserve_side_panel_room(panel_room);
            let corner = layout.caption_corner.expect("a corner");
            assert_eq!(corner[0], layout.card.right(), "{kind:?}");
            let count = captions(Platform::Windows, false, false).len();
            let first = corner_first(corner, count);
            let close_right = first[0] + (count - 1) as f32 * PITCH + BUTTON / 2.0;
            assert!(
                close_right <= layout.card.right(),
                "{kind:?}: close stays left of the side panel at {}: {close_right}",
                layout.card.right()
            );
            assert!(
                toolbar_corner_room(&layout, Platform::Windows, layout.card.w) > 0.0,
                "{kind:?}: the narrowed toolbar still makes room"
            );
            if let Some(plate) = corner_plate(&layout, count) {
                assert!(plate.right() <= layout.card.right(), "{kind:?}: {plate:?}");
            }
        }
    }

    #[test]
    fn the_strip_peek_keeps_only_the_menu_while_the_corner_holds_the_captions() {
        assert_eq!(
            strip_peek_controls(Platform::Windows, false, false, true),
            vec![Control::Menu]
        );
        assert_eq!(
            strip_peek_controls(Platform::Windows, false, false, false),
            controls(Platform::Windows, false, false)
        );
        let _linux = Pinned::on(Platform::Linux);
        for (style, corner_holds, peek) in [
            (WindowButtons::Native, true, Vec::new()),
            (WindowButtons::Native, false, vec![Control::Menu]),
            (WindowButtons::Hidden, false, vec![Control::Menu]),
            (
                WindowButtons::TrafficLights,
                false,
                vec![
                    Control::CloseLight,
                    Control::MinimizeLight,
                    Control::ZoomLight,
                    Control::Menu,
                ],
            ),
        ] {
            set_style(style);
            assert_eq!(
                strip_peek_controls(Platform::Linux, false, false, corner_holds),
                peek,
                "{style:?} corner {corner_holds}: strip peek keeps menu reachable without doubling"
            );
        }
        assert_eq!(
            captions(Platform::Windows, false, false).len(),
            CAPTION_COUNT
        );
    }

    #[test]
    fn the_strip_peek_items_stop_short_of_the_corner_caption_buttons() {
        let _windows = Pinned::on(Platform::Windows);
        use ardia_state::model::EffectiveLayout;
        let layout = hidden_layout(EffectiveLayout::TopStrip, 0.0, 0.0, false);
        let left = corner_left(&layout, Platform::Windows).expect("a corner");
        let body_right = layout.width - 6.0;
        let pad = strip_body_right(&layout, Platform::Windows, body_right, 8.0);
        assert!(
            body_right - pad <= left - CORNER_GAP + 0.01,
            "the strip's items end left of minimize at {left}: {}",
            body_right - pad
        );
        assert_eq!(
            strip_body_right(&layout, Platform::Mac, body_right, 8.0),
            8.0
        );
    }

    #[test]
    fn corner_caption_buttons_take_the_toolbar_ink_on_a_coloured_toolbar() {
        let look = crate::look::Look::new(
            &ardia_state::BrowserState::default(),
            "corner",
            gpui::WindowAppearance::Light,
        );
        for (name, site) in [
            ("dark", ardia_theme::RgbaColor::new(0.08, 0.09, 0.14, 1.0)),
            ("light", ardia_theme::RgbaColor::new(0.97, 0.95, 0.86, 1.0)),
            (
                "saturated",
                ardia_theme::RgbaColor::new(0.80, 0.10, 0.20, 1.0),
            ),
        ] {
            let toolbar = crate::content::toolbar::site_ink(site);
            let fill = toolbar.fill.expect("a site toolbar has a fill");
            let ink = corner_caption_ink(&toolbar, false, &look.p);
            assert_eq!(ink, CaptionInk::of_toolbar(&toolbar), "{name}");
            assert!(
                contrast(ink.icon, fill) >= 3.0,
                "{name}: caption glyphs read on the toolbar: {}",
                contrast(ink.icon, fill)
            );
        }
        let toolbar =
            crate::content::toolbar::site_ink(ardia_theme::RgbaColor::new(0.08, 0.09, 0.14, 1.0));
        assert_eq!(
            corner_caption_ink(&toolbar, true, &look.p),
            CaptionInk::of_palette(&look.p),
            "on the plate over the page they keep the window's own ink"
        );
    }

    #[test]
    fn a_side_panel_wider_than_a_narrow_window_keeps_the_caption_buttons_on_screen() {
        let _windows = Pinned::on(Platform::Windows);
        use ardia_state::model::EffectiveLayout;
        for kind in [EffectiveLayout::Sidebar, EffectiveLayout::ArcSidebar] {
            let mut layout =
                crate::window::layout::chrome_layout(crate::window::layout::LayoutInput {
                    width: 500.0,
                    ..input_of(kind)
                });
            layout.reserve_side_panel_room(600.0);
            let corner = layout.caption_corner.expect("a corner");
            let first = corner_first(corner, CAPTION_COUNT);
            let close_right = first[0] + (CAPTION_COUNT - 1) as f32 * PITCH + BUTTON / 2.0;
            assert!(
                first[0] - BUTTON / 2.0 >= 0.0 && close_right <= layout.width,
                "{kind:?}: {first:?}..{close_right} inside 0..{}",
                layout.width
            );
        }
    }

    #[test]
    fn replacement_toolbars_stop_short_of_the_corner_caption_buttons() {
        let _windows = Pinned::on(Platform::Windows);
        use ardia_state::model::EffectiveLayout;
        let layout = hidden_layout(EffectiveLayout::ArcSidebar, 0.0, 0.0, true);
        let corner = layout.caption_corner.expect("a corner");
        let count = captions(Platform::Windows, false, false).len();
        let minimize_left = corner_first(corner, count)[0] - BUTTON / 2.0;
        let edge = crate::content::developer_bar::TRAILING_EDGE;
        let padded = bar_trailing_edge(&layout, Platform::Windows, layout.card.w, edge);
        assert!(
            layout.card.right() - padded <= minimize_left - CORNER_GAP + 0.01,
            "a bar's trailing items end left of minimize"
        );
        assert_eq!(
            bar_trailing_edge(&layout, Platform::Mac, layout.card.w, edge),
            edge
        );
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
        let in_corner = browser
            .bounds(cx, "caption-corner")
            .is_some_and(|corner| corner.contains(&button.center()));
        assert!(
            header.contains(&button.center()) || in_corner,
            "{button:?} in {header:?} or the corner"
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
